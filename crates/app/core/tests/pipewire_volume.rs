//! Volume sync and the output mute on Linux with a real device volume, in a
//! PipeWire session of its own:
//!
//! `bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1`
//!
//! Outside such a session the tests pass without doing anything. The
//! headphones are made up; wpctl, WirePlumber's own tool, stands for the
//! desktop's slider and keys.
#![cfg(target_os = "linux")]

use std::cell::Cell;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard, Once};
use std::time::{Duration, Instant};

use bluecaster_core::broadcast_volume::Follow;
use bluecaster_core::mute_output::OutputMute;
use bluecaster_core::volume_sync::{EndpointChoice, HOLD, Headphones, VolumeSyncer};

const DEFAULT: &str = "@DEFAULT_AUDIO_SINK@";
/// The session loop's step
const TICK: Duration = Duration::from_millis(200);
const WAIT: Duration = Duration::from_secs(10);

/// One test at a time, from 100% and not muted. None outside a session.
fn session() -> Option<MutexGuard<'static, ()>> {
    static ONE: Mutex<()> = Mutex::new(());
    static OS: Once = Once::new();
    if std::env::var_os("BLUECASTER_PIPEWIRE_SESSION").is_none() {
        eprintln!("skipped: not in a session of bluecaster-emu-pipewire");
        return None;
    }
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    OS.call_once(|| bluecaster_core::os_hooks::install(Arc::new(os_api::fake::FakeOs::default())));
    wpctl(&["set-mute", DEFAULT, "0"]);
    wpctl(&["set-volume", DEFAULT, "1.0"]);
    Some(one)
}

fn wpctl(args: &[&str]) -> String {
    let out = Command::new("wpctl").args(args).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// What the desktop shows: percent, muted
fn shown() -> (i32, bool) {
    let said = wpctl(&["get-volume", DEFAULT]);
    let volume: f32 = said.split_whitespace().nth(1).unwrap().parse().unwrap();
    ((volume * 100.0).round() as i32, said.contains("MUTED"))
}

/// Ticks until `ready`
#[track_caller]
fn until(what: &str, mut tick: impl FnMut(), mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + WAIT;
    loop {
        tick();
        if ready() {
            return;
        }
        assert!(Instant::now() < end, "no {what}; the desktop shows {:?}", shown());
        std::thread::sleep(TICK);
    }
}

/// Headphones that take every volume asked for
struct Fake(Cell<u8>);

impl Headphones for Fake {
    fn remote_volume(&self) -> Option<u8> {
        Some(self.0.get())
    }
    fn request_volume(&self, volume: u8) {
        self.0.set(volume);
    }
}

#[test]
fn the_slider_and_the_headphones_are_one_volume() {
    let Some(_one) = session() else { return };
    wpctl(&["set-volume", DEFAULT, "0.9"]);
    std::thread::sleep(Duration::from_millis(700));
    let headphones = Fake(Cell::new(64));
    let mut sync = VolumeSyncer::new(EndpointChoice::Default);
    let mut tick = || sync.tick(true, &headphones);
    // The start: the desktop takes over the headphones' volume
    until("start", &mut tick, || shown().0 == 50);
    // Several steps later neither has moved
    until("rest", &mut tick, {
        let end = Instant::now() + HOLD;
        move || Instant::now() > end
    });
    assert_eq!((headphones.0.get(), shown().0), (64, 50));
    // The desktop's slider
    wpctl(&["set-volume", DEFAULT, "0.25"]);
    until("the slider's volume", &mut tick, || headphones.0.get() == 32);
    // The headphones' buttons, after they count as settled
    std::thread::sleep(HOLD);
    headphones.0.set(127);
    until("the headphones' volume", &mut tick, || shown().0 == 100);
    // The end: as it was before
    drop(sync);
    std::thread::sleep(TICK);
    assert_eq!(shown().0, 90);
}

#[test]
fn a_broadcast_follows_the_slider() {
    let Some(_one) = session() else { return };
    let mut follow = Follow::new(EndpointChoice::Default);
    let level = Cell::new(10);
    let mut tick = || {
        if let Some(l) = follow.tick(level.get(), 127).level {
            level.set(l);
        }
    };
    until("start", &mut tick, || level.get() == 127);
    wpctl(&["set-volume", DEFAULT, "0.5"]);
    until("the slider's volume", &mut tick, || level.get() == 64);
    level.set(0);
    until("the broadcast's volume", &mut tick, || shown().0 == 0);
}

#[test]
fn the_output_is_kept_muted_while_streaming() {
    let Some(_one) = session() else { return };
    let mut mute = OutputMute::new();
    until("mute", || mute.tick(true), || shown() == (100, true));
    std::thread::sleep(Duration::from_millis(700));
    // The mute key, taken by the watcher between the steps
    for _ in 0..2 {
        wpctl(&["set-mute", DEFAULT, "0"]);
        until("mute after the key", || (), || shown().1);
        std::thread::sleep(Duration::from_millis(700));
        assert!(shown().1);
    }
    // Another source: the speakers play
    mute.tick(false);
    until("end of the mute", || (), || !shown().1);
    until("mute again", || mute.tick(true), || shown().1);
    drop(mute);
    until("end of the session's mute", || (), || !shown().1);

    // What the user muted stays muted
    std::thread::sleep(Duration::from_millis(700));
    wpctl(&["set-mute", DEFAULT, "1"]);
    std::thread::sleep(TICK);
    let mut mute = OutputMute::new();
    mute.tick(true);
    drop(mute);
    std::thread::sleep(TICK);
    assert!(shown().1);
}
