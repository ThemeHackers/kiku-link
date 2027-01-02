//! The Linux playback against a running PipeWire, in a session of its own:
//!
//! `bluecaster-emu-pipewire cargo test -p audio-render --test pipewire -- --test-threads 1`
//!
//! What plays is recorded from the silent output devices by audio-capture.
//! Outside such a session the tests pass without doing anything: they change
//! the default device and end PipeWire.
#![cfg(target_os = "linux")]

use std::f64::consts::TAU;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use audio_capture::{
    Capture, CaptureOptions, EndpointRole, Format, Running, Sink, Source, capture_devices, default_capture_device,
    default_render_device, paired_capture_device, render_devices, set_default_capture_device,
    set_default_render_device,
};
use audio_render::{OWN_MICROPHONE, RenderError, Renderer, SignalPlayer, StereoRenderer};
use test_signal::Signal;

/// The output device the session starts with
const SPEAKERS: &str = "test-speakers";
/// Long, for a busy machine
const WAIT: Duration = Duration::from_secs(60);

/// One test at a time: they share the default device. None outside a session.
fn session() -> Option<MutexGuard<'static, ()>> {
    static ONE: Mutex<()> = Mutex::new(());
    if std::env::var_os("BLUECASTER_PIPEWIRE_SESSION").is_none() {
        eprintln!("skipped: not in a session of bluecaster-emu-pipewire");
        return None;
    }
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    default_is(SPEAKERS);
    Some(one)
}

/// Every `block` of `side` has `hz` at half of full scale, and at most `most`
/// of its power in anything else. Err: what the first other one has.
fn is_tone(side: &[f32], hz: f64, block: usize, most: f64) -> Result<(), String> {
    side.chunks_exact(block).try_for_each(|side| {
        let heard = amplitude(side, hz);
        let power = side.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / side.len() as f64;
        let rest = (power - heard.powi(2) / 2.0).abs() / power.max(1e-9);
        if (heard - 0.5).abs() < 0.01 && rest < most {
            return Ok(());
        }
        Err(format!("{hz} Hz at {heard:.3}, share of the rest {rest:.2e}"))
    })
}

struct Recorder(Arc<Mutex<[Vec<f32>; 2]>>);

impl Sink for Recorder {
    fn audio(&mut self, data: &[u8], frames: usize, format: Format) {
        let mut heard = self.0.lock().unwrap();
        for frame in data.chunks_exact(format.bytes_per_frame()).take(frames) {
            for (side, sample) in heard.iter_mut().zip(frame.as_chunks::<4>().0) {
                side.push(f32::from_le_bytes(*sample));
            }
        }
    }
    fn silence(&mut self, frames: usize, _format: Format) {
        for side in self.0.lock().unwrap().iter_mut() {
            side.extend(std::iter::repeat_n(0.0, frames));
        }
    }
}

const RATE: u32 = 48_000;

/// What a device plays (or an input device records)
struct Recording {
    _running: Running,
    heard: Arc<Mutex<[Vec<f32>; 2]>>,
}

fn record(source: &Source) -> Recording {
    let options = CaptureOptions { preferred_rate: Some(RATE), fill_silence: true, ..CaptureOptions::default() };
    let heard: Arc<Mutex<[Vec<f32>; 2]>> = Arc::default();
    let running = Capture::open(source, &options).unwrap().start(Box::new(Recorder(heard.clone()))).unwrap();
    Recording { _running: running, heard }
}

fn output(id: &str) -> Source {
    Source::RenderDevice { id: id.into() }
}

impl Recording {
    /// The next half second of audio
    fn next(&self) -> [Vec<f32>; 2] {
        let from = self.heard.lock().unwrap()[0].len();
        let frames = RATE as usize / 2;
        wait("the audio", || self.heard.lock().unwrap()[0].len() >= from + frames);
        let heard = self.heard.lock().unwrap();
        [0, 1].map(|c| heard[c][from..from + frames].to_vec())
    }

    /// Waits for half a second in which both channels play `hz`, without a
    /// gap or a click
    #[track_caller]
    fn plays(&self, hz: f64) {
        self.plays_stereo([hz, hz]);
    }

    /// The same with a tone per channel, looked at in blocks of 10 ms: the
    /// renders follow the device's clock by changing the speed slightly, so
    /// the tone does not keep its phase for half a second
    #[track_caller]
    fn plays_stereo(&self, tones: [f64; 2]) {
        self.plays_in(tones, RATE as usize / 100, 1e-2);
    }

    /// Waits for half a second in which every `block` of frames has its
    /// tones at half of full scale, and at most `most` of its power in
    /// anything else. A busy machine may spoil a try.
    #[track_caller]
    fn plays_in(&self, tones: [f64; 2], block: usize, most: f64) {
        let mut last = String::new();
        let end = Instant::now() + WAIT;
        while Instant::now() < end {
            let sides = self.next();
            match sides.iter().zip(tones).try_for_each(|(side, hz)| is_tone(side, hz, block, most)) {
                Ok(()) => return,
                Err(e) => last = e,
            }
        }
        panic!("no clean {tones:?}: {last}\n{}", pw("pw-link", &["--links"]));
    }

    #[track_caller]
    fn is_silent(&self) {
        // What was on its way when a stream stopped
        std::thread::sleep(Duration::from_millis(200));
        assert!(self.next().iter().flatten().all(|&s| s == 0.0));
    }
}

/// The amplitude of `hz` in `samples` (a single DFT bin)
fn amplitude(samples: &[f32], hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, &s) in samples.iter().enumerate() {
        let phase = TAU * hz * n as f64 / f64::from(RATE);
        re += f64::from(s) * phase.cos();
        im -= f64::from(s) * phase.sin();
    }
    2.0 * re.hypot(im) / samples.len() as f64
}

/// Pushes audio as a headset sends it, in packets of 7.5 ms, until dropped
struct Talker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Talker {
    /// `push` gets interleaved frames of one tone per channel
    fn start<const C: usize>(rate: u32, tones: [f64; C], mut push: impl FnMut(&[i16]) + Send + 'static) -> Talker {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            let packet = u64::from(rate) * 75 / 10_000;
            let started = Instant::now();
            let mut sent = 0u64;
            let mut pcm = Vec::new();
            while !stopped.load(Ordering::Acquire) {
                while (sent as f64) < started.elapsed().as_secs_f64() * f64::from(rate) {
                    pcm.clear();
                    for n in sent..sent + packet {
                        let at = |hz: f64| 0.5 * (TAU * hz * n as f64 / f64::from(rate)).sin();
                        pcm.extend(tones.map(|hz| (at(hz) * 32_768.0).round() as i16));
                    }
                    push(&pcm);
                    sent += packet;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        Talker { stop, thread: Some(thread) }
    }

    fn mono(renderer: &Renderer, hz: f64) -> Talker {
        let mut producer = renderer.producer();
        Talker::start(renderer.rate(), [hz], move |pcm| {
            producer.push(pcm);
        })
    }

    fn stereo(renderer: &StereoRenderer, tones: [f64; 2]) -> Talker {
        let mut producer = renderer.producer().unwrap();
        Talker::start(renderer.rate(), tones, move |pcm| {
            producer.push(pcm);
        })
    }
}

impl Drop for Talker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.thread.take().map(JoinHandle::join);
    }
}

#[track_caller]
fn wait(what: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < end, "no {what} after {WAIT:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn pw(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).stdin(Stdio::null()).output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Another silent output device
fn add_sink(name: &str) {
    let props = format!(
        "{{ factory.name=support.null-audio-sink media.class=Audio/Sink object.linger=true node.name={name} \
         node.description={name} audio.rate=48000 audio.position=[ FL FR ] }}"
    );
    pw("pw-cli", &["create-node", "adapter", &props]);
    wait("new device", || render_devices().unwrap().iter().any(|d| d.id == name));
}

fn remove(node: &str) {
    pw("pw-cli", &["destroy", node]);
}

#[track_caller]
fn default_is(id: &str) {
    wait(id, || default_render_device().as_deref() == Some(id));
}

#[test]
fn the_microphone_plays_on_both_channels_at_every_voice_rate() {
    let Some(_one) = session() else { return };
    let speakers = record(&output(SPEAKERS));
    for rate in [8000, 16_000, 32_000, 48_000] {
        let renderer = Renderer::open("", rate, 40).unwrap();
        let talker = Talker::mono(&renderer, 1000.0);
        speakers.plays(1000.0);
        let s = renderer.stats();
        println!("{rate} Hz: {s:?}");
        assert!(!renderer.ended());
        assert_eq!(s.overflow, 0, "{s:?}");
        // The prefill is all that waits
        assert!(s.queued < u64::from(rate) / 10, "{s:?}");
        drop(talker);
        let stopping = Instant::now();
        drop(renderer);
        assert!(stopping.elapsed() < Duration::from_millis(500), "stopping took {:?}", stopping.elapsed());
    }
    speakers.is_silent();
}

#[test]
fn stereo_keeps_left_and_right() {
    let Some(_one) = session() else { return };
    let speakers = record(&output(SPEAKERS));
    for rate in [44_100, 48_000] {
        let renderer = StereoRenderer::open("", rate, 150).unwrap();
        let _talker = Talker::stereo(&renderer, [1000.0, 1500.0]);
        speakers.plays_stereo([1000.0, 1500.0]);
        println!("{rate} Hz: {:?}", renderer.stats());
        assert_eq!(renderer.stats().overflow, 0);
    }
}

#[test]
fn a_signal_plays_until_it_is_dropped_or_its_device_goes() {
    let Some(_one) = session() else { return };
    add_sink("measured");
    let (speakers, measured) = (record(&output(SPEAKERS)), record(&output("measured")));
    // 1 kHz left and 1.5 kHz right at half of full scale, never corrected
    let signal = Signal::default();
    let plays = |r: &Recording| r.plays_in([1000.0, 1500.0], RATE as usize / 2, 1e-4);
    let player = SignalPlayer::open("measured", signal).unwrap();
    assert_eq!(player.rate(), 48_000);
    plays(&measured);
    speakers.is_silent();
    let default = SignalPlayer::open("", signal).unwrap();
    plays(&speakers);
    drop(default);
    speakers.is_silent();
    assert!(!player.ended());
    remove("measured");
    wait("end", || player.ended());
    assert_eq!(player.end_error(), Some("playing to the audio output failed: the device went away"));
}

#[test]
fn a_chosen_device_is_kept_and_its_end_is_told() {
    let Some(_one) = session() else { return };
    add_sink("chosen");
    let (speakers, chosen) = (record(&output(SPEAKERS)), record(&output("chosen")));
    let renderer = StereoRenderer::open("chosen", 48_000, 100).unwrap();
    let _talker = Talker::stereo(&renderer, [1000.0, 1500.0]);
    chosen.plays_stereo([1000.0, 1500.0]);
    speakers.is_silent();
    // Another default device changes nothing
    set_default_render_device("chosen").unwrap();
    default_is("chosen");
    set_default_render_device(SPEAKERS).unwrap();
    default_is(SPEAKERS);
    std::thread::sleep(Duration::from_millis(500));
    chosen.plays_stereo([1000.0, 1500.0]);
    speakers.is_silent();
    assert!(!renderer.ended());
    remove("chosen");
    wait("end", || renderer.ended());
    assert_eq!(renderer.end_error(), Some("playing to the audio output failed: the device went away"));
    speakers.is_silent();
    wait("missing device", || {
        matches!(StereoRenderer::open("chosen", 48_000, 100), Err(RenderError::DeviceNotFound(_)))
    });
}

#[test]
fn the_playback_follows_the_default_device() {
    let Some(_one) = session() else { return };
    add_sink("second");
    let (speakers, second) = (record(&output(SPEAKERS)), record(&output("second")));
    let renderer = Renderer::open("", 16_000, 40).unwrap();
    let _talker = Talker::mono(&renderer, 1000.0);
    speakers.plays(1000.0);
    set_default_render_device("second").unwrap();
    default_is("second");
    second.plays(1000.0);
    speakers.is_silent();
    remove("second");
    default_is(SPEAKERS);
    speakers.plays(1000.0);
    assert!(!renderer.ended());
    set_default_render_device(SPEAKERS).unwrap();
}

#[test]
fn nothing_piles_up_while_there_is_no_device() {
    let Some(_one) = session() else { return };
    let renderer = Renderer::open("", 16_000, 40).unwrap();
    let _talker = Talker::mono(&renderer, 1000.0);
    record(&output(SPEAKERS)).plays(1000.0);
    let (before, since) = (renderer.stats(), Instant::now());
    remove(SPEAKERS);
    std::thread::sleep(Duration::from_secs(3));
    let (alone, seconds) = (renderer.stats(), since.elapsed().as_secs_f64());
    // Back before anything can fail: the other tests need it
    add_sink(SPEAKERS);
    default_is(SPEAKERS);
    println!("{before:?}\n{alone:?}");
    assert!(!renderer.ended());
    assert_eq!(alone.overflow, 0, "{alone:?}");
    assert!(alone.queued < 1600, "{alone:?}");
    let taken = alone.frames_written + alone.silence_frames - before.frames_written - before.silence_frames;
    let due = seconds * 16_000.0;
    assert!((taken as f64 - due).abs() < 3200.0, "{taken} frames, {due} due");
    record(&output(SPEAKERS)).plays(1000.0);
    assert_eq!(renderer.stats().overflow, 0);
}

/// What another program records in two seconds, from the default input device
/// unless told which. As the program sees it: mono, 48 kHz, 16-bit.
fn pw_record(target: Option<&str>) -> Vec<f32> {
    let path = std::env::temp_dir().join(format!("bluecaster-heard-{}.wav", std::process::id()));
    let mut command = Command::new("pw-cat");
    command.args(["--record", "--rate", "48000", "--channels", "1", "--format", "s16"]);
    if let Some(t) = target {
        command.args(["--target", t]);
    }
    let mut child = command.arg(&path).stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    // It finishes the file on SIGINT
    pw("kill", &["-INT", &child.id().to_string()]);
    child.wait().unwrap();
    let file = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    file[44..].as_chunks::<2>().0.iter().map(|&b| f32::from(i16::from_le_bytes(b)) / 32_768.0).collect()
}

/// Whether some half second of `heard` is a 1 kHz tone at half of full scale,
/// without a gap or a click. In blocks of 10 ms, as in
/// [`Recording::plays_stereo`]: the microphone changes its speed slightly, too.
fn has_tone(heard: &[f32]) -> bool {
    let halves = heard.as_chunks::<{ RATE as usize / 2 }>().0;
    halves.iter().any(|part| is_tone(part, 1000.0, RATE as usize / 100, 1e-2).is_ok())
}

fn microphone_exists() -> bool {
    pw("pw-cli", &["ls", "Node"]).contains(&format!("node.name = \"{OWN_MICROPHONE}\""))
}

#[test]
fn applications_record_the_own_microphone() {
    let Some(_one) = session() else { return };
    let speakers = record(&output(SPEAKERS));
    for rate in [16_000, 32_000] {
        let renderer = Renderer::open(OWN_MICROPHONE, rate, 40).unwrap();
        let talker = Talker::mono(&renderer, 1000.0);
        wait("microphone", microphone_exists);
        assert!(has_tone(&pw_record(Some(OWN_MICROPHONE))), "{rate} Hz");
        // Nobody records for longer than the session manager waits before it
        // suspends a device: nothing old is left for the next one
        std::thread::sleep(Duration::from_secs(7));
        let s = renderer.stats();
        println!("{rate} Hz: {s:?}");
        assert_eq!(s.overflow, 0, "{s:?}");
        assert!(s.queued < u64::from(rate) / 10, "{s:?}");
        let heard = record(&Source::CaptureDevice { id: OWN_MICROPHONE.into() });
        heard.plays(1000.0);
        assert!(!renderer.ended());
        drop(talker);
        drop(renderer);
        wait("end of the microphone", || !microphone_exists());
    }
    speakers.is_silent();
    // It is not for BlueCaster to send
    assert!(!capture_devices().unwrap().iter().any(|d| d.id == OWN_MICROPHONE));
}

#[test]
fn the_own_microphone_is_the_default_input_while_connected() {
    let Some(_one) = session() else { return };
    let before = "test-microphone";
    let props = format!(
        "{{ factory.name=support.null-audio-sink media.class=Audio/Source/Virtual object.linger=true \
         node.name={before} node.description={before} audio.rate=48000 audio.position=[ MONO ] }}"
    );
    pw("pw-cli", &["create-node", "adapter", &props]);
    let default = || default_capture_device(EndpointRole::Console);
    wait("the PC's microphone", || default().as_deref() == Some(before));
    let configured = || pw("pw-metadata", &["0", "default.configured.audio.source"]);
    let choice = configured();
    let ours = paired_capture_device(OWN_MICROPHONE).unwrap();
    // Two streams, as after a lost link. Once per role, as the core does it,
    // and before the microphone exists
    for _ in 0..2 {
        for role in EndpointRole::ALL {
            set_default_capture_device(&ours, role).unwrap();
        }
        wait("choice", || default().as_deref() == Some(OWN_MICROPHONE));
        let renderer = Renderer::open(OWN_MICROPHONE, 16_000, 40).unwrap();
        let _talker = Talker::mono(&renderer, 1000.0);
        wait("microphone", || pw("pw-metadata", &["0", "default.audio.source"]).contains(OWN_MICROPHONE));
        assert!(has_tone(&pw_record(None)));
    }
    // The stream has ended, and the choice is still BlueCaster's to undo
    wait("end of the microphone", || !microphone_exists());
    assert_eq!(default().as_deref(), Some(OWN_MICROPHONE));
    for role in EndpointRole::ALL {
        set_default_capture_device(before, role).unwrap();
    }
    wait("the PC's microphone", || default().as_deref() == Some(before));
    assert_eq!(configured(), choice);
    remove(before);
}

#[test]
fn a_restart_of_pipewire_ends_the_playback_and_it_opens_again() {
    let Some(_one) = session() else { return };
    let renderer = Renderer::open("", 16_000, 40).unwrap();
    let pid = std::fs::read_to_string(format!("{}/pipewire.pid", std::env::var("XDG_RUNTIME_DIR").unwrap())).unwrap();
    pw("kill", &[&pid]);
    wait("end", || renderer.ended());
    assert_eq!(renderer.end_error(), Some("playing to the audio output failed: PipeWire stopped"));
    // The session starts it again; the silent device is new too
    wait("PipeWire", || render_devices().is_ok());
    wait("session manager", || pw("pw-cli", &["ls", "Metadata"]).contains("\"default\""));
    add_sink(SPEAKERS);
    default_is(SPEAKERS);
    let renderer = Renderer::open("", 16_000, 40).unwrap();
    let _talker = Talker::mono(&renderer, 1000.0);
    record(&output(SPEAKERS)).plays(1000.0);
}
