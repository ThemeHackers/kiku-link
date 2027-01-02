//! BlueCaster's own virtual audio cable as a source: what apps play to the
//! cable's speaker, read from its driver instead of through a loopback
//! (docs/virtual-audio-driver-dev.md; audio-driver-proto has the contract).
//!
//! This module holds everything but the Windows calls: which cable is read,
//! the handshake, the reading thread, and when the device is let go. [`Port`]
//! is where the devices are: `windows/cable.rs`, or an in-memory one in the
//! tests. `feed` turns the reads into audio for the [`Sink`].
//!
//! No handle is open before the source starts, and none stays open when
//! Windows wants to stop the device ([`Removal`]): an open one keeps the
//! driver from being disabled or updated until the PC restarts.
//!
//! Tested with the driver in a VM (audio-render's example `cable_microphone`).

mod feed;
mod microphone;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use audio_driver_proto::volume;
use audio_driver_proto::{CAP_RATE, CAP_READ, CAP_STATUS, PacketHeader, Status, VersionInfo, ioctl};

use crate::{CaptureError, CaptureOptions, DEFAULT_RATE, EndReason, Format, SampleFormat, Shared, Sink};
use feed::Feed;
pub(crate) use microphone::Microphone;

/// A Windows error code
pub(crate) type Code = u32;

/// Reads kept pending. They are the only buffer: 320 ms of the usual 10 ms
/// packets, 96 ms of the shortest (3 ms).
pub(crate) const PENDING_READS: usize = 32;
/// Bytes of audio a read has room for: more than 10 ms of the largest format
/// (7,680). A longer packet continues in the next read.
const READ_AUDIO: usize = 16 * 1024;
/// The buffer of a read
pub(crate) const READ_BYTES: usize = PacketHeader::SIZE + READ_AUDIO;

/// The longest wait for a read: how late the thread notices a stop and that
/// the device is wanted back
const WAIT: Duration = Duration::from_millis(10);
/// How long Windows' question is held up for the handle to close
const CLOSE_WAIT: Duration = Duration::from_secs(3);
/// No cable is opened for this long after one was let go. A session opens an
/// ended source again at once, which would keep the driver after all.
const REOPEN_PAUSE: Duration = Duration::from_secs(5);

mod code {
    use super::Code;

    pub const FILE_NOT_FOUND: Code = 2;
    pub const PATH_NOT_FOUND: Code = 3;
    pub const SHARING_VIOLATION: Code = 32;
    /// How the requests of a device that stops or is gone end
    pub const GONE: [Code; 8] = [
        FILE_NOT_FOUND,
        21,   // ERROR_NOT_READY
        22,   // ERROR_BAD_COMMAND
        31,   // ERROR_GEN_FAILURE
        433,  // ERROR_NO_SUCH_DEVICE
        995,  // ERROR_OPERATION_ABORTED
        1167, // ERROR_DEVICE_NOT_CONNECTED
        1617, // ERROR_DEVICE_REMOVED
    ];
}

/// A cable that runs
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cable {
    /// None for a device no cable tool created
    pub number: Option<u32>,
    /// What [`Port::open`] takes
    pub path: String,
}

/// Where the cables are
pub(crate) trait Port: Clone + Send + 'static {
    type Device: Device;

    fn cables(&self) -> Result<Vec<Cable>, Code>;
    /// Opens a cable's private device. From then on `removal` hears what
    /// Windows wants of the device ([`Removal::on_notice`]), and
    /// [`Removal::closed`] is called once its handle is closed.
    fn open(&self, path: &str, removal: &Arc<Removal>) -> Result<Self::Device, Code>;
    /// When a cable was last let go, for [`REOPEN_PAUSE`]
    fn let_go(&self) -> &Mutex<Option<Instant>>;
}

/// An open private device. Dropping it cancels its reads and closes it.
pub(crate) trait Device {
    /// One request that answers at once: the bytes returned, at most `room`
    fn ask(&self, request: u32, room: usize) -> Result<Vec<u8>, Code>;
    /// Makes the cable faster than the PC's clock, in parts per billion
    fn set_rate(&self, ppb: i32) -> Result<(), Code>;
    /// Puts audio on the microphone (ioctl::WRITE): the driver's answer
    fn write(&self, input: &[u8]) -> Result<Vec<u8>, Code>;
    /// Sends [`PENDING_READS`] reads of [`READ_BYTES`]
    fn begin(&mut self) -> Result<(), Code>;
    /// Hands the oldest read to `take` and sends it again; false when it did
    /// not complete within `wait`
    fn read(&mut self, wait: Duration, take: &mut dyn FnMut(&[u8])) -> Result<bool, Code>;
}

/// What Windows says about an open device
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Notice {
    /// It is to be disabled, updated or removed, unless a handle is still
    /// open once this has been answered
    QueryRemove,
    /// Another program refused: the device stays
    QueryRemoveFailed,
    RemovePending,
    RemoveComplete,
}

/// Lets a device go when Windows asks: between the thread of the notice and
/// the one that reads
#[derive(Default)]
pub(crate) struct Removal {
    asked: AtomicBool,
    closed: Mutex<bool>,
    changed: Condvar,
}

impl Removal {
    /// Answers a notice. Returns once the device is closed (or did not close
    /// in time) if Windows waits for that.
    pub fn on_notice(&self, notice: Notice) {
        match notice {
            Notice::QueryRemove | Notice::RemovePending => {
                self.asked.store(true, Ordering::Release);
                let closed = self.changed.wait_timeout_while(lock(&self.closed), CLOSE_WAIT, |closed| !*closed);
                if !*closed.unwrap_or_else(PoisonError::into_inner).0 {
                    tracing::warn!("cable: the device did not close in time");
                }
            }
            // Nothing waits for the handle any more
            Notice::RemoveComplete => self.asked.store(true, Ordering::Release),
            // By now the device is closed; the session opens it again
            Notice::QueryRemoveFailed => {}
        }
    }

    /// The device has to be closed
    fn asked(&self) -> bool {
        self.asked.load(Ordering::Acquire)
    }

    /// The device's handle is closed
    pub fn closed(&self) {
        *lock(&self.closed) = true;
        self.changed.notify_all();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a cable does, in one line for the diagnostics: formats, states and
/// counts, never its name
pub(crate) fn describe(number: Option<u32>, status: Option<&Status>) -> String {
    let cable = number.map_or_else(|| "Another cable".into(), |n| format!("Cable {n}"));
    let Some(s) = status else { return format!("{cable}: no answer from the driver") };
    let format = |f: Option<audio_driver_proto::Format>| {
        f.map_or_else(|| "nothing".into(), |f| format!("{} Hz {} bit", f.sample_rate, f.valid_bits))
    };
    let level = |level: i32| {
        if level == volume::SILENT {
            "silent".into()
        } else {
            format!("{:.1} dB", f64::from(level) / f64::from(volume::DECIBEL))
        }
    };
    format!(
        "{cable}: playing {}, recording {}{}, read directly {}{}; volume {} / {}; {:+.1} ppm; frames late {}, lost {}, \
         unread {}; waited {} ms",
        format(s.speaker),
        format(s.microphone),
        if s.protected { ", copy-protected" } else { "" },
        if s.reader { "yes" } else { "no" },
        s.writer.map_or_else(String::new, |f| {
            format!(
                ", written directly at {} Hz ({} frames ahead, {} restarts, {} left out)",
                f.sample_rate, s.fill, s.restarts, s.skipped
            )
        }),
        level(s.levels[0]),
        level(s.levels[1]),
        f64::from(s.rate_ppb) / 1000.0,
        s.missed,
        s.lost,
        s.dropped,
        s.held_ms
    )
}

/// The cable `number`; without a number, the one with the lowest
fn choose(mut cables: Vec<Cable>, number: Option<u32>) -> Option<Cable> {
    // Those without a number last
    cables.sort_by_key(|c| c.number.unwrap_or(u32::MAX));
    cables.into_iter().find(|c| number.is_none() || c.number == number)
}

fn failed(context: &'static str, code: Code) -> CaptureError {
    let message = std::io::Error::from_raw_os_error(code as i32).to_string();
    CaptureError::windows(context, hresult(code) as i32, message)
}

fn hresult(code: Code) -> u32 {
    // HRESULT_FROM_WIN32
    0x8007_0000 | (code & 0xFFFF)
}

fn refused(message: impl Into<String>) -> CaptureError {
    CaptureError::Wasapi { context: "opening the cable", message: message.into() }
}

/// What a cable told on opening
struct Told {
    /// None: the driver cannot tell
    status: Option<Status>,
    /// It takes a rate correction
    rate: bool,
}

/// Opens a cable and checks that its driver has the capabilities `needs`, and
/// that no other program reads or writes
fn connect<P: Port>(
    port: &P,
    number: Option<u32>,
    removal: &Arc<Removal>,
    needs: u64,
) -> Result<(P::Device, Told), CaptureError> {
    let not_found = || {
        CaptureError::DeviceNotFound(match number {
            Some(n) => format!("BlueCaster cable {n}"),
            None => "BlueCaster cable".into(),
        })
    };
    if lock(port.let_go()).is_some_and(|at| at.elapsed() < REOPEN_PAUSE) {
        return Err(refused("Windows is stopping or updating the device"));
    }
    let cables = port.cables().map_err(|e| failed("listing the cables", e))?;
    let cable = choose(cables, number).ok_or_else(not_found)?;
    let device = port.open(&cable.path, removal).map_err(|e| match e {
        code::FILE_NOT_FOUND | code::PATH_NOT_FOUND => not_found(),
        e => failed("opening the cable", e),
    })?;
    let answer = device.ask(ioctl::GET_VERSION, VersionInfo::SIZE).map_err(|e| failed("asking the cable", e))?;
    let version = VersionInfo::decode(&answer).ok_or_else(|| refused("a wrong version answer"))?;
    version.compatible().map_err(|e| refused(e.to_string()))?;
    if needs & !version.capabilities != 0 {
        return Err(refused("the driver is too old for this"));
    }
    let status = if version.capabilities & CAP_STATUS != 0 {
        let answer = device.ask(ioctl::GET_STATUS, Status::SIZE).map_err(|e| failed("asking the cable", e))?;
        Some(Status::decode(&answer).ok_or_else(|| refused("a wrong status answer"))?)
    } else {
        None
    };
    if status.is_some_and(|s| s.reader || s.writer.is_some()) {
        // The driver would refuse the first request
        return Err(failed("opening the cable", code::SHARING_VIOLATION));
    }
    let [major, minor, patch, _] = version.driver_version;
    tracing::debug!(
        "cable: driver {major}.{minor}.{patch}, protocol {}.{}, playing {:?}",
        version.protocol_major,
        version.protocol_minor,
        status.and_then(|s| s.speaker)
    );
    Ok((device, Told { status, rate: version.capabilities & CAP_RATE != 0 }))
}

/// A cable that can be read, not open yet
pub(crate) struct Opened<P> {
    /// 32-bit float stereo: a cable changes its format whenever an app asks
    /// for another one, a source keeps the one it was opened with
    pub format: Format,
    port: P,
    number: Option<u32>,
    options: CaptureOptions,
}

impl<P: Port> Opened<P> {
    /// Checks that cable `number` (None: the first one) is there and can be
    /// read, and closes it again
    pub fn open(port: P, number: Option<u32>, options: &CaptureOptions) -> Result<Opened<P>, CaptureError> {
        let (device, Told { status, .. }) = connect(&port, number, &Arc::default(), CAP_READ)?;
        drop(device);
        let playing = || Some(status?.speaker?.sample_rate);
        let rate = options.preferred_rate.filter(|&r| r > 0).or_else(playing).unwrap_or(DEFAULT_RATE);
        let format = Format { sample_rate: rate, channels: 2, sample_format: SampleFormat::F32 };
        Ok(Opened { format, port, number, options: options.clone() })
    }

    pub fn start(self, sink: Box<dyn Sink>) -> Result<(JoinHandle<()>, Arc<Shared>), CaptureError> {
        let shared = Arc::new(Shared::default());
        let thread_shared = shared.clone();
        let (ready, started) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("cable-read".into())
            .spawn(move || self.run(sink, &thread_shared, &ready))
            .map_err(|e| CaptureError::Thread(e.to_string()))?;
        match started.recv() {
            Ok(Ok(())) => Ok((thread, shared)),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err(CaptureError::ThreadGone)
            }
        }
    }

    fn run(self, sink: Box<dyn Sink>, shared: &Arc<Shared>, ready: &mpsc::SyncSender<Result<(), CaptureError>>) {
        let _guard = crate::PanicGuard(shared.clone());
        let removal = Arc::new(Removal::default());
        let opened = connect(&self.port, self.number, &removal, CAP_READ).and_then(|(mut device, told)| {
            device.begin().map(|()| (device, told)).map_err(|e| failed("reading the cable", e))
        });
        let (device, told) = match opened {
            Ok(opened) => opened,
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
        let _ = ready.send(Ok(()));
        tracing::info!("cable: reading, {} Hz", self.format.sample_rate);
        let _mmcss = crate::register_mmcss();
        let feed = Feed::new(self.format, &self.options, sink, shared.clone());
        let reason = read(device, told.rate, feed, &removal, shared, self.port.let_go());
        tracing::debug!(
            "cable: totals: {} frames, {} silence frames ({} filled), {} discontinuities ({} frames lost)",
            shared.frames.load(Ordering::Relaxed),
            shared.silence_frames.load(Ordering::Relaxed),
            shared.filled_frames.load(Ordering::Relaxed),
            shared.discontinuities.load(Ordering::Relaxed),
            shared.lost_frames.load(Ordering::Relaxed)
        );
        match reason {
            Some(reason) => {
                tracing::info!("cable: ended: {reason:?}");
                shared.end(reason);
            }
            None => tracing::info!("cable: stopped"),
        }
    }
}

/// Reads until the source is stopped (None) or ends. The device is closed on
/// return.
fn read(
    mut device: impl Device,
    mut corrects: bool,
    mut feed: Feed,
    removal: &Removal,
    shared: &Shared,
    let_go: &Mutex<Option<Instant>>,
) -> Option<EndReason> {
    let start = Instant::now();
    let mut ppm = 0;
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return None;
        }
        if removal.asked() {
            tracing::info!("cable: Windows stops the device, closing it");
            *lock(let_go) = Some(Instant::now());
            return Some(EndReason::DeviceInvalidated);
        }
        let wanted = shared.clock_ppm.load(Ordering::Relaxed);
        if corrects && wanted != ppm {
            if let Err(code) = device.set_rate(wanted.saturating_mul(1000)) {
                tracing::warn!("cable: a rate correction of {wanted} ppm failed: error {code}");
                corrects = false;
                shared.clock_follows.store(false, Ordering::Relaxed);
            } else {
                tracing::debug!("cable: runs {wanted:+} ppm against the PC's clock");
            }
            ppm = wanted;
        }
        let mut taken = Ok(());
        let read = device.read(WAIT, &mut |bytes| taken = feed.read(bytes, start.elapsed()));
        if let Err(e) = taken {
            tracing::warn!("cable: {e}");
            return Some(EndReason::Error(0));
        }
        if read == Ok(true) {
            shared.clock_follows.store(corrects, Ordering::Relaxed);
        }
        if let Err(code) = read {
            tracing::debug!("cable: reading failed: error {code}");
            return Some(if code::GONE.contains(&code) {
                EndReason::DeviceInvalidated
            } else {
                EndReason::Error(hresult(code))
            });
        }
        if feed.fill(start.elapsed()) {
            // The silence runs on the PC's clock
            shared.clock_follows.store(false, Ordering::Relaxed);
        }
    }
}
