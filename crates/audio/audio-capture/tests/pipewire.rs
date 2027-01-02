//! The Linux capture and device functions against a running PipeWire, in a
//! session of their own:
//!
//! `bluecaster-emu-pipewire cargo test -p audio-capture --test pipewire`
//!
//! Outside such a session the tests pass without doing anything: they change
//! the default device and end PipeWire.
#![cfg(target_os = "linux")]

use std::f64::consts::TAU;
use std::io::Cursor;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use audio_capture::{
    Capture, CaptureError, CaptureOptions, EndReason, Format, Running, Sink, Source, audio_apps, default_render_device,
    find_process, mix_format, process_exited, render_devices, set_default_render_device, watch_devices,
};
use pipewire::context::ContextRc;
use pipewire::loop_::Timeout;
use pipewire::main_loop::MainLoopRc;
use pipewire::properties::PropertiesBox;
use pipewire::spa::param::ParamType;
use pipewire::spa::param::audio::{AudioFormat, AudioInfoRaw};
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::pod::{Object, Pod, Value};
use pipewire::spa::utils::{Direction, SpaTypes};
use pipewire::stream::{StreamBox, StreamFlags};

/// The output device the session starts with
const SPEAKERS: &str = "test-speakers";
const OWN: &str = "bluecaster";
const WAIT: Duration = Duration::from_secs(15);

/// One test at a time: they share the default device. None outside a session.
fn session() -> Option<MutexGuard<'static, ()>> {
    static ONE: Mutex<()> = Mutex::new(());
    if std::env::var_os("BLUECASTER_PIPEWIRE_SESSION").is_none() {
        eprintln!("skipped: not in a session of bluecaster-emu-pipewire");
        return None;
    }
    Some(ONE.lock().unwrap_or_else(|e| e.into_inner()))
}

#[derive(Default)]
struct Heard {
    /// Left, right: the audio and the silence in their order
    channels: [Vec<f32>; 2],
    silence: usize,
}

struct Recorder(Arc<Mutex<Heard>>);

impl Sink for Recorder {
    fn audio(&mut self, data: &[u8], frames: usize, format: Format) {
        let mut heard = self.0.lock().unwrap();
        for frame in data.chunks_exact(format.bytes_per_frame()).take(frames) {
            for (side, sample) in heard.channels.iter_mut().zip(frame.as_chunks::<4>().0) {
                side.push(f32::from_le_bytes(*sample));
            }
        }
    }
    fn silence(&mut self, frames: usize, _format: Format) {
        let mut heard = self.0.lock().unwrap();
        heard.silence += frames;
        for side in &mut heard.channels {
            side.extend(std::iter::repeat_n(0.0, frames));
        }
    }
}

struct Recording {
    running: Running,
    heard: Arc<Mutex<Heard>>,
    rate: u32,
}

fn options(rate: u32) -> CaptureOptions {
    CaptureOptions { preferred_rate: Some(rate), fill_silence: true, ..CaptureOptions::default() }
}

fn record(source: &Source, rate: u32) -> Recording {
    let capture = Capture::open(source, &options(rate)).unwrap();
    assert_eq!((capture.format().sample_rate, capture.format().channels), (rate, 2));
    assert_eq!(capture.channel_mask(), 0x3);
    let heard = Arc::new(Mutex::new(Heard::default()));
    let running = capture.start(Box::new(Recorder(heard.clone()))).unwrap();
    Recording { running, heard, rate }
}

impl Recording {
    /// The next `time` of audio, after what has come so far
    fn next(&self, time: Duration) -> [Vec<f32>; 2] {
        let from = self.heard.lock().unwrap().channels[0].len();
        let frames = (time.as_secs_f64() * f64::from(self.rate)) as usize;
        wait("the audio", || self.heard.lock().unwrap().channels[0].len() >= from + frames);
        let heard = self.heard.lock().unwrap();
        [0, 1].map(|c| heard.channels[c][from..from + frames].to_vec())
    }

    /// Waits for half a second in which the left channel plays `hz` at `level`
    /// and nothing else: no gap, no click, no other tone. A busy machine may
    /// spoil a try.
    #[track_caller]
    fn plays(&self, hz: f64, level: f64) {
        let mut last = String::new();
        let end = Instant::now() + WAIT;
        while Instant::now() < end {
            let [left, right] = self.next(Duration::from_millis(500));
            let heard = amplitude(&left, hz, self.rate);
            let power = left.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / left.len() as f64;
            let rest = (power - heard.powi(2) / 2.0).abs() / power.max(1e-9);
            let other = amplitude(&right, hz, self.rate);
            if (heard - level).abs() < 0.02 * level && rest < 1e-4 && other < 0.001 * level {
                return;
            }
            last = format!("left {heard:.3}, share of the rest {rest:.2e}, right {other:.4}");
        }
        let links = pw("pw-link", &["--links"]);
        panic!("no clean {hz} Hz at {level}: {last}, {} gaps\n{links}", self.running.discontinuities());
    }
}

/// The amplitude of `hz` in `samples` (a single DFT bin)
fn amplitude(samples: &[f32], hz: f64, rate: u32) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, &s) in samples.iter().enumerate() {
        let phase = TAU * hz * n as f64 / f64::from(rate);
        re += f64::from(s) * phase.cos();
        im -= f64::from(s) * phase.sin();
    }
    2.0 * re.hypot(im) / samples.len() as f64
}

fn wait(what: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < end, "no {what} after {WAIT:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A program that ends with the test
struct Program(Child);

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Another program plays `hz` left and `hz` * 1.5 right at amplitude 0.5
fn play(hz: u32, target: Option<&str>) -> Program {
    play_as("pw-cat", hz, target)
}

/// As [`play`], with `program` in place of pw-cat
fn play_as(program: &str, hz: u32, target: Option<&str>) -> Program {
    let path = std::env::temp_dir().join(format!("bluecaster-tone-{}-{hz}.wav", std::process::id()));
    let rate = 48_000u32;
    let seconds = 40;
    let mut wav = Vec::new();
    let data = rate * 4 * seconds;
    wav.extend(b"RIFF");
    wav.extend((36 + data).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1, 0, 2, 0]);
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 4).to_le_bytes());
    wav.extend([4, 0, 16, 0]);
    wav.extend(b"data");
    wav.extend(data.to_le_bytes());
    for n in 0..rate * seconds {
        for f in [f64::from(hz), f64::from(hz) * 1.5] {
            let v = 0.5 * (TAU * f * f64::from(n % rate) / f64::from(rate)).sin();
            wav.extend(((v * 32767.0).round() as i16).to_le_bytes());
        }
    }
    std::fs::write(&path, wav).unwrap();
    let mut command = Command::new(program);
    command.args(["--playback", "--latency", "20ms"]);
    if let Some(t) = target {
        // Without the property WirePlumber moves it with the default device
        command.args(["--target", t, "--properties", "{ node.dont-reconnect = true }"]);
    }
    let child = command.arg(&path).stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap();
    Program(child)
}

fn pw(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).stdin(Stdio::null()).output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A second silent output device
fn add_sink(name: &str) {
    let props = format!(
        "{{ factory.name=support.null-audio-sink media.class=Audio/Sink object.linger=true node.name={name} \
         node.description={name} audio.rate=48000 audio.position=[ FL FR ] }}"
    );
    pw("pw-cli", &["create-node", "adapter", &props]);
    wait("the new device", || render_devices().unwrap().iter().any(|d| d.id == name));
}

fn remove_sink(name: &str) {
    pw("pw-cli", &["destroy", name]);
}

#[track_caller]
fn default_is(id: &str) {
    let end = Instant::now() + WAIT;
    while default_render_device().as_deref() != Some(id) {
        let list = render_devices().map(|l| l.into_iter().map(|d| (d.id, d.is_default)).collect::<Vec<_>>());
        assert!(Instant::now() < end, "{id} is not the default device: {list:?}, chosen: {}", configured());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Ends PipeWire. The session starts it again, with a new silent device.
fn restart_pipewire() {
    let pid = std::fs::read_to_string(format!("{}/pipewire.pid", std::env::var("XDG_RUNTIME_DIR").unwrap())).unwrap();
    pw("kill", &[&pid]);
    wait("PipeWire's end", || !pw("pw-cli", &["ls", "Metadata"]).contains("\"default\""));
    wait("PipeWire", || render_devices().is_ok());
    wait("session manager", || pw("pw-cli", &["ls", "Metadata"]).contains("\"default\""));
    add_sink(SPEAKERS);
    default_is(SPEAKERS);
}

fn configured() -> String {
    pw("pw-metadata", &["0", "default.configured.audio.sink"])
}

#[test]
fn the_devices_are_listed() {
    let Some(_one) = session() else { return };
    default_is(SPEAKERS);
    let list = render_devices().unwrap();
    let speakers = list.iter().find(|d| d.id == SPEAKERS).unwrap();
    assert!(speakers.is_default && speakers.is_virtual);
    let own = list.last().unwrap();
    assert_eq!((own.id.as_str(), own.name.as_str(), own.is_default, own.is_virtual), (OWN, "BlueCaster", false, true));
    let format = mix_format(None).unwrap();
    assert_eq!((format.rate, format.channels, format.bits), (48_000, 2, 32));
}

#[test]
fn system_sound_is_captured_at_the_rate_asked_for() {
    let Some(_one) = session() else { return };
    default_is(SPEAKERS);
    let _tone = play(1000, None);
    for rate in [48_000, 44_100, 96_000] {
        let r = record(&Source::SystemLoopback, rate);
        r.plays(1000.0, 0.5);
        assert!(!r.running.ended());
        let started = Instant::now();
        r.running.stop();
        assert!(started.elapsed() < Duration::from_millis(500), "stopping took {:?}", started.elapsed());
    }
}

#[test]
fn muted_speakers_are_still_captured() {
    let Some(_one) = session() else { return };
    default_is(SPEAKERS);
    let _tone = play(1000, None);
    let r = record(&Source::SystemLoopback, 48_000);
    r.plays(1000.0, 0.5);
    pw("pw-cli", &["set-param", SPEAKERS, "Props", "{ mute: true }"]);
    std::thread::sleep(Duration::from_millis(300));
    r.plays(1000.0, 0.5);
    pw("pw-cli", &["set-param", SPEAKERS, "Props", "{ mute: false }"]);
}

#[test]
fn silence_flows_while_nothing_plays() {
    let Some(_one) = session() else { return };
    for source in [Source::SystemLoopback, Source::RenderDevice { id: OWN.into() }] {
        let r = record(&source, 48_000);
        let from = (Instant::now(), r.heard.lock().unwrap().silence);
        std::thread::sleep(Duration::from_secs(2));
        let frames = r.heard.lock().unwrap().silence - from.1;
        let due = from.0.elapsed().as_secs_f64() * 48_000.0;
        assert!((frames as f64 - due).abs() < 0.1 * due, "{source:?}: {frames} frames, {due} due");
        assert_eq!(r.running.frames(), 0, "{source:?}");
    }
}

#[test]
fn the_capture_follows_the_default_device() {
    let Some(_one) = session() else { return };
    default_is(SPEAKERS);
    add_sink("second");
    let _first = play(1000, Some(SPEAKERS));
    let second = play(2000, Some("second"));
    let r = record(&Source::SystemLoopback, 48_000);
    r.plays(1000.0, 0.5);
    set_default_render_device("second").unwrap();
    default_is("second");
    r.plays(2000.0, 0.5);
    // The default device goes away (its player would move over, too)
    drop(second);
    remove_sink("second");
    default_is(SPEAKERS);
    r.plays(1000.0, 0.5);
    assert!(!r.running.ended());
    set_default_render_device(SPEAKERS).unwrap();
}

#[test]
fn a_chosen_device_is_kept_and_its_end_is_told() {
    let Some(_one) = session() else { return };
    default_is(SPEAKERS);
    add_sink("chosen");
    let _other = play(1000, Some(SPEAKERS));
    let _tone = play(2000, Some("chosen"));
    let source = Source::RenderDevice { id: "chosen".into() };
    let r = record(&source, 48_000);
    r.plays(2000.0, 0.5);
    // Another default device changes nothing
    set_default_render_device("chosen").unwrap();
    default_is("chosen");
    set_default_render_device(SPEAKERS).unwrap();
    default_is(SPEAKERS);
    std::thread::sleep(Duration::from_millis(500));
    r.plays(2000.0, 0.5);
    remove_sink("chosen");
    wait("end", || r.running.ended());
    assert_eq!(r.running.end_reason(), Some(EndReason::DeviceInvalidated));
    wait("missing device", || matches!(Capture::open(&source, &options(48_000)), Err(CaptureError::DeviceNotFound(_))));
}

#[test]
fn the_own_device_takes_the_system_sound_over_and_gives_it_back() {
    let Some(_one) = session() else { return };
    default_is(SPEAKERS);
    let before = configured();
    let _tone = play(1000, None);
    // As the core does it: the default first, then the capture
    set_default_render_device(OWN).unwrap();
    let r = record(&Source::RenderDevice { id: OWN.into() }, 44_100);
    default_is(OWN);
    // The program that was playing moves over
    r.plays(1000.0, 0.5);
    assert_eq!(render_devices().unwrap().iter().filter(|d| d.id == OWN).count(), 1);
    // The speakers are silent
    let speakers = record(&Source::RenderDevice { id: SPEAKERS.into() }, 48_000);
    assert!(speakers.next(Duration::from_secs(1))[0].iter().all(|&s| s == 0.0));
    speakers.running.stop();
    r.running.stop();
    set_default_render_device(SPEAKERS).unwrap();
    default_is(SPEAKERS);
    // The user's choice of default device is as it was
    assert_eq!(configured(), before);
    let speakers = record(&Source::SystemLoopback, 48_000);
    speakers.plays(1000.0, 0.5);
}

/// A player under another name: another app
struct Player(std::path::PathBuf);

impl Player {
    fn new(name: &str) -> Player {
        let dir = std::env::temp_dir().join(format!("bluecaster-players-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::copy("/usr/bin/pw-cat", &path).unwrap();
        Player(path)
    }

    fn play(&self, hz: u32, target: Option<&str>) -> Program {
        play_as(self.0.to_str().unwrap(), hz, target)
    }
}

#[test]
fn one_app_is_captured_and_keeps_playing_on_its_device() {
    let Some(_one) = session() else { return };
    default_is(SPEAKERS);
    let (wanted, other) = (Player::new("bc-Wanted"), Player::new("bc-other"));
    assert_eq!(find_process("bc-wanted"), None);
    let _other = other.play(3000, None);
    let first = wanted.play(1000, None);
    let listed = || audio_apps().into_iter().find(|a| a.exe == "bc-Wanted");
    wait("the app in the list", || listed().is_some());
    assert_eq!(listed().unwrap().process_id, first.0.id());
    // As the core does it: the program's name, then its process
    let process_id = find_process("bc-wanted").unwrap();
    assert_eq!(process_id, first.0.id());
    for rate in [44_100, 48_000] {
        let r = record(&Source::Application { process_id }, rate);
        r.plays(1000.0, 0.5);
        // The speakers still have both
        let speakers = record(&Source::SystemLoopback, 48_000);
        wait("both on the speakers", || {
            let heard = &speakers.next(Duration::from_millis(500))[0];
            [1000.0, 3000.0].iter().all(|&hz| (amplitude(heard, hz, 48_000) - 0.5).abs() < 0.05)
        });
        r.running.stop();
    }
    assert!(!process_exited(process_id));
}

#[test]
fn an_apps_streams_come_and_go_on_any_device() {
    let Some(_one) = session() else { return };
    default_is(SPEAKERS);
    add_sink("elsewhere");
    let wanted = Player::new("bc-many");
    let first = wanted.play(1000, None);
    wait("its process", || find_process("bc-many").is_some());
    let process_id = find_process("bc-many").unwrap();
    let r = record(&Source::Application { process_id }, 48_000);
    r.plays(1000.0, 0.5);
    // Another stream of the same program, on another device
    let second = wanted.play(2000, Some("elsewhere"));
    let has = |hz: f64, there: bool| {
        wait("the change", || {
            let heard = amplitude(&r.next(Duration::from_millis(300))[0], hz, 48_000);
            if there { (heard - 0.5).abs() < 0.05 } else { heard < 0.001 }
        });
    };
    has(2000.0, true);
    has(1000.0, true);
    drop(second);
    has(2000.0, false);
    r.plays(1000.0, 0.5);
    // The device under the app changes
    set_default_render_device("elsewhere").unwrap();
    default_is("elsewhere");
    r.plays(1000.0, 0.5);
    remove_sink("elsewhere");
    default_is(SPEAKERS);
    set_default_render_device(SPEAKERS).unwrap();
    r.plays(1000.0, 0.5);
    drop(first);
    wait("end", || r.running.ended());
    assert_eq!(r.running.end_reason(), Some(EndReason::ProcessExited));
    assert!(process_exited(process_id));
    let gone = Capture::open(&Source::Application { process_id }, &options(48_000));
    assert!(matches!(gone, Err(CaptureError::ProcessNotFound(_))), "{gone:?}");
}

/// An app that runs but plays nothing: silence flows and the capture waits
#[test]
fn a_silent_app_is_waited_for() {
    let Some(_one) = session() else { return };
    default_is(SPEAKERS);
    let _other = play(3000, None);
    let silent = Program(Command::new("sleep").arg("60").stdin(Stdio::null()).spawn().unwrap());
    let process_id = silent.0.id();
    wait("its process", || find_process("sleep").is_some());
    let r = record(&Source::Application { process_id }, 48_000);
    let heard = r.next(Duration::from_secs(1));
    assert!(heard.iter().flatten().all(|&s| s == 0.0));
    assert!(!r.running.ended());
}

#[test]
fn packets_come_at_a_short_period() {
    let Some(_one) = session() else { return };
    for low_latency in [false, true] {
        let _tone = play(1000, None);
        let options = CaptureOptions { low_latency, ..options(48_000) };
        let capture = Capture::open(&Source::SystemLoopback, &options).unwrap();
        let heard = Arc::new(Mutex::new(Heard::default()));
        let running = capture.start(Box::new(Recorder(heard.clone()))).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        running.take_packet_gap();
        std::thread::sleep(Duration::from_secs(3));
        let gap = running.take_packet_gap();
        let packets = running.period().unwrap();
        println!(
            "low latency {low_latency}: period {packets:?}, longest wait {gap:?}, {} gaps",
            running.discontinuities()
        );
        assert!(gap > Duration::ZERO && gap < Duration::from_millis(100), "{gap:?}");
    }
}

/// Notes when a loud sample arrives
struct Listener(mpsc::Sender<Instant>);

impl Sink for Listener {
    fn audio(&mut self, data: &[u8], _frames: usize, _format: Format) {
        if data.as_chunks::<4>().0.iter().any(|&s| f32::from_le_bytes(s) > 0.5) {
            let _ = self.0.send(Instant::now());
        }
    }
    fn silence(&mut self, _frames: usize, _format: Format) {}
}

/// Plays silence, and a click whenever `ask` says so. Sends the time it was
/// written.
fn clicks(ask: Arc<AtomicBool>, stop: Arc<AtomicBool>, written: mpsc::Sender<Instant>) {
    let main_loop = MainLoopRc::new(None).unwrap();
    let context = ContextRc::new(&main_loop, None).unwrap();
    let core = context.connect_rc(None).unwrap();
    let mut props = PropertiesBox::new();
    props.insert("media.type", "Audio");
    props.insert("media.category", "Playback");
    let stream = StreamBox::new(&core, "clicks", props).unwrap();
    let _listener = stream
        .add_local_listener::<()>()
        .process(move |stream, ()| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let Some(data) = buffer.datas_mut().first_mut() else { return };
            let Some(bytes) = data.data() else { return };
            // One packet of the capture at most, so a click plays at once
            let size = bytes.len().min(512 * 8);
            bytes[..size].fill(0);
            if size >= 8 && ask.swap(false, Ordering::AcqRel) {
                bytes[..4].copy_from_slice(&0.9f32.to_le_bytes());
                bytes[4..8].copy_from_slice(&0.9f32.to_le_bytes());
                let _ = written.send(Instant::now());
            }
            *data.chunk_mut().size_mut() = size as u32;
            *data.chunk_mut().stride_mut() = 8;
        })
        .register()
        .unwrap();
    let mut info = AudioInfoRaw::new();
    info.set_format(AudioFormat::F32LE);
    info.set_rate(48_000);
    info.set_channels(2);
    let format = Value::Object(Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    });
    let bytes = PodSerializer::serialize(Cursor::new(Vec::new()), &format).unwrap().0.into_inner();
    let flags = StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS;
    stream.connect(Direction::Output, None, flags, &mut [Pod::from_bytes(&bytes).unwrap()]).unwrap();
    while !stop.load(Ordering::Acquire) {
        main_loop.loop_().iterate(Timeout::Finite(Duration::from_millis(20)));
    }
    let _ = stream.disconnect();
}

/// A click that has not arrived by then never will
const LOST_AFTER: Duration = Duration::from_secs(2);

/// From the moment a program writes a sample to the moment the capture's sink
/// has it, printed
#[test]
fn the_delay_is_short() {
    let Some(_one) = session() else { return };
    default_is(SPEAKERS);
    for (source, low_latency) in [
        (Source::SystemLoopback, false),
        (Source::SystemLoopback, true),
        (Source::RenderDevice { id: OWN.into() }, false),
        (Source::RenderDevice { id: OWN.into() }, true),
    ] {
        let own = matches!(source, Source::RenderDevice { .. });
        if own {
            set_default_render_device(OWN).unwrap();
        }
        let capture = Capture::open(&source, &CaptureOptions { low_latency, ..options(48_000) }).unwrap();
        let (heard_tx, heard) = mpsc::channel();
        let running = capture.start(Box::new(Listener(heard_tx))).unwrap();
        if own {
            default_is(OWN);
        }
        let (ask, stop) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (written_tx, written) = mpsc::channel();
        let player = std::thread::spawn({
            let (ask, stop) = (ask.clone(), stop.clone());
            move || clicks(ask, stop, written_tx)
        });
        std::thread::sleep(Duration::from_secs(1));
        let end = Instant::now() + 2 * WAIT;
        let (mut delays, mut lost) = (Vec::new(), 0);
        while delays.len() < 20 {
            assert!(Instant::now() < end, "{source:?}: {} clicks heard, {lost} lost", delays.len());
            while heard.try_recv().is_ok() {}
            ask.store(true, Ordering::Release);
            let from = written.recv_timeout(WAIT).unwrap();
            // Without a real-time priority, which CI does not have, a busy
            // machine makes PipeWire skip a packet, and the click with it
            let Ok(to) = heard.recv_timeout(LOST_AFTER) else {
                lost += 1;
                continue;
            };
            delays.push(to.saturating_duration_since(from));
            std::thread::sleep(Duration::from_millis(60));
        }
        delays.sort();
        println!(
            "{source:?}, low latency {low_latency}: median {:?}, longest {:?}, {lost} clicks lost, {} gaps",
            delays[10],
            delays[19],
            running.discontinuities()
        );
        stop.store(true, Ordering::Release);
        player.join().unwrap();
        running.stop();
        if own {
            set_default_render_device(SPEAKERS).unwrap();
            default_is(SPEAKERS);
        }
        assert!(delays[10] < Duration::from_millis(60), "{delays:?}");
    }
}

#[test]
fn changes_of_the_devices_are_told() {
    let Some(_one) = session() else { return };
    const HEADSET: &str = "test-told";
    wait("the devices", || render_devices().is_ok_and(|d| !d.is_empty()));
    let (tx, told) = mpsc::channel();
    let tell = move || {
        let _ = tx.send(());
    };
    let watch = watch_devices(Box::new(tell)).unwrap();
    // What an earlier test left to settle
    while told.recv_timeout(Duration::from_secs(1)).is_ok() {}
    let listed = || render_devices().unwrap().iter().any(|d| d.id == HEADSET);

    add_sink(HEADSET);
    told.recv_timeout(WAIT).expect("a device came");
    wait("the new device", listed);
    while told.recv_timeout(Duration::from_secs(1)).is_ok() {}
    set_default_render_device(HEADSET).unwrap();
    told.recv_timeout(WAIT).expect("the default device changed");
    default_is(HEADSET);
    set_default_render_device(SPEAKERS).unwrap();
    default_is(SPEAKERS);
    while told.recv_timeout(Duration::from_secs(1)).is_ok() {}
    remove_sink(HEADSET);
    told.recv_timeout(WAIT).expect("a device went");
    wait("the device's end", || !listed());

    // The watch goes on after a restart of PipeWire
    restart_pipewire();
    while told.recv_timeout(Duration::from_secs(1)).is_ok() {}
    add_sink(HEADSET);
    told.recv_timeout(WAIT).expect("a device came in the new session");
    wait("the new session's device", listed);
    remove_sink(HEADSET);
    drop(watch);
}

#[test]
fn a_restart_of_pipewire_ends_the_capture_and_it_opens_again() {
    let Some(_one) = session() else { return };
    default_is(SPEAKERS);
    let r = record(&Source::SystemLoopback, 48_000);
    let pid = std::fs::read_to_string(format!("{}/pipewire.pid", std::env::var("XDG_RUNTIME_DIR").unwrap())).unwrap();
    pw("kill", &[&pid]);
    wait("end", || r.running.ended());
    assert_eq!(r.running.end_reason(), Some(EndReason::ServiceStopped));
    let gone = Capture::open(&Source::SystemLoopback, &options(48_000));
    assert!(matches!(gone, Err(CaptureError::NoAudioServer | CaptureError::NoDevice) | Ok(_)), "{gone:?}");
    // The session starts it again; the silent device is new too
    wait("PipeWire", || render_devices().is_ok());
    wait("session manager", || pw("pw-cli", &["ls", "Metadata"]).contains("\"default\""));
    add_sink(SPEAKERS);
    default_is(SPEAKERS);
    let _tone = play(1000, None);
    record(&Source::SystemLoopback, 48_000).plays(1000.0, 0.5);
}
