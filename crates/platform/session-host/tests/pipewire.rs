//! The headphones' microphone as applications record it on Linux, against a
//! running PipeWire, in a session of its own:
//!
//! `bluecaster-emu-pipewire cargo test -p session-host --test pipewire -- --test-threads 1`
//!
//! Outside such a session the test passes without doing anything: it ends
//! PipeWire. PipeWire's own recorder stands for the application.
#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use audio_devices::OWN_MICROPHONE;
use session_host::LocalHost;
use session_host::prelude::*;
use session_host::render::RenderTarget;

const WAIT: Duration = Duration::from_secs(15);

#[track_caller]
fn wait(what: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < end, "no {what} after {WAIT:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Records mono 16-bit samples at 48 kHz from the own microphone until it is
/// dropped
struct Recorder(Child, PathBuf);

impl Recorder {
    fn start() -> Recorder {
        let path = std::env::temp_dir().join(format!("bluecaster-voice-{}.raw", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        let mut c = Command::new("pw-cat");
        c.args(["--record", "--format=s16", "--rate=48000", "--channels=1", "--target", OWN_MICROPHONE, "-"]);
        Recorder(c.stdout(file).stderr(Stdio::null()).spawn().unwrap(), path)
    }

    /// The last 100 ms
    fn last(&self) -> Vec<i16> {
        let heard = std::fs::read(&self.1).unwrap();
        let samples = heard.as_chunks::<2>().0;
        samples[samples.len().saturating_sub(4800)..].iter().map(|&b| i16::from_le_bytes(b)).collect()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = std::fs::remove_file(&self.1);
    }
}

#[test]
fn an_app_records_the_headphones_microphone_as_it_comes_and_goes() {
    if std::env::var_os("BLUECASTER_PIPEWIRE_SESSION").is_none() {
        eprintln!("skipped: not in a session of bluecaster-emu-pipewire");
        return;
    }
    // As the Auto headset mode does it: the microphone is there to be
    // chosen, and turns on once an application records
    let watch = LocalHost.watch_recording(OWN_MICROPHONE, Duration::from_millis(50)).unwrap().unwrap();
    assert!(!watch.active());
    let app = Recorder::start();
    wait("the application", || watch.active());
    assert_eq!(LocalHost.mic_recorders(OWN_MICROPHONE), ["pw-cat"]);
    wait("silence", || app.last().len() == 4800 && app.last().iter().all(|&s| s == 0));

    let target = RenderTarget::Endpoint { device_id: OWN_MICROPHONE.into(), prefill_ms: 40 };
    let mut voice = LocalHost.open_voice(&target, 16_000).unwrap();
    let mut producer = voice.producer().unwrap();
    let talks = Arc::new(AtomicBool::new(true));
    let talking = talks.clone();
    let talker = std::thread::spawn(move || {
        let start = Instant::now();
        for packet in 0u32.. {
            if !talking.load(Ordering::Relaxed) {
                break;
            }
            producer.push(&[8192; 120]);
            std::thread::sleep((packet * Duration::from_micros(7500)).saturating_sub(start.elapsed()));
        }
    });
    wait("the voice", || app.last().iter().all(|s| (s - 8192).abs() < 50));
    let stats = voice.stats().unwrap();
    assert!(stats.frames_written > 0 && stats.overflow == 0, "{stats:?}");
    assert_eq!(voice.ended(), None);
    talks.store(false, Ordering::Relaxed);
    talker.join().unwrap();
    drop(voice);
    // The application does not notice
    wait("silence again", || app.last().iter().all(|&s| s == 0));
    assert!(watch.active());
    drop(app);
    wait("the end of the recording", || !watch.active());

    // PipeWire restarts: the microphone comes back by itself
    let voice = LocalHost.open_voice(&target, 16_000).unwrap();
    let folder = std::env::var("XDG_RUNTIME_DIR").unwrap();
    let pid = std::fs::read_to_string(format!("{folder}/pipewire.pid")).unwrap();
    assert!(Command::new("kill").arg(pid.trim()).status().unwrap().success());
    wait("the end of PipeWire", || voice.ended().is_some());
    drop(voice);
    let listed = || {
        let nodes = Command::new("pw-cli").args(["ls", "Node"]).output().unwrap().stdout;
        String::from_utf8_lossy(&nodes).contains(OWN_MICROPHONE)
    };
    wait("the microphone again", || !watch.active() && listed());
    let _app = Recorder::start();
    wait("the application again", || watch.active());
}
