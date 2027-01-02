//! The device volume, the apps' volumes and BlueCaster's own microphone on
//! Linux against a running PipeWire, in a session of its own:
//!
//! `bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1`
//!
//! Outside such a session the tests pass without doing anything: they change
//! the volume and end PipeWire. The session's output device is a silent one
//! without a sound card, so its volume is the node's. WirePlumber's own tool,
//! wpctl, stands for the desktop: it sets and shows what the sliders do.
#![cfg(target_os = "linux")]

use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use audio_devices::{
    CaptureError, EndpointVolume, MixerApp, OWN_MICROPHONE, OwnMicrophone, SYSTEM_SOUNDS, default_render_device,
    mic_capture_active, mic_recorders, mixer_apps, render_devices, set_mixer_app,
};

/// The output device the session starts with, and the default one
const SPEAKERS: &str = "test-speakers";
const DEFAULT: &str = "@DEFAULT_AUDIO_SINK@";
const WAIT: Duration = Duration::from_secs(15);
/// Longer than an own change counts as under way
const SETTLED: Duration = Duration::from_millis(700);

/// One test at a time: they share the default device. None outside a session.
fn session() -> Option<MutexGuard<'static, ()>> {
    static ONE: Mutex<()> = Mutex::new(());
    if std::env::var_os("BLUECASTER_PIPEWIRE_SESSION").is_none() {
        eprintln!("skipped: not in a session of bluecaster-emu-pipewire");
        return None;
    }
    Some(ONE.lock().unwrap_or_else(|e| e.into_inner()))
}

fn run(tool: &str, args: &[&str]) -> String {
    let out = Command::new(tool).args(args).output().unwrap_or_else(|e| panic!("{tool}: {e}"));
    assert!(out.status.success(), "{tool} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

#[track_caller]
fn wait(what: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < end, "no {what} after {WAIT:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.005
}

/// What wpctl shows: "Volume: 0.50 [MUTED]"
fn shown() -> (f32, bool) {
    let said = run("wpctl", &["get-volume", DEFAULT]);
    let volume = said.split_whitespace().nth(1).and_then(|v| v.parse().ok());
    (volume.unwrap_or_else(|| panic!("{said}")), said.contains("MUTED"))
}

/// The default device's volume, at 100% and not muted
fn speakers() -> EndpointVolume {
    run("wpctl", &["set-mute", DEFAULT, "0"]);
    run("wpctl", &["set-volume", DEFAULT, "1.0"]);
    let v = EndpointVolume::open(None).unwrap();
    assert_eq!(v.device_id(), SPEAKERS);
    wait("start", || near(v.volume().unwrap(), 1.0) && !v.muted().unwrap());
    v
}

#[test]
fn the_volume_is_the_one_the_desktop_shows() {
    let Some(_one) = session() else { return };
    let v = speakers();
    for level in [0.5, 0.25, 0.0, 0.75] {
        v.set_volume(level).unwrap();
        // At once, also for another one of the same device, and later on
        assert_eq!(v.volume().unwrap(), level);
        assert_eq!(EndpointVolume::open(Some(SPEAKERS)).unwrap().volume().unwrap(), level);
        wait("volume in wpctl", || near(shown().0, level));
    }
    std::thread::sleep(SETTLED);
    assert_eq!(v.volume().unwrap(), 0.75);

    v.set_muted(true).unwrap();
    assert!(v.muted().unwrap());
    wait("mute in wpctl", || shown().1);
    std::thread::sleep(SETTLED);
    assert!(v.muted().unwrap());
    assert!(near(shown().0, 0.75), "the mute leaves the volume");
    v.set_muted(false).unwrap();
    wait("end of the mute", || !shown().1);
}

#[test]
fn a_change_on_the_desktop_is_seen() {
    let Some(_one) = session() else { return };
    let v = speakers();
    std::thread::sleep(SETTLED);
    for level in [0.3f32, 0.31, 0.9] {
        run("wpctl", &["set-volume", DEFAULT, &level.to_string()]);
        wait("wpctl's volume", || near(v.volume().unwrap(), level));
    }
    run("wpctl", &["set-mute", DEFAULT, "1"]);
    wait("wpctl's mute", || v.muted().unwrap());
    // Right after an own mute, as the output mute meets the mute key
    run("wpctl", &["set-mute", DEFAULT, "0"]);
    wait("the end of the mute", || !v.muted().unwrap());
    v.set_muted(true).unwrap();
    wait("the own mute", || shown().1);
    std::thread::sleep(SETTLED);
    assert!(v.muted().unwrap());
    run("wpctl", &["set-mute", DEFAULT, "0"]);
    wait("the mute key", || !v.muted().unwrap());
    // Above 100% there is nothing the headphones could follow
    run("wpctl", &["set-volume", DEFAULT, "1.4"]);
    std::thread::sleep(SETTLED);
    assert_eq!(v.volume().unwrap(), 1.0);
}

#[test]
fn the_balance_stays() {
    let Some(_one) = session() else { return };
    let v = speakers();
    run("pw-cli", &["set-param", SPEAKERS, "Props", "{ channelVolumes: [ 0.125, 0.0625 ] }"]);
    wait("the balance", || near(v.volume().unwrap(), 0.5));
    v.set_volume(1.0).unwrap();
    let channels = || {
        let said = run("pw-cli", &["enum-params", SPEAKERS, "Props"]);
        let part = said.split("Props:channelVolumes").nth(1).unwrap().split("Prop:").next().unwrap().to_owned();
        part.lines().filter_map(|l| l.trim().strip_prefix("Float ")?.parse::<f32>().ok()).collect::<Vec<_>>()
    };
    wait("both channels", || matches!(channels()[..], [l, r] if near(l, 1.0) && near(r, 0.5)));
}

#[test]
fn a_device_captured_with_its_volume_has_none_to_sync() {
    let Some(_one) = session() else { return };
    const OTHER: &str = "test-captured-volume";
    let what = format!(
        "{{ factory.name=support.null-audio-sink media.class=Audio/Sink object.linger=true node.name={OTHER} \
         audio.position=[ FL FR ] monitor.channel-volumes=true }}"
    );
    run("pw-cli", &["create-node", "adapter", &what]);
    wait("the device", || render_devices().unwrap().iter().any(|d| d.id == OTHER));
    std::thread::sleep(SETTLED);
    let e = EndpointVolume::open(Some(OTHER)).unwrap_err();
    assert!(matches!(e, CaptureError::Unsupported(_)), "{e}");
    assert!(matches!(EndpointVolume::open(Some("no such device")), Err(CaptureError::DeviceNotFound(_))));
    run("pw-cli", &["destroy", OTHER]);
    wait("its end", || matches!(EndpointVolume::open(Some(OTHER)), Err(CaptureError::DeviceNotFound(_))));
}

/// PipeWire's own player, playing silence until it is dropped
struct Player(Child);

impl Player {
    fn start(properties: &str) -> Player {
        let zero = std::fs::File::open("/dev/zero").unwrap();
        let mut c = Command::new("pw-cat");
        // Raw audio from the standard input, whatever the version: a WAV
        // header would have to say how long it is
        c.args(["--playback", "--format=s16", "--rate=48000", "--channels=2", "-P", properties, "-"]);
        Player(c.stdin(zero).stderr(Stdio::null()).spawn().unwrap())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn app(key: &str) -> Option<MixerApp> {
    mixer_apps().into_iter().find(|a| a.key == key)
}

#[test]
fn the_apps_that_play_have_a_volume_each() {
    let Some(_one) = session() else { return };
    assert!(mixer_apps().is_empty());
    assert!(!set_mixer_app("pw-cat", Some(50), None));
    let (first, second) = (Player::start("{}"), Player::start("{}"));
    let sound = Player::start("{ media.role = event }");
    wait("the app", || app("pw-cat").is_some());
    wait("the system sound", || app(SYSTEM_SOUNDS).is_some());
    let apps = mixer_apps();
    assert_eq!(apps.len(), 2, "two players, one app: {apps:?}");
    assert_eq!((apps[0].name.as_str(), apps[0].volume, apps[0].muted), ("pw-cat", 100, false));
    assert_eq!(apps[1].key, SYSTEM_SOUNDS);

    // Its node IDs: those of the two players
    let ids: Vec<String> = {
        let status = run("wpctl", &["status"]);
        let streams = status.split("Streams:").nth(1).unwrap().split("Video").next().unwrap();
        let players = streams.lines().filter(|l| l.contains("pw-cat") && !l.contains('>'));
        players.filter_map(|l| Some(l.trim().split_once('.')?.0.to_owned())).collect()
    };
    assert_eq!(ids.len(), 3, "{}", run("wpctl", &["status"]));
    let shown = || ids.iter().map(|id| run("wpctl", &["get-volume", id]).trim().to_owned()).collect::<Vec<_>>();
    let set = |said: &str| shown().iter().filter(|s| *s == said).count();

    assert!(set_mixer_app("pw-cat", Some(50), None));
    assert_eq!(app("pw-cat").unwrap().volume, 50);
    wait("the volume of both players", || set("Volume: 0.50") == 2);
    assert_eq!(set("Volume: 1.00"), 1, "the system sound keeps its own");
    assert!(set_mixer_app("pw-cat", None, Some(true)));
    wait("the mute of both players", || set("Volume: 0.50 [MUTED]") == 2);
    let now = app("pw-cat").unwrap();
    assert_eq!((now.volume, now.muted), (50, true));

    // From the desktop
    for id in &ids {
        run("wpctl", &["set-volume", id, "0.8"]);
        run("wpctl", &["set-mute", id, "0"]);
    }
    wait("wpctl's volume", || app("pw-cat").is_some_and(|a| a.volume == 80 && !a.muted));

    drop((first, second));
    wait("the end of the app", || app("pw-cat").is_none());
    assert!(!set_mixer_app("pw-cat", Some(100), None));
    drop(sound);
    wait("the end of the sound", || mixer_apps().is_empty());
}

/// PipeWire's own recorder on BlueCaster's microphone, until it is dropped.
/// It writes raw mono 16-bit samples at 48 kHz.
struct Recorder(Child, std::path::PathBuf);

impl Recorder {
    fn start(name: &str, properties: &str) -> Recorder {
        let path = std::env::temp_dir().join(format!("bluecaster-recorded-{}-{name}.raw", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        let mut c = Command::new("pw-cat");
        c.args(["--record", "--format=s16", "--rate=48000", "--channels=1", "--target", OWN_MICROPHONE]);
        Recorder(c.args(["-P", properties, "-"]).stdout(file).stderr(Stdio::null()).spawn().unwrap(), path)
    }

    fn heard(&self) -> Vec<i16> {
        std::fs::read(&self.1).unwrap().as_chunks::<2>().0.iter().map(|&b| i16::from_le_bytes(b)).collect()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = std::fs::remove_file(&self.1);
    }
}

fn microphones() -> usize {
    run("pw-cli", &["ls", "Node"]).matches(&format!("node.name = \"{OWN_MICROPHONE}\"")).count()
}

#[test]
fn an_app_that_records_the_own_microphone_is_seen() {
    let Some(_one) = session() else { return };
    let active = || mic_capture_active(OWN_MICROPHONE).unwrap().unwrap();
    assert!(!active(), "nobody records from a device that is not there");
    let (first, second) = (OwnMicrophone::hold().unwrap(), OwnMicrophone::hold().unwrap());
    assert_eq!(microphones(), 1, "all who hold it have the same one");
    assert!(!active());

    // The level the desktop's sound settings show
    let meter = Recorder::start("meter", "{ stream.monitor = true }");
    wait("the meter", || meter.heard().len() > 4800);
    std::thread::sleep(SETTLED);
    assert!(!active(), "{:?}", mic_recorders(OWN_MICROPHONE));

    let app = Recorder::start("app", "{}");
    wait("the app", active);
    assert_eq!(mic_recorders(OWN_MICROPHONE), ["pw-cat"]);
    drop(app);
    wait("its end", || !active());

    drop((first, second, meter));
    wait("the end of the microphone", || microphones() == 0);
    assert!(!active());
}

#[test]
fn an_app_keeps_recording_as_the_sound_comes_and_goes() {
    let Some(_one) = session() else { return };
    let microphone = OwnMicrophone::hold().unwrap();
    let app = Recorder::start("sound", "{}");
    wait("silence", || app.heard().len() > 4800);
    assert!(app.heard().iter().all(|&s| s == 0));
    for level in [0.5f32, 0.25] {
        let played = microphone.play(move |samples| samples.fill(level));
        let wanted = (level * 32_768.0) as i16;
        wait("the sound", || app.heard().iter().rev().take(4800).all(|s| (s - wanted).abs() <= 1));
        drop(played);
        wait("silence again", || app.heard().iter().rev().take(4800).all(|&s| s == 0));
    }
    assert!(microphone.recorded() && !microphone.ended());
    drop(app);

    // Nobody records: what plays is taken all the same, at its pace
    let taken = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = taken.clone();
    let taken = || taken.load(std::sync::atomic::Ordering::Relaxed);
    let _played = microphone.play(move |samples| {
        count.fetch_add(samples.len(), std::sync::atomic::Ordering::Relaxed);
    });
    wait("the clock", || taken() > 0);
    let (from, since) = (taken(), std::time::Instant::now());
    std::thread::sleep(Duration::from_secs(1));
    let rate = (taken() - from) as f64 / since.elapsed().as_secs_f64();
    assert!((rate - 48_000.0).abs() < 4_800.0, "{rate} a second");
}

/// The last one: the session has no output device afterwards
#[test]
fn zz_without_pipewire_there_is_no_volume_and_no_hang() {
    let Some(_one) = session() else { return };
    let v = speakers();
    let folder = std::env::var("XDG_RUNTIME_DIR").unwrap();
    let pid = std::fs::read_to_string(format!("{folder}/pipewire.pid")).unwrap();
    run("kill", &[pid.trim()]);
    wait("the end of PipeWire", || v.volume().is_err());
    assert!(v.set_muted(true).is_err());
    // It is started again, without the device: another one may be the default
    wait("PipeWire again", || render_devices().is_ok());
    assert!(v.volume().is_err());
    assert_ne!(default_render_device().as_deref(), Some(SPEAKERS));
}
