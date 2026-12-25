//! A system whose keystore asks the user (macOS, Linux) and takes its time:
//! the user is asked before the Bluetooth stack starts, the stack starts
//! whatever they answer, and nothing that must not wait waits for them. On
//! the stand-in, so no test here reaches a real keystore.
//!
//! Not on Windows, which never asks. BTstack, the stack there, also runs once
//! per process and gives up on a dead controller only after a minute.

#![cfg(not(windows))]

use std::collections::HashMap;
use std::io;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::time::{Duration, Instant};

use bluecaster_core::settings::Settings;
use bluecaster_core::{NamedController, Service, ServiceEvent, ServiceOptions, StreamState};
use os_api::fake::FakeOs;

const LOCKED: &str = "error.pairings_locked";
/// For what takes moments
const LIMIT: Duration = Duration::from_secs(10);

/// The user of one test's folder: asked, then answers with `answer`
struct User {
    asked: mpsc::Sender<()>,
    answer: mpsc::Receiver<bool>,
}

static USERS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<User>>>>> = LazyLock::new(Mutex::default);

static OS: LazyLock<Arc<FakeOs>> = LazyLock::new(|| {
    Arc::new(FakeOs::with_keystore(|folder: &Path| {
        let user = USERS.lock().unwrap()[folder].clone();
        let user = user.lock().unwrap();
        let _ = user.asked.send(());
        // Asked again: the answer stays
        match user.answer.recv() {
            Ok(true) => Ok(()),
            _ => Err(io::ErrorKind::PermissionDenied.into()),
        }
    }))
});

/// A folder of the test's own with its user; the user is asked on the first
/// channel and answers on the second
fn folder(name: &str) -> (PathBuf, mpsc::Receiver<()>, mpsc::Sender<bool>) {
    bluecaster_core::os_hooks::install(OS.clone());
    let dir = std::env::temp_dir().join(format!("bluecaster-keystore-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ((asked, was_asked), (says, answer)) = (mpsc::channel(), mpsc::channel());
    USERS.lock().unwrap().insert(dir.join("pairing"), Arc::new(Mutex::new(User { asked, answer })));
    (dir, was_asked, says)
}

fn service(dir: &Path, controller: Option<NamedController>) -> (Arc<Service>, mpsc::Receiver<ServiceEvent>) {
    let (tx, rx) = mpsc::channel();
    let options = ServiceOptions {
        config_dir: dir.to_owned(),
        hci_tcp: controller,
        capture: bt_hci::capture::HciCapture::new(),
        afh: None,
        usb: Default::default(),
    };
    (Arc::new(Service::new(options, tx)), rx)
}

/// The messages among `events` so far
fn messages(events: &mpsc::Receiver<ServiceEvent>) -> Vec<(StreamState, &'static str)> {
    events
        .try_iter()
        .filter_map(|e| match e {
            ServiceEvent::State(state, m) => Some((state, m.key)),
            _ => None,
        })
        .collect()
}

/// A controller that hangs up at once: enough to see that a stack started
/// on it, which then fails for a reason of its own
fn controller() -> (NamedController, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let named = NamedController::Tcp(listener.local_addr().unwrap().to_string());
    let opened = Arc::new(AtomicBool::new(false));
    let seen = opened.clone();
    std::thread::spawn(move || {
        for link in listener.incoming() {
            seen.store(true, Ordering::SeqCst);
            drop(link);
        }
    });
    (named, opened)
}

/// Starts a stack in a folder whose user answers `answer` after a while;
/// the messages the user got
fn start(name: &str, answer: bool) -> Vec<(StreamState, &'static str)> {
    let (dir, asked, says) = folder(name);
    // A re-pair's backup from the run before, damaged: it is set aside once
    // it is read
    let backup = bluecaster_core::paths::repair_backup_file(&dir);
    std::fs::create_dir_all(backup.parent().unwrap()).unwrap();
    std::fs::write(&backup, [os_api::secrets::MAGIC.as_slice(), b"damaged"].concat()).unwrap();
    let (controller, opened) = controller();
    let (service, events) = service(&dir, Some(controller));
    assert!(asked.try_recv().is_err(), "nobody is asked before a stack is to start");
    let starting = {
        let service = service.clone();
        std::thread::spawn(move || service.ensure_host().err().map(|m| m.key))
    };
    asked.recv_timeout(LIMIT).expect("asked");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!opened.load(Ordering::SeqCst), "the stack waits for the answer");
    // The window asks for the state meanwhile
    let since = Instant::now();
    assert!(service.host().is_none());
    assert!(since.elapsed() < Duration::from_millis(200), "the stack's lock is free");
    says.send(answer).unwrap();
    drop(says);
    let error = starting.join().unwrap().expect("the controller hangs up");
    assert!(opened.load(Ordering::SeqCst), "the stack started");
    assert_ne!(error, LOCKED, "the adapter's own error");
    assert_eq!(backup.exists(), !answer, "read once the user agreed, else left alone");
    let told = messages(&events);
    drop(service);
    let _ = std::fs::remove_dir_all(dir);
    told
}

#[test]
fn a_slow_answer_only_delays_the_stack() {
    assert_eq!(start("slow", true), []);
}

#[test]
fn a_refusal_is_told_and_the_stack_starts_without_the_pairings() {
    assert_eq!(start("refused", false), [(StreamState::Idle, LOCKED)]);
}

/// The PC audio link is on from the start, and its keys need the keystore
#[test]
fn the_link_waits_for_the_user_and_the_service_does_not() {
    lan_audio::set_loopback_only();
    let (dir, asked, says) = folder("link");
    let mut s = Settings { debug_mode: true, ..Settings::default() };
    s.dev_features.pc_link = true;
    s.pc_link.role = "send".into();
    s.save(&dir).unwrap();
    // On a thread of its own, or a wait would hang the test
    let (tx, made) = mpsc::channel();
    let its_dir = dir.clone();
    std::thread::spawn(move || tx.send(service(&its_dir, None)));
    let (service, _events) = made.recv_timeout(LIMIT).expect("the service starts at once");
    asked.recv_timeout(LIMIT).expect("asked");
    let state = service.pc_link_status().expect("the link is on");
    assert_eq!((state.role.as_str(), state.error), ("send", None), "no error while the user is asked");
    let keys = bluecaster_core::paths::pc_link_keys_file(&dir);
    assert!(!keys.exists());
    says.send(true).unwrap();
    let until = Instant::now() + LIMIT;
    let error = || service.pc_link_status().and_then(|s| s.error).map(|e| e.key);
    while error().is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    // It goes on by itself: no PC is paired yet, and its id is saved
    assert_eq!(error().as_deref(), Some("error.pc_link_not_paired"));
    assert!(keys.exists());
    assert_eq!(OS.secrets_used_unasked(), 0, "no file was read or written before the answer");
    drop(service);
    let _ = std::fs::remove_dir_all(dir);
}
