//! The source on an in-memory cable that behaves as the driver does: it
//! copies what is played into the oldest pending read, and drops what finds
//! none.

use std::collections::VecDeque;

use audio_driver_proto::{
    ALL_CAPABILITIES, CAP_WRITE, FLAG_END, FLAG_PROTECTED, Format as StreamFormat, WriteHeader, Written,
};

use super::*;
use crate::ClockRate;

const S16: StreamFormat = StreamFormat { sample_rate: 48_000, channels: 2, container_bits: 16, valid_bits: 16 };
const S24: StreamFormat = StreamFormat { container_bits: 32, valid_bits: 24, ..S16 };
/// Longer than any wait of the code under test
const LONG: Duration = Duration::from_secs(20);

struct Driver {
    version: Vec<u8>,
    status: Status,
    /// The rate corrections it got, and what it answers
    rates: Vec<i32>,
    rate: Result<(), Code>,
    /// The writes it got
    writes: Vec<Vec<u8>>,
    /// What Port::open answers
    open: Result<(), Code>,
    handles: usize,
    opened: usize,
    pending: usize,
    completed: VecDeque<Vec<u8>>,
    /// Reads fail with this from now on
    failure: Option<Code>,
    removal: Option<Arc<Removal>>,
}

#[derive(Clone)]
struct FakePort {
    cables: Vec<Cable>,
    driver: Arc<(Mutex<Driver>, Condvar)>,
    let_go: Arc<Mutex<Option<Instant>>>,
}

fn cable(number: u32) -> Cable {
    Cable { number: Some(number), path: format!("cable {number}") }
}

impl FakePort {
    fn new() -> FakePort {
        let driver = Driver {
            version: VersionInfo::current([1, 0, 0, 0]).to_bytes().to_vec(),
            status: Status::default(),
            rates: Vec::new(),
            rate: Ok(()),
            writes: Vec::new(),
            open: Ok(()),
            handles: 0,
            opened: 0,
            pending: 0,
            completed: VecDeque::new(),
            failure: None,
            removal: None,
        };
        FakePort {
            cables: vec![cable(2), cable(1)],
            driver: Arc::new((Mutex::new(driver), Condvar::new())),
            let_go: Arc::default(),
        }
    }

    fn driver(&self) -> MutexGuard<'_, Driver> {
        lock(&self.driver.0)
    }

    /// Completes the oldest pending read, if there is one
    fn complete(&self, header: PacketHeader, audio: &[u8]) -> bool {
        let mut driver = self.driver();
        if driver.pending == 0 {
            return false;
        }
        driver.pending -= 1;
        let mut read = header.to_bytes().to_vec();
        read.extend_from_slice(audio);
        driver.completed.push_back(read);
        self.driver.1.notify_all();
        true
    }

    /// `frames` frames of silence-free audio from `position` on
    fn play(&self, stream: u32, format: StreamFormat, position: u64, frames: usize) -> bool {
        let audio = vec![0x20; frames * format.block()];
        self.complete(header(stream, format, position, audio.len()), &audio)
    }

    fn end(&self, stream: u32, format: StreamFormat) -> bool {
        self.complete(PacketHeader { flags: FLAG_END, ..header(stream, format, 0, 0) }, &[])
    }

    fn fail(&self, code: Code) {
        self.driver().failure = Some(code);
        self.driver.1.notify_all();
    }

    /// Windows' notice, on a thread of its own as in Windows: how many
    /// handles were open when it was answered
    fn notice(&self, notice: Notice) -> usize {
        let port = self.clone();
        thread::spawn(move || {
            let removal = port.driver().removal.clone().expect("open");
            removal.on_notice(notice);
            port.driver().handles
        })
        .join()
        .unwrap()
    }
}

fn header(stream: u32, format: StreamFormat, position: u64, bytes: usize) -> PacketHeader {
    PacketHeader { position, written: 0, stream, flags: 0, format, bytes: bytes as u32, levels: [0; 2] }
}

struct Closed(Arc<Removal>);

impl Drop for Closed {
    fn drop(&mut self) {
        self.0.closed();
    }
}

struct Handle(FakePort);

impl Drop for Handle {
    fn drop(&mut self) {
        let mut driver = self.0.driver();
        driver.handles -= 1;
        driver.pending = 0;
        driver.completed.clear();
    }
}

struct FakeDevice {
    handle: Handle,
    _closed: Closed,
}

impl Port for FakePort {
    type Device = FakeDevice;

    fn cables(&self) -> Result<Vec<Cable>, Code> {
        Ok(self.cables.clone())
    }

    fn open(&self, path: &str, removal: &Arc<Removal>) -> Result<FakeDevice, Code> {
        assert!(self.cables.iter().any(|c| c.path == path));
        let mut driver = self.driver();
        driver.open?;
        driver.handles += 1;
        driver.opened += 1;
        driver.removal = Some(removal.clone());
        Ok(FakeDevice { handle: Handle(self.clone()), _closed: Closed(removal.clone()) })
    }

    fn let_go(&self) -> &Mutex<Option<Instant>> {
        &self.let_go
    }
}

impl Device for FakeDevice {
    fn ask(&self, request: u32, room: usize) -> Result<Vec<u8>, Code> {
        let driver = self.handle.0.driver();
        let mut answer = match request {
            ioctl::GET_VERSION => driver.version.clone(),
            ioctl::GET_STATUS => driver.status.to_bytes().to_vec(),
            other => panic!("request {other:#x}"),
        };
        answer.truncate(room);
        Ok(answer)
    }

    fn set_rate(&self, ppb: i32) -> Result<(), Code> {
        let mut driver = self.handle.0.driver();
        driver.rates.push(ppb);
        driver.rate
    }

    fn write(&self, input: &[u8]) -> Result<Vec<u8>, Code> {
        let mut driver = self.handle.0.driver();
        if let Some(code) = driver.failure {
            return Err(code);
        }
        driver.writes.push(input.to_vec());
        Ok(Written { fill: 7, recording: 44_100, restarts: 1, skipped: 2, catching_up: 3 }.to_bytes().to_vec())
    }

    fn begin(&mut self) -> Result<(), Code> {
        self.handle.0.driver().pending = PENDING_READS;
        Ok(())
    }

    fn read(&mut self, wait: Duration, take: &mut dyn FnMut(&[u8])) -> Result<bool, Code> {
        let (driver, changed) = &*self.handle.0.driver;
        let idle = |d: &mut Driver| d.completed.is_empty() && d.failure.is_none();
        let mut driver = changed.wait_timeout_while(lock(driver), wait, idle).unwrap().0;
        let Some(read) = driver.completed.pop_front() else {
            return driver.failure.map_or(Ok(false), Err);
        };
        drop(driver);
        take(&read);
        self.handle.0.driver().pending += 1;
        Ok(true)
    }
}

#[derive(Default)]
struct Heard {
    samples: Vec<f32>,
    silence: usize,
    gaps: Vec<Option<u64>>,
}

/// Holds the reading thread up while the test has `gate` locked
struct TestSink {
    heard: Arc<Mutex<Heard>>,
    gate: Arc<Mutex<()>>,
}

impl Sink for TestSink {
    fn audio(&mut self, data: &[u8], frames: usize, format: Format) {
        assert_eq!(data.len(), frames * format.bytes_per_frame());
        let samples = data.as_chunks::<4>().0.iter().map(|&s| f32::from_le_bytes(s));
        lock(&self.heard).samples.extend(samples);
        drop(lock(&self.gate));
    }
    fn silence(&mut self, frames: usize, _format: Format) {
        lock(&self.heard).silence += frames;
    }
    fn discontinuity(&mut self, lost_frames: Option<u64>) {
        lock(&self.heard).gaps.push(lost_frames);
    }
}

struct Rig {
    port: FakePort,
    heard: Arc<Mutex<Heard>>,
    gate: Arc<Mutex<()>>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

fn options(rate: Option<u32>, fill_silence: bool) -> CaptureOptions {
    CaptureOptions { preferred_rate: rate, fill_silence, ..CaptureOptions::default() }
}

impl Rig {
    fn start(rate: u32, fill_silence: bool) -> Rig {
        let port = FakePort::new();
        let opened = Opened::open(port.clone(), None, &options(Some(rate), fill_silence)).unwrap();
        let (heard, gate) = (Arc::default(), Arc::default());
        let sink = TestSink { heard: Arc::clone(&heard), gate: Arc::clone(&gate) };
        let (thread, shared) = opened.start(Box::new(sink)).unwrap();
        Rig { port, heard, gate, shared, thread: Some(thread) }
    }

    fn until(&self, what: &str, done: impl Fn(&Rig) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(start.elapsed() < LONG, "never: {what}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Everything played has reached the sink
    fn heard_all(&self) {
        self.until("every read taken", |r| r.port.driver().pending == PENDING_READS);
    }

    fn lost(&self) -> (u64, u64) {
        (self.shared.discontinuities.load(Ordering::Relaxed), self.shared.lost_frames.load(Ordering::Relaxed))
    }

    /// Waits for the source to end by itself
    fn ended(&mut self) -> EndReason {
        self.until("the end", |r| r.shared.ended.load(Ordering::Acquire));
        self.thread.take().unwrap().join().unwrap();
        *self.shared.end_reason.get().unwrap()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[test]
fn a_number_chooses_one_cable_and_none_the_lowest() {
    let unnumbered = Cable { number: None, path: "other".into() };
    let all = || vec![unnumbered.clone(), cable(12), cable(3)];
    assert_eq!(choose(all(), None), Some(cable(3)));
    assert_eq!(choose(all(), Some(12)), Some(cable(12)));
    assert_eq!(choose(all(), Some(4)), None);
    assert_eq!(choose(vec![unnumbered.clone()], None), Some(unnumbered));
    assert_eq!(choose(vec![], None), None);
}

#[test]
fn nothing_is_open_before_the_start_and_after_the_stop() {
    let port = FakePort::new();
    let opened = Opened::open(port.clone(), Some(2), &options(None, false)).unwrap();
    assert_eq!(port.driver().opened, 1);
    assert_eq!(port.driver().handles, 0);
    // Nothing plays and no rate is asked for: the usual one
    assert_eq!(opened.format, Format { sample_rate: 48_000, channels: 2, sample_format: SampleFormat::F32 });
    let mut rig = Rig::start(48_000, false);
    assert_eq!(rig.port.driver().handles, 1);
    rig.shared.stop.store(true, Ordering::Release);
    rig.thread.take().unwrap().join().unwrap();
    assert_eq!(rig.port.driver().handles, 0);
    assert!(!rig.shared.ended.load(Ordering::Relaxed));
}

#[test]
fn without_a_wanted_rate_the_source_has_the_playing_streams() {
    let port = FakePort::new();
    port.driver().status.speaker = Some(StreamFormat { sample_rate: 96_000, ..S24 });
    assert_eq!(Opened::open(port.clone(), None, &options(None, false)).unwrap().format.sample_rate, 96_000);
    assert_eq!(Opened::open(port, None, &options(Some(44_100), false)).unwrap().format.sample_rate, 44_100);
}

#[test]
fn a_cable_that_cannot_be_read_is_refused_and_closed() {
    let refusal = |change: &dyn Fn(&mut Driver)| {
        let port = FakePort::new();
        change(&mut port.driver());
        let e = Opened::open(port.clone(), None, &options(None, false)).err().expect("refused");
        assert_eq!(port.driver().handles, 0);
        e
    };
    let version = |v: VersionInfo| move |d: &mut Driver| d.version = v.to_bytes().to_vec();
    let ours = VersionInfo::current([1, 0, 0, 0]);
    let e = refusal(&version(VersionInfo { protocol_major: ours.protocol_major + 1, ..ours }));
    assert!(e.to_string().contains("does not match"), "{e}");
    let e = refusal(&version(VersionInfo { magic: 1, ..ours }));
    assert!(e.to_string().contains("did not answer"), "{e}");
    let e = refusal(&version(VersionInfo { capabilities: CAP_STATUS, ..ours }));
    assert!(e.to_string().contains("lacks"), "{e}");
    refusal(&|d| d.version.truncate(4));
    // A core that is neither the service nor elevated
    assert!(refusal(&|d| d.open = Err(5)).access_denied());
    assert!(matches!(refusal(&|d| d.open = Err(code::FILE_NOT_FOUND)), CaptureError::DeviceNotFound(_)));
    // Another program reads it
    assert_eq!(refusal(&|d| d.status.reader = true).hresult(), Some(0x8007_0020));
    let e = Opened::open(FakePort::new(), Some(7), &options(None, false)).err().unwrap();
    assert!(matches!(e, CaptureError::DeviceNotFound(_)), "{e}");
    // A driver without the status (protocol 1.0) can be read
    let port = FakePort::new();
    version(VersionInfo { capabilities: ALL_CAPABILITIES & !CAP_STATUS, ..ours })(&mut port.driver());
    assert!(Opened::open(port, None, &options(None, false)).is_ok());
}

#[test]
fn samples_of_every_container_arrive_unchanged() {
    let rig = Rig::start(48_000, false);
    let packed = StreamFormat { container_bits: 24, valid_bits: 24, ..S16 };
    let sample = 0x12_3456;
    let play = |stream, format, audio: &[u8]| assert!(rig.port.complete(header(stream, format, 0, audio.len()), audio));
    play(1, S16, &[0x00, 0x40, 0x00, 0x80]);
    play(2, packed, &[0x56, 0x34, 0x12, 0x00, 0x00, 0xC0]);
    play(3, S24, &[0x00, 0x56, 0x34, 0x12, 0x00, 0x00, 0x00, 0xC0]);
    rig.heard_all();
    let precise = sample as f32 / 8_388_608.0;
    assert_eq!(lock(&rig.heard).samples, [0.5, -1.0, precise, -0.5, precise, -0.5]);
    // Another stream each time, from its start: nothing is missing
    assert_eq!(rig.lost(), (0, 0));
}

#[test]
fn a_format_change_keeps_the_sources_format() {
    let rig = Rig::start(48_000, false);
    for i in 0..10 {
        assert!(rig.port.play(1, S16, i * 480, 480));
    }
    assert!(rig.port.end(1, S16));
    let fast = StreamFormat { sample_rate: 96_000, ..S24 };
    for i in 0..10 {
        assert!(rig.port.play(2, fast, i * 960, 960));
    }
    rig.heard_all();
    // 100 ms each, the converted part short by the filter's reach
    let frames = rig.shared.frames.load(Ordering::Relaxed);
    assert!((9_500..=9_600).contains(&frames), "{frames}");
    assert_eq!(rig.lost(), (0, 0));
    assert_eq!(rig.shared.period_us.load(Ordering::Relaxed), 10_000);
}

#[test]
fn joining_a_stream_is_no_loss_but_a_jump_in_it_is() {
    let rig = Rig::start(48_000, false);
    let fast = StreamFormat { sample_rate: 96_000, ..S16 };
    assert!(rig.port.play(4, fast, 1_000_000, 960));
    assert!(rig.port.play(4, fast, 1_000_960, 960));
    rig.heard_all();
    assert_eq!(rig.lost(), (0, 0));
    // Two packets missing: counted in the source's frames
    assert!(rig.port.play(4, fast, 1_003_840, 960));
    rig.heard_all();
    assert_eq!(rig.lost(), (1, 960));
    // The next stream's start is missing
    assert!(rig.port.play(5, fast, 960, 960));
    rig.heard_all();
    assert_eq!(rig.lost(), (2, 1_440));
    assert_eq!(lock(&rig.heard).gaps, [Some(960), Some(480)]);
}

#[test]
fn a_stream_that_starts_again_begins_at_zero() {
    let rig = Rig::start(48_000, false);
    assert!(rig.port.play(1, S16, 0, 480));
    assert!(rig.port.end(1, S16));
    assert!(rig.port.play(1, S16, 0, 480));
    // This time the end found no pending read
    assert!(rig.port.play(1, S16, 0, 480));
    rig.heard_all();
    assert_eq!(rig.lost(), (0, 0));
    assert_eq!(rig.shared.frames.load(Ordering::Relaxed), 1_440);
}

#[test]
fn a_reader_that_falls_behind_counts_what_it_lost() {
    let rig = Rig::start(48_000, false);
    let held = lock(&rig.gate);
    // One in the sink, the others in the reads, the rest dropped
    let played = PENDING_READS as u64 + 40;
    let taken = (0..played).filter(|i| rig.port.play(1, S16, i * 480, 480)).count() as u64;
    assert!((PENDING_READS as u64..played).contains(&taken), "{taken}");
    drop(held);
    rig.heard_all();
    assert_eq!(rig.lost(), (0, 0));
    // The loss shows with the next packet
    assert!(rig.port.play(1, S16, played * 480, 480));
    rig.heard_all();
    assert_eq!(rig.lost(), (1, (played - taken) * 480));
    assert_eq!(rig.shared.frames.load(Ordering::Relaxed), (taken + 1) * 480);
}

#[test]
fn silence_fills_what_nothing_plays() {
    let rig = Rig::start(48_000, true);
    rig.until("the fill", |r| r.shared.filled_frames.load(Ordering::Relaxed) > 0);
    // Protected audio and a quiet app: silence too, but not filled
    let filled =
        || rig.shared.silence_frames.load(Ordering::Relaxed) - rig.shared.filled_frames.load(Ordering::Relaxed);
    let quiet = vec![0; 480 * S16.block()];
    let protected = PacketHeader { flags: FLAG_PROTECTED, ..header(1, S16, 0, quiet.len()) };
    assert!(rig.port.complete(protected, &quiet));
    rig.heard_all();
    assert_eq!(filled(), 480);
    assert_eq!(rig.shared.frames.load(Ordering::Relaxed), 0);
    assert!(rig.port.play(1, S16, 480, 480));
    rig.heard_all();
    assert_eq!(rig.shared.frames.load(Ordering::Relaxed), 480);
    assert!(lock(&rig.heard).gaps.is_empty());

    // Without the fill, silence is audio
    let rig = Rig::start(48_000, false);
    assert!(rig.port.complete(protected, &quiet));
    rig.heard_all();
    assert_eq!(rig.shared.frames.load(Ordering::Relaxed), 480);
}

#[test]
fn a_device_that_goes_away_ends_the_source() {
    for (failure, reason) in [
        (1167, EndReason::DeviceInvalidated),
        (995, EndReason::DeviceInvalidated),
        (code::SHARING_VIOLATION, EndReason::Error(0x8007_0020)),
    ] {
        let mut rig = Rig::start(48_000, true);
        assert!(rig.port.play(1, S16, 0, 480));
        rig.heard_all();
        rig.port.fail(failure);
        assert_eq!(rig.ended(), reason);
        assert_eq!(rig.port.driver().handles, 0);
        assert_eq!(rig.shared.frames.load(Ordering::Relaxed), 480);
    }
}

#[test]
fn a_read_that_makes_no_sense_ends_the_source() {
    for bad in [header(0, S16, 0, 0), header(1, StreamFormat { channels: 6, ..S16 }, 0, 0)] {
        let mut rig = Rig::start(48_000, false);
        assert!(rig.port.complete(bad, &[]));
        assert_eq!(rig.ended(), EndReason::Error(0));
        assert_eq!(rig.port.driver().handles, 0);
    }
}

#[test]
fn the_device_is_closed_before_windows_gets_its_answer() {
    for notice in [Notice::QueryRemove, Notice::RemovePending] {
        let mut rig = Rig::start(48_000, true);
        assert_eq!(rig.port.notice(notice), 0, "{notice:?}: a handle is still open");
        assert_eq!(rig.ended(), EndReason::DeviceInvalidated);
        // The session tries again at once: not until Windows is through
        let again = || Opened::open(rig.port.clone(), None, &options(None, false));
        let opened = rig.port.driver().opened;
        assert!(again().is_err());
        assert_eq!(rig.port.driver().opened, opened);
        *lock(&rig.port.let_go) = Some(Instant::now() - REOPEN_PAUSE);
        assert!(again().is_ok());
    }
}

#[test]
fn a_device_already_gone_is_closed_and_one_that_stays_is_read_on() {
    let mut rig = Rig::start(48_000, false);
    assert_eq!(rig.port.notice(Notice::QueryRemoveFailed), 1);
    assert!(rig.port.play(1, S16, 0, 480));
    rig.heard_all();
    rig.port.notice(Notice::RemoveComplete);
    assert_eq!(rig.ended(), EndReason::DeviceInvalidated);
    assert_eq!(rig.port.driver().handles, 0);
}

#[test]
fn a_sink_that_panics_still_closes_the_device() {
    struct Panics;
    impl Sink for Panics {
        fn audio(&mut self, _data: &[u8], _frames: usize, _format: Format) {
            panic!("the sink of this test")
        }
        fn silence(&mut self, _frames: usize, _format: Format) {}
    }
    let port = FakePort::new();
    let opened = Opened::open(port.clone(), None, &options(None, false)).unwrap();
    let (thread, shared) = opened.start(Box::new(Panics)).unwrap();
    assert!(port.play(1, S16, 0, 480));
    assert!(thread.join().is_err());
    assert_eq!(shared.end_reason.get(), Some(&EndReason::Panicked));
    assert_eq!(port.driver().handles, 0);
}

#[test]
fn the_speakers_volume_reaches_the_samples() {
    use audio_driver_proto::volume::{DECIBEL, SILENT};

    let rig = Rig::start(48_000, false);
    let full = f32::from(0x2020i16) / 32768.0;
    let play = |position: u64, levels: [i32; 2]| {
        let audio = vec![0x20; 4800 * S16.block()];
        rig.port.complete(PacketHeader { levels, ..header(1, S16, position, audio.len()) }, &audio)
    };
    // 20 dB down on the right, then muted, then full again
    assert!(play(0, [0, -20 * DECIBEL]) && play(4800, [SILENT; 2]) && play(9600, [0; 2]) && play(14_400, [0; 2]));
    rig.heard_all();
    let heard = lock(&rig.heard);
    let frames = heard.samples.as_chunks::<2>().0;
    assert_eq!(frames.len(), 4 * 4800);
    // A stream starts at its volume
    for [left, right] in &frames[..4800] {
        assert_eq!(*left, full);
        assert!((right - full / 10.0).abs() < 1e-6);
    }
    // The mute takes 20 ms and has no step in it
    let steps = frames[4799..].windows(2).map(|w| (w[1][0] - w[0][0]).abs());
    assert!(steps.fold(0.0, f32::max) <= full / 950.0);
    assert!(frames[4800 + 961..9600].iter().all(|f| *f == [0.0; 2]));
    assert!(frames[9600 + 961..].iter().all(|f| *f == [full; 2]));
}

#[test]
fn the_cable_follows_the_clock_only_while_something_plays() {
    let rig = Rig::start(48_000, true);
    let clock = ClockRate(rig.shared.clone());
    // Nothing plays: the silence runs on the PC's clock
    assert!(!clock.follow(40));
    rig.until("the correction", |r| r.port.driver().rates == [40_000]);
    assert!(rig.port.play(1, S16, 0, 480));
    rig.until("the cable follows", |_| clock.follow(-25));
    rig.until("the next correction", |r| r.port.driver().rates == [40_000, -25_000]);
    rig.until("silence again", |_| !clock.follow(-25));
    assert_eq!(rig.port.driver().rates.len(), 2);
}

#[test]
fn a_driver_that_refuses_a_correction_is_not_asked_again() {
    let rig = Rig::start(48_000, false);
    let clock = ClockRate(rig.shared.clone());
    rig.port.driver().rate = Err(87);
    assert!(rig.port.play(1, S16, 0, 480));
    rig.until("the cable would follow", |_| clock.follow(0));
    clock.follow(40);
    rig.until("the refusal", |_| !clock.follow(40));
    clock.follow(50);
    assert!(rig.port.play(1, S16, 480, 480));
    rig.heard_all();
    assert!(!clock.follow(50));
    assert_eq!(rig.port.driver().rates, [40_000]);
}

/// A driver of protocol 2.0
#[test]
fn a_driver_without_the_correction_gets_none() {
    let port = FakePort::new();
    let ours = VersionInfo::current([1, 0, 0, 0]);
    port.driver().version = VersionInfo { capabilities: ours.capabilities & !CAP_RATE, ..ours }.to_bytes().to_vec();
    let (_, told) = connect(&port, None, &Arc::default(), CAP_READ).unwrap();
    assert!(!told.rate && told.status.is_some());
}

#[test]
fn a_cable_in_the_diagnostics() {
    use audio_driver_proto::volume::{DECIBEL, SILENT};

    assert_eq!(describe(Some(3), None), "Cable 3: no answer from the driver");
    let idle = describe(None, Some(&Status::default()));
    assert!(idle.starts_with("Another cable: playing nothing, recording nothing, read directly no;"), "{idle}");
    let status = Status {
        speaker: Some(S24),
        microphone: Some(S16),
        protected: true,
        reader: true,
        missed: 1,
        lost: 2,
        dropped: 3,
        held_ms: 4,
        levels: [-DECIBEL * 6, SILENT],
        rate_ppb: -12_500,
        ..Status::default()
    };
    assert_eq!(
        describe(Some(1), Some(&status)),
        "Cable 1: playing 48000 Hz 24 bit, recording 48000 Hz 16 bit, copy-protected, read directly yes; \
         volume -6.0 dB / silent; -12.5 ppm; frames late 1, lost 2, unread 3; waited 4 ms"
    );
    let written = Status { writer: Some(S16), fill: 1900, restarts: 1, skipped: 5, ..Status::default() };
    let line = describe(Some(1), Some(&written));
    let part = "read directly no, written directly at 48000 Hz (1900 frames ahead, 1 restarts, 5 left out); volume";
    assert!(line.contains(part), "{line}");
}

#[test]
fn a_microphone_is_taken_and_given_back() {
    let port = FakePort::new();
    let mut microphone = Microphone::open(port.clone(), 2).unwrap();
    let written = microphone.write(48_000, 40_000, &[[1, -1], [256, 0]]).unwrap();
    assert_eq!(written, Written { fill: 7, recording: 44_100, restarts: 1, skipped: 2, catching_up: 3 });
    let input = port.driver().writes.pop().unwrap();
    let (header, audio) = audio_driver_proto::check::write(&input).unwrap();
    assert_eq!(header, WriteHeader { format: S16, target_us: 40_000 });
    assert_eq!(audio, [1, 0, 0xFF, 0xFF, 0, 1, 0, 0]);
    microphone.set_rate(-5).unwrap();
    assert_eq!(port.driver().rates, [-5]);
    // Windows wants the device: the handle has to go
    assert!(!microphone.wanted_back());
    let notice = {
        let port = port.clone();
        thread::spawn(move || port.notice(Notice::QueryRemove))
    };
    while !microphone.wanted_back() {
        thread::sleep(Duration::from_millis(1));
    }
    drop(microphone);
    assert_eq!(notice.join().unwrap(), 0);
    // And it is not taken again at once
    assert!(Microphone::open(port, 2).is_err());
}

#[test]
fn a_microphone_that_cannot_be_taken_is_refused() {
    let refused = |change: &dyn Fn(&mut Driver)| {
        let port = FakePort::new();
        change(&mut port.driver());
        let refused = Microphone::open(port.clone(), 1).is_err();
        assert_eq!(port.driver().handles, 0);
        refused
    };
    assert!(!{
        let port = FakePort::new();
        Microphone::open(port, 1).is_err()
    });
    assert!(refused(&|d| d.status.reader = true));
    assert!(refused(&|d| d.status.writer = Some(S16)));
    let ours = VersionInfo::current([1, 0, 0, 0]);
    let old = VersionInfo { capabilities: ours.capabilities & !CAP_WRITE, ..ours };
    assert!(refused(&move |d| d.version = old.to_bytes().to_vec()));
    // A program that writes keeps readers off, too
    let port = FakePort::new();
    port.driver().status.writer = Some(S16);
    assert!(Opened::open(port, None, &options(None, false)).is_err());
}
