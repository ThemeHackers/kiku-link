//! A PipeWire session of its own for tests on Linux: `pipewire` and
//! `wireplumber` in an empty runtime folder, with one silent output device.
//! It touches neither the user's session nor a sound card.
//!
//! A daemon that ends is started again, so a test can end one to see what a
//! restart does: its process ID is in `$XDG_RUNTIME_DIR/<name>.pid`.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::process::{Command, Programs, Running};
use crate::regex;
use crate::tone::{TEST_TONE, Tone};

pub const DAEMONS: [&str; 2] = ["pipewire", "wireplumber"];
const TOOLS: [&str; 3] = ["pw-cli", "pw-cat", "pw-metadata"];
/// Without one the session manager ends, and a machine without a desktop has
/// none
const BUS: &str = "dbus-daemon";
/// Tells the tests of `audio-capture` that they run in such a session
const MARK: &str = "BLUECASTER_PIPEWIRE_SESSION";
/// The output device
pub const SPEAKERS: &str = "test-speakers";
/// What would lead to another session
const OTHER_SESSIONS: [&str; 4] = ["PIPEWIRE_", "PULSE_", "DBUS_", "WIREPLUMBER_"];
const START_LIMIT: Duration = Duration::from_secs(20);
const RESTART_AFTER: Duration = Duration::from_millis(300);
const POLL: Duration = Duration::from_millis(100);
const RATE: u32 = 48_000;

/// Why no session can run here, or None
pub fn missing() -> Option<&'static str> {
    if !cfg!(target_os = "linux") {
        return Some("needs Linux: another program plays the sound in a PipeWire session");
    }
    let there = DAEMONS.iter().chain(&TOOLS).all(|name| installed(name));
    (!there).then_some("needs PipeWire with pw-cli, pw-cat and pw-metadata, and WirePlumber")
}

fn installed(name: &str) -> bool {
    let folders = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&folders).any(|folder| folder.join(name).is_file())
}

/// A session that runs until it is dropped
pub struct Session {
    folder: PathBuf,
    env: Vec<(&'static str, OsString)>,
    programs: Arc<Programs>,
    over: Arc<AtomicBool>,
    keepers: Vec<JoinHandle<()>>,
}

impl Session {
    /// `logs`: the folder for what the daemons say
    pub fn start(logs: &Path) -> Result<Session, String> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        // The path of a socket has at most 107 characters: not under the logs
        let name = format!("bc-pw-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let mut session = Session {
            env: [("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")]
                .map(|(name, own)| (name, folder.join(own).into_os_string()))
                .into_iter()
                .chain([(MARK, "1".into()), ("XDG_RUNTIME_DIR", folder.clone().into_os_string())])
                .collect(),
            folder,
            programs: Arc::new(Programs::new()?),
            over: Arc::default(),
            keepers: Vec::new(),
        };
        if installed(BUS) {
            session.start_bus(logs)?;
        }
        for name in DAEMONS {
            let log = open(&logs.join(format!("{name}.log")))?;
            session.keepers.push(session.keep(name, log));
        }
        session
            .wait("the default settings", |s| s.output("pw-metadata", &["-n", "settings"]).contains("clock.rate"))?;
        // The session manager makes the metadata of this name
        session.wait("the session manager", |s| s.output("pw-cli", &["ls", "Metadata"]).contains("\"default\""))?;
        session.add_speakers();
        session.wait("the default device", |s| s.default_device().as_deref() == Some(SPEAKERS))?;
        Ok(session)
    }

    /// The command, to run in the session
    pub fn command(&self, command: Command) -> Command {
        let command = command.without(&OTHER_SESSIONS);
        self.env.iter().fold(command, |command, (name, value)| command.env(name, value))
    }

    fn start_bus(&mut self, logs: &Path) -> Result<(), String> {
        let socket = self.folder.join("bus");
        let mut address = OsString::from("unix:path=");
        address.push(&socket);
        let mut option = OsString::from("--address=");
        option.push(&address);
        let bus = self.command(Command::new(BUS).args(["--session", "--nofork"]).args([option]));
        let mut bus = self.programs.start(&bus, &logs.join("bus.log"))?;
        self.env.push(("DBUS_SESSION_BUS_ADDRESS", address));
        self.wait("the message bus", |_| socket.exists() || bus.ended().is_some())
    }

    /// Runs a daemon, again whenever it ends
    fn keep(&self, name: &'static str, log: File) -> JoinHandle<()> {
        let command = self.command(Command::new(name));
        let pid = self.folder.join(format!("{name}.pid"));
        let (programs, over) = (self.programs.clone(), self.over.clone());
        let is_over = move || over.load(Ordering::Relaxed);
        std::thread::spawn(move || {
            while !is_over() {
                let started =
                    log.try_clone().map_err(|e| e.to_string()).and_then(|log| programs.start_in(&command, log));
                if let Ok(mut daemon) = started {
                    let _ = std::fs::write(&pid, daemon.id().to_string());
                    while !is_over() && daemon.ended().is_none() {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    daemon.stop();
                }
                if !is_over() {
                    std::thread::sleep(RESTART_AFTER);
                }
            }
        })
    }

    fn output(&self, tool: &str, args: &[&str]) -> String {
        self.programs.output(&self.command(Command::new(tool).args(args))).unwrap_or_default()
    }

    fn wait(&self, what: &str, mut there: impl FnMut(&Session) -> bool) -> Result<(), String> {
        let deadline = Instant::now() + START_LIMIT;
        while !there(self) {
            if Instant::now() > deadline {
                return Err(format!("PipeWire session: no sign of {what} after {} s", START_LIMIT.as_secs()));
            }
            std::thread::sleep(POLL);
        }
        Ok(())
    }

    /// A silent output device
    fn add_speakers(&self) {
        let what = format!(
            "{{ factory.name=support.null-audio-sink media.class=Audio/Sink object.linger=true \
             node.name={SPEAKERS} node.description={SPEAKERS} priority.session=1000 \
             audio.rate={RATE} audio.position=[ FL FR ] }}"
        );
        self.output("pw-cli", &["create-node", "adapter", &what]);
    }

    pub fn default_device(&self) -> Option<String> {
        let said = self.output("pw-metadata", &["0", "default.audio.sink"]);
        Some(regex(r#""name": *"([^"]*)""#).captures(&said)?[1].to_string())
    }

    pub fn has_node(&self, name: &str) -> bool {
        self.output("pw-cli", &["ls", "Node"]).contains(&format!("node.name = \"{name}\""))
    }

    /// Records from an input device to a mono file until it is stopped
    pub fn record(&self, device: &str, file: &Path) -> Result<Running, String> {
        let command = Command::new("pw-cat").args(["--record", "--format=s16", "--channels=1", "--target", device]);
        self.programs.start(&self.command(command.args([file])), &file.with_extension("log"))
    }

    /// Plays the test tone on the default output device, from the file
    /// `played.wav` that it writes
    pub fn play_test_tone(&self, folder: &Path, seconds: u32) -> Result<Running, String> {
        let file = folder.join("played.wav");
        std::fs::write(&file, tones(TEST_TONE, seconds)).map_err(|e| format!("{}: {e}", file.display()))?;
        let command = Command::new("pw-cat").args(["--playback"]).args([file]);
        self.programs.start(&self.command(command), &folder.join("player.log"))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        for keeper in self.keepers.drain(..) {
            let _ = keeper.join();
        }
        // The bus, and what the daemons started
        self.programs.kill();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn open(log: &Path) -> Result<File, String> {
    OpenOptions::new().create(true).append(true).open(log).map_err(|e| format!("{}: {e}", log.display()))
}

/// A WAV file with a tone per channel, each of a whole number of Hz
fn tones(tones: [Tone; 2], seconds: u32) -> Vec<u8> {
    let sample =
        |n: u32, (hz, amplitude): Tone| amplitude * (std::f64::consts::TAU * hz * f64::from(n) / f64::from(RATE)).sin();
    // Every second is the same
    let channels = tones.map(|tone| (0..RATE).map(|n| sample(n, tone)).collect::<Vec<_>>());
    let channels = channels.map(|second| second.repeat(seconds as usize));
    crate::wav::write_16(RATE, &channels)
}
