//! The headphones' buttons and LE Audio's media control on Linux, with a
//! media player of the test's own on a D-Bus of its own.
//!
//! The player runs in this process. [`LocalHost`] runs in
//! another one, whose session has that bus: the real session stays alone.

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use le_audio::mcp_model::{
    OP_MOVE_RELATIVE, OP_NEXT_TRACK, OP_PAUSE, OP_PREVIOUS_TRACK, OP_STOP, RESULT_COMMAND_CANNOT_BE_COMPLETED,
    RESULT_MEDIA_PLAYER_INACTIVE, RESULT_OPCODE_NOT_SUPPORTED, RESULT_SUCCESS, STATE_PAUSED, STATE_PLAYING,
};
use linux_sys::test_bus::{Bus, answer, member, service, unknown};
use session_host::LocalHost;
use session_host::media::{Key, MediaBackend, MediaInfo};
use session_host::prelude::*;
use zbus::{Connection, ObjectPath, OwnedVariant, Variant};

const SOON: Duration = Duration::from_secs(10);
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";

type Properties = HashMap<String, OwnedVariant>;

fn owned<const N: usize>(values: [(&str, Variant<'_>); N]) -> Properties {
    values.map(|(name, v)| (name.to_owned(), v.try_to_owned().unwrap())).into()
}

#[derive(Default)]
struct Fake {
    paused: bool,
    track: usize,
    got: Vec<String>,
}

impl Fake {
    fn properties(&self) -> Properties {
        let title = format!("Track {}", self.track);
        let track = owned([
            ("mpris:trackid", ObjectPath::try_from("/track").unwrap().into()),
            ("mpris:length", Variant::I64(180_000_000)),
            ("xesam:title", title.as_str().into()),
        ]);
        let mut all = owned([
            ("PlaybackStatus", if self.paused { "Paused" } else { "Playing" }.into()),
            ("CanSeek", true.into()),
            ("Position", Variant::I64(60_000_000)),
        ]);
        all.insert("Metadata".into(), track.into());
        all
    }

    /// What it got, and whether that changed something
    fn command(&mut self, command: String) -> bool {
        match command.as_str() {
            "Pause" => self.paused = true,
            "PlayPause" => self.paused = !self.paused,
            "Next" => self.track += 1,
            _ => {
                self.got.push(command);
                return false;
            }
        }
        self.got.push(command);
        true
    }
}

#[test]
fn the_headphones_control_the_player_and_are_told_what_plays() {
    let Some(bus) = Bus::start() else { return };
    let fake = Arc::new(Mutex::new(Fake::default()));
    let connection = Arc::new(OnceLock::<Connection>::new());
    let (its, its_connection) = (fake.clone(), connection.clone());
    let player = service(&bus, "org.mpris.MediaPlayer2.fake", move |call| {
        let mut fake = its.lock().unwrap();
        let command = match member(call).as_str() {
            "GetAll" => return Some(answer(call, &fake.properties())),
            "Get" => return Some(answer(call, &Variant::from("Fake player"))),
            "Stop" | "Previous" => return Some(unknown(call)),
            "SetPosition" => {
                let (_, to) = call.body().deserialize::<(ObjectPath<'_>, i64)>().unwrap();
                format!("SetPosition {to}")
            }
            other => other.to_owned(),
        };
        if fake.command(command) {
            let signal = (PLAYER, fake.properties(), Vec::<String>::new());
            let bus = its_connection.get().unwrap().clone();
            std::thread::spawn(move || {
                let properties = "org.freedesktop.DBus.Properties";
                zbus::block_on(bus.emit_signal(None::<&str>, PATH, properties, "PropertiesChanged", &signal)).unwrap();
            });
        }
        Some(answer(call, &()))
    });
    connection.set(player).unwrap();

    let host = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "host", "--ignored", "--nocapture"])
        .env("DBUS_SESSION_BUS_ADDRESS", bus.address())
        .output()
        .unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&host.stdout), String::from_utf8_lossy(&host.stderr));
    assert!(host.status.success() && said.contains("1 passed"), "{said}");
    let got = fake.lock().unwrap().got.join(", ");
    assert_eq!(got, "Pause, SetPosition 10000000, SetPosition 65000000, Pause, SetPosition 0, Next, PlayPause");
}

struct Backend {
    backend: Box<dyn MediaBackend>,
    changes: mpsc::Receiver<()>,
}

impl Backend {
    fn until(&self, what: &str, is: impl Fn(&MediaInfo) -> bool) -> MediaInfo {
        let deadline = Instant::now() + SOON;
        loop {
            let info = self.backend.info();
            if is(&info) {
                return info;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            self.changes.recv_timeout(left).unwrap_or_else(|_| panic!("not {what}: {info:?}"));
        }
    }

    fn command(&mut self, op: u8, param: i32) -> u8 {
        let (tx, rx) = mpsc::channel();
        self.backend.command(op, param, Box::new(move |r| tx.send(r).unwrap()));
        rx.recv_timeout(SOON).unwrap()
    }
}

#[test]
#[ignore = "run by the test above, in a session of its own"]
fn host() {
    assert!(LocalHost.media_backend(true).is_none());
    let mut backend = LocalHost.media_backend(false).unwrap();
    assert!(!backend.dry_run());
    let (tx, changes) = mpsc::channel();
    backend.start(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut b = Backend { backend, changes };
    let first = b.until("playing", |i| i.state == STATE_PLAYING);
    assert!(first.session && first.can_seek && first.updated_ms > 0);
    assert_eq!((first.player.as_str(), first.title.as_str(), first.duration), ("Fake player", "Track 0", 18_000));
    assert!((6_000..6_500).contains(&first.position), "{}", first.position);

    assert_eq!(b.command(OP_PAUSE, 0), RESULT_SUCCESS);
    b.until("paused", |i| i.state == STATE_PAUSED && i.position == 6_000);
    b.backend.seek(1_000);
    assert_eq!(b.command(OP_MOVE_RELATIVE, 500), RESULT_SUCCESS);
    // It refuses to stop: paused at the start instead
    assert_eq!(b.command(OP_STOP, 0), RESULT_SUCCESS);
    assert_eq!(b.command(OP_NEXT_TRACK, 0), RESULT_SUCCESS);
    let next = b.until("the next track", |i| i.title == "Track 1");
    assert_ne!(next.track, first.track);
    assert_eq!(b.command(OP_PREVIOUS_TRACK, 0), RESULT_COMMAND_CANNOT_BE_COMPLETED);
    assert_eq!(b.command(0x21, 0), RESULT_OPCODE_NOT_SUPPORTED);

    // An AVRCP button; a dry run only logs it
    LocalHost.send_media_key(Key::Next, true);
    LocalHost.send_media_key(Key::PlayPause, false);
    b.until("playing again", |i| i.state == STATE_PLAYING);

    b.backend.stop();
    assert_eq!(b.backend.info(), MediaInfo::default());
    assert_eq!(b.command(OP_PAUSE, 0), RESULT_MEDIA_PLAYER_INACTIVE);
}
