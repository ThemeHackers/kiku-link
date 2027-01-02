//! Sony earbuds over LE Audio keep a setting of their own for that link:
//! high reliability, as they come, or low latency. With some of them
//! playback sounds cut while the microphone is on until it is low latency
//! (issue #1183), whatever LC3 presets the stream uses. The Sony app
//! changes it only on a phone with LE Audio.
//!
//! They take it over a GATT service with the frames [`super::sony`]
//! describes: one characteristic takes writes, one notifies. The commands
//! are in the second table. The protocol, as SonyHeadphonesClient (MIT,
//! THIRD_PARTY_LICENSES.md) documents it:
//!
//! - the function list has 62 when they have the setting
//! - `60 02` is answered by `61 02 count modes`, the modes they offer
//! - `66 02` is answered by `67 02 mode`
//! - `68 02 mode` sets it; they notify `69 02 mode result`, then end their
//!   LE link and come back with the new mode
//!
//! One earbud is asked; it passes a change on to the other. The LE link is
//! the one LE Audio streams over. The service is used for the moment of a
//! read or a change only ([`super::claims`]), so that an IPC client can use
//! it the rest of the time. Nothing is written unless the user chooses a
//! mode, and only a mode the earbuds list is ever written.
//!
//! Not tried with real earbuds yet: used only in developer mode
//! ([`super::Vendor::untested`]).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use link_api::{LeDeviceId, LeGattService, VendorHost};

use super::claims::{self, Claim};
use super::control::{BudsReport, Earbuds};
use super::gatt;
use super::sony::{self, Frames, Sequence, TYPE_ACK, TYPE_COMMAND, TYPE_COMMAND_2};
use crate::status::{BudsStatus, LeQuality, LeQualityStatus, NoiseMode};

const LOG_TARGET: &str = "bluecaster_core::vendor::sony_le";

/// 5b833e20-6bc7-4802-8e9a-723ceca4bd8f
pub const SERVICE: [u8; 16] =
    [0x5B, 0x83, 0x3E, 0x20, 0x6B, 0xC7, 0x48, 0x02, 0x8E, 0x9A, 0x72, 0x3C, 0xEC, 0xA4, 0xBD, 0x8F];

/// In the second table's function list: the setting is there
const FN_QUALITY: u8 = 0x62;
/// The setting's sub-type in the commands below
const QUALITY: u8 = 0x02;
const OFFERED: u8 = 0x60;
const OFFERED_ANSWER: u8 = 0x61;
const READ: u8 = 0x66;
const ANSWER: u8 = 0x67;
const WRITE: u8 = 0x68;
const NOTIFY: u8 = 0x69;

/// From a stream's start to the read: its set-up has the link first
const SETTLE: Duration = Duration::from_secs(2);
/// Before the next try, when an IPC client has the service open or the
/// earbuds did not answer, and how many tries there are
const AGAIN: Duration = Duration::from_secs(10);
const TRIES: u32 = 6;
const ACK_TIMEOUT: Duration = Duration::from_millis(1000);
const RESENDS: usize = 2;
const ANSWER_TIMEOUT: Duration = Duration::from_millis(1500);
/// From a write to its notification
const WRITE_WAIT: Duration = Duration::from_secs(3);
/// How often a wait looks whether the session ends
const STOP_LOOK: Duration = Duration::from_millis(100);
/// How long ending the session waits for its thread
const STOP_WAIT: Duration = Duration::from_secs(2);
/// Commands kept unread at most
const MAX_INBOX: usize = 32;

fn quality(value: u8) -> Option<LeQuality> {
    match value {
        0 => Some(LeQuality::HighReliability),
        1 => Some(LeQuality::LowLatency),
        2 => Some(LeQuality::LowLatencyLimitedEq),
        _ => None,
    }
}

fn value(q: LeQuality) -> u8 {
    match q {
        LeQuality::HighReliability => 0,
        LeQuality::LowLatency => 1,
        LeQuality::LowLatencyLimitedEq => 2,
    }
}

/// `61 02 count modes`: those known, in the earbuds' order
fn offered(payload: &[u8]) -> Option<Vec<LeQuality>> {
    let [OFFERED_ANSWER, QUALITY, count, modes @ ..] = payload else { return None };
    Some(modes.get(..usize::from(*count))?.iter().filter_map(|&m| quality(m)).collect())
}

/// The mode an answer (`67 02 mode`) or a notification (`69 02 mode
/// result`) tells. None: not known, or a change that failed.
fn mode(payload: &[u8]) -> Option<LeQuality> {
    match *payload {
        [ANSWER, QUALITY, m, ..] | [NOTIFY, QUALITY, m, 0, ..] => quality(m),
        _ => None,
    }
}

/// The characteristics that take commands (and whether with response) and
/// notify, of Sony's service: told by what they allow
fn characteristics(services: &[LeGattService]) -> Option<(u16, bool, u16)> {
    let chars = &services.iter().find(|s| s.uuid16 == 0 && s.uuid128 == SERVICE)?.chars;
    let with = |bits: u16| chars.iter().find(|c| c.properties & bits != 0);
    let command = with(gatt::WRITE | gatt::WRITE_WITHOUT_RESPONSE)?;
    let request = command.properties & gatt::WRITE_WITHOUT_RESPONSE == 0;
    Some((command.value_handle, request, with(gatt::NOTIFY)?.value_handle))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fail {
    /// None of the devices has the service, or the service not the setting
    NotThere,
    /// An IPC client has the service open
    Taken,
    NoAnswer,
    /// The link went, or the session ends
    Gone,
}

/// The earbuds' service, for the moment of a read or a change
struct Link<'a> {
    host: &'a dyn VendorHost,
    stop: &'a AtomicBool,
    device: LeDeviceId,
    command: u16,
    request: bool,
    notifications: Receiver<Vec<u8>>,
    frames: Frames,
    seq: Sequence,
    /// Commands received and not taken yet: their type and payload
    inbox: VecDeque<(u8, Vec<u8>)>,
    acks: VecDeque<u8>,
    _claim: Claim,
}

impl<'a> Link<'a> {
    /// On the first of `devices` that has the service
    fn open(host: &'a dyn VendorHost, devices: &[LeDeviceId], stop: &'a AtomicBool) -> Result<Link<'a>, Fail> {
        let mut fail = Fail::NotThere;
        for &device in devices {
            let Some((command, request, notify)) = characteristics(&host.le_services(device)) else { continue };
            let Some(claim) = claims::claim(device, SERVICE) else {
                fail = Fail::Taken;
                continue;
            };
            let Ok(notifications) = host.le_watch(device, notify) else {
                fail = Fail::NoAnswer;
                continue;
            };
            return Ok(Link {
                host,
                stop,
                device,
                command,
                request,
                notifications,
                frames: Frames::default(),
                seq: Sequence::default(),
                inbox: VecDeque::new(),
                acks: VecDeque::new(),
                _claim: claim,
            });
        }
        Err(fail)
    }

    fn write(&self, frame: Vec<u8>) -> Result<(), Fail> {
        gatt::write(self.host, self.device, self.command, self.request, frame).then_some(()).ok_or(Fail::Gone)
    }

    /// Takes the next notification: commands acknowledged and kept, ACKs
    /// noted
    fn pump(&mut self, deadline: Instant) -> Result<(), Fail> {
        let data = loop {
            if self.stop.load(Ordering::Acquire) {
                return Err(Fail::Gone);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.notifications.recv_timeout(left.min(STOP_LOOK)) {
                Ok(data) => break data,
                Err(RecvTimeoutError::Disconnected) => return Err(Fail::Gone),
                Err(RecvTimeoutError::Timeout) if left.is_zero() => return Err(Fail::NoAnswer),
                Err(RecvTimeoutError::Timeout) => {}
            }
        };
        for f in self.frames.feed(&data) {
            match f.kind {
                TYPE_ACK => self.acks.push_back(f.seq),
                TYPE_COMMAND | TYPE_COMMAND_2 => {
                    let (ack, new) = self.seq.received(&f);
                    // The link may be gone already: a change is notified
                    // right before it ends. What came is still taken.
                    let _ = self.write(ack);
                    if new {
                        if self.inbox.len() == MAX_INBOX {
                            self.inbox.pop_front();
                        }
                        self.inbox.push_back((f.kind, f.payload));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Sends a command and waits for its ACK; the same frame again when
    /// none comes
    fn send(&mut self, kind: u8, payload: &[u8]) -> Result<(), Fail> {
        let bytes = self.seq.command_of(kind, payload);
        for _ in 0..=RESENDS {
            self.write(bytes.clone())?;
            let deadline = Instant::now() + ACK_TIMEOUT;
            loop {
                while let Some(seq) = self.acks.pop_front() {
                    if self.seq.acked(seq) {
                        return Ok(());
                    }
                }
                match self.pump(deadline) {
                    Ok(()) => {}
                    Err(Fail::NoAnswer) => break,
                    Err(e) => return Err(e),
                }
            }
        }
        tracing::info!(target: LOG_TARGET, "Sony LE: no ACK for command {:02X}", payload[0]);
        Err(Fail::NoAnswer)
    }

    /// The first command `answer` of type `kind` and `sub_type` received
    /// within `wait`
    fn wait_for(&mut self, kind: u8, answer: u8, sub_type: u8, wait: Duration) -> Result<Vec<u8>, Fail> {
        let deadline = Instant::now() + wait;
        loop {
            let at = self.inbox.iter().position(|(k, p)| *k == kind && p.starts_with(&[answer, sub_type]));
            if let Some((_, payload)) = at.and_then(|i| self.inbox.remove(i)) {
                return Ok(payload);
            }
            self.pump(deadline)?;
        }
    }

    fn request(&mut self, kind: u8, payload: [u8; 2], answer: u8) -> Result<Vec<u8>, Fail> {
        self.send(kind, &payload)?;
        self.wait_for(kind, answer, payload[1], ANSWER_TIMEOUT)
    }

    /// The mode in force
    fn mode(&mut self) -> Result<LeQuality, Fail> {
        let answer = self.request(TYPE_COMMAND_2, [READ, QUALITY], ANSWER)?;
        mode(&answer).ok_or(Fail::NotThere)
    }

    /// The handshake, the modes offered and the one in force
    fn read(&mut self) -> Result<LeQualityStatus, Fail> {
        self.request(TYPE_COMMAND, sony::PROTOCOL_INFO, sony::PROTOCOL_INFO_ANSWER)?;
        let list = self.request(TYPE_COMMAND_2, sony::FUNCTIONS, sony::FUNCTIONS_ANSWER)?;
        let functions = sony::functions(sony::Generation::V2, &list).unwrap_or_default();
        if !functions.contains(&FN_QUALITY) {
            return Err(Fail::NotThere);
        }
        let modes = offered(&self.request(TYPE_COMMAND_2, [OFFERED, QUALITY], OFFERED_ANSWER)?).unwrap_or_default();
        let mode = self.mode()?;
        // Nothing to choose from
        if modes.len() < 2 {
            return Err(Fail::NotThere);
        }
        Ok(LeQualityStatus { mode, modes })
    }

    /// Asks for `wanted`: the mode in force after it. [`Fail::Gone`]: the
    /// link ended first, as it does for a change; the next read tells.
    fn set(&mut self, wanted: LeQuality) -> Result<LeQuality, Fail> {
        self.send(TYPE_COMMAND_2, &[WRITE, QUALITY, value(wanted)])?;
        match self.wait_for(TYPE_COMMAND_2, NOTIFY, QUALITY, WRITE_WAIT) {
            Ok(p) => match mode(&p) {
                Some(now) => Ok(now),
                None => {
                    tracing::info!(target: LOG_TARGET, "Sony LE: the earbuds did not take the change ({:02X?})", &p[2..]);
                    self.mode()
                }
            },
            Err(Fail::NoAnswer) => self.mode(),
            Err(e) => Err(e),
        }
    }
}

enum Msg {
    /// The stream plays over the links of these devices; true: links set up
    /// anew
    Playing(Vec<LeDeviceId>, bool),
    Set(LeQuality),
}

/// The setting while an LE Audio stream runs. Dropping it ends its thread.
pub struct Session {
    tx: Option<Sender<Msg>>,
    stop: Arc<AtomicBool>,
    /// As last read
    status: Arc<Mutex<Option<LeQualityStatus>>>,
    /// Disconnected once the thread ended
    ended: Receiver<()>,
}

fn lock(status: &Mutex<Option<LeQualityStatus>>) -> MutexGuard<'_, Option<LeQualityStatus>> {
    status.lock().unwrap_or_else(|e| e.into_inner())
}

impl Session {
    /// Starts the thread; it does nothing until [`Earbuds::le_playing`].
    /// What the earbuds tell goes to `report`.
    pub fn start(host: Arc<dyn VendorHost>, report: BudsReport) -> Option<Session> {
        Session::start_after(host, report, SETTLE)
    }

    fn start_after(host: Arc<dyn VendorHost>, report: BudsReport, settle: Duration) -> Option<Session> {
        let (tx, rx) = mpsc::channel();
        let (alive, ended) = mpsc::channel::<()>();
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(None));
        let mut run = Run {
            host,
            report,
            stop: stop.clone(),
            status: status.clone(),
            settle,
            devices: Vec::new(),
            not_there: false,
            due: None,
            tries: 0,
        };
        let spawned = std::thread::Builder::new().name("sony-le".into()).spawn(move || {
            let _alive = alive;
            run.run(&rx);
        });
        match spawned {
            Ok(_) => Some(Session { tx: Some(tx), stop, status, ended }),
            Err(e) => {
                tracing::warn!(target: LOG_TARGET, "Sony LE: no thread ({e})");
                None
            }
        }
    }

    fn tell(&self, msg: Msg) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(msg).is_ok())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.tx = None;
        let _ = self.ended.recv_timeout(STOP_WAIT);
    }
}

impl Earbuds for Session {
    fn set_noise(&self, _: NoiseMode) -> bool {
        false
    }

    fn toggle_noise(&self, _: NoiseMode) -> Option<NoiseMode> {
        None
    }

    fn cycle_noise(&self) -> Option<NoiseMode> {
        None
    }

    fn le_playing(&self, devices: &[LeDeviceId], new_links: bool) {
        self.tell(Msg::Playing(devices.to_vec(), new_links));
    }

    fn set_le_quality(&self, mode: LeQuality) -> bool {
        let offered = lock(&self.status).as_ref().is_some_and(|s| s.modes.contains(&mode));
        offered && self.tell(Msg::Set(mode))
    }
}

/// The session's thread
struct Run {
    host: Arc<dyn VendorHost>,
    report: BudsReport,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Option<LeQualityStatus>>>,
    settle: Duration,
    devices: Vec<LeDeviceId>,
    /// These earbuds do not have the setting: not asked again on their links
    not_there: bool,
    /// When they are read next, and how often that failed
    due: Option<Instant>,
    tries: u32,
}

impl Run {
    fn run(&mut self, rx: &Receiver<Msg>) {
        loop {
            let msg = match self.due {
                Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match rx.recv() {
                    Ok(m) => Some(m),
                    Err(_) => return,
                },
            };
            if self.stop.load(Ordering::Acquire) {
                return;
            }
            match msg {
                Some(Msg::Playing(devices, new_links)) => self.playing(devices, new_links),
                Some(Msg::Set(mode)) => self.set(mode),
                None => self.read(),
            }
        }
    }

    fn playing(&mut self, devices: Vec<LeDeviceId>, new_links: bool) {
        self.devices = devices;
        if new_links {
            self.not_there = false;
            *lock(&self.status) = None;
        }
        // Shown again: the core forgets it while a stream is set up
        self.show();
        let known = self.not_there || lock(&self.status).is_some();
        self.tries = 0;
        self.due = (!known).then(|| Instant::now() + self.settle);
    }

    fn show(&self) {
        let status = lock(&self.status).clone();
        if status.is_some() && !self.stop.load(Ordering::Acquire) {
            (self.report)(Some(BudsStatus { le_quality: status, ..BudsStatus::default() }));
        }
    }

    fn know(&mut self, status: LeQualityStatus) {
        *lock(&self.status) = Some(status);
        self.due = None;
        self.show();
    }

    fn read(&mut self) {
        self.due = None;
        let read = Link::open(&*self.host, &self.devices, &self.stop).and_then(|mut l| l.read());
        match read {
            Ok(status) => {
                tracing::info!(target: LOG_TARGET, "Sony LE: connection quality {:?} of {:?}", status.mode, status.modes);
                self.know(status);
            }
            Err(Fail::NotThere) => {
                tracing::debug!(target: LOG_TARGET, "Sony LE: no connection quality setting");
                self.not_there = true;
            }
            Err(why) => self.again(why),
        }
    }

    /// Reads later, unless that was tried often enough
    fn again(&mut self, why: Fail) {
        self.tries += 1;
        if self.tries < TRIES {
            tracing::debug!(target: LOG_TARGET, "Sony LE: not read ({why:?}), again later");
            self.due = Some(Instant::now() + AGAIN);
        } else {
            tracing::info!(target: LOG_TARGET, "Sony LE: the connection quality was not read ({why:?})");
        }
    }

    fn set(&mut self, wanted: LeQuality) {
        // Asked for before the links went: what is offered is not known now
        let Some(known) = lock(&self.status).clone().filter(|s| s.modes.contains(&wanted)) else { return };
        if known.mode == wanted {
            return;
        }
        let set = Link::open(&*self.host, &self.devices, &self.stop).and_then(|mut l| {
            // The protocol starts anew with each use of the service
            l.read()?;
            l.set(wanted)
        });
        match set {
            Ok(mode) => {
                tracing::info!(target: LOG_TARGET, "Sony LE: connection quality {mode:?} (asked for {wanted:?})");
                self.know(LeQualityStatus { mode, ..known });
            }
            Err(why) => {
                // Gone: mostly the earbuds' restart of the link. What they
                // have now is read, on this link or the next one.
                tracing::info!(target: LOG_TARGET, "Sony LE: connection quality {wanted:?} not confirmed ({why:?})");
                self.show();
                self.tries = 0;
                self.due = Some(Instant::now() + AGAIN);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use link_api::LeGattChar;

    use super::*;
    use crate::fake_host::{FakeHost, LE_DEVICE};

    use LeQuality::{HighReliability, LowLatencyLimitedEq};

    /// The claims are the process's: the tests that use the service take
    /// turns
    static TURN: Mutex<()> = Mutex::new(());

    fn turn() -> MutexGuard<'static, ()> {
        TURN.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn service() -> LeGattService {
        let chr = |value_handle, properties| LeGattChar { value_handle, properties, ..LeGattChar::default() };
        LeGattService {
            uuid16: 0,
            uuid128: SERVICE,
            start_handle: 1,
            end_handle: 9,
            primary: true,
            included_by: 0,
            chars: vec![chr(3, gatt::WRITE_WITHOUT_RESPONSE), chr(6, gatt::NOTIFY)],
        }
    }

    /// What earbuds do with a change
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Change {
        /// Notify it, then end the link
        Taken,
        /// End the link at once
        LinkFirst,
        /// Notify a failure, and keep the mode
        Failed,
    }

    /// Earbuds as the issue's answers show them; `writes` counts the
    /// changes asked for
    fn earbuds(change: Change, functions: &'static [u8], writes: Arc<Mutex<Vec<u8>>>) -> FakeHost {
        let mut frames = Frames::default();
        let mut mode = 0u8;
        let mut seq = 0u8;
        FakeHost::le(vec![service()], move |data| {
            let mut out = Vec::new();
            for f in frames.feed(&data) {
                if f.kind == TYPE_ACK {
                    continue;
                }
                out.push(sony::frame(TYPE_ACK, 1 - f.seq, &[]));
                if f.payload == [0x00, 0x00] {
                    seq = 0;
                }
                let mut end = false;
                let answer = match (f.kind, f.payload.as_slice()) {
                    (TYPE_COMMAND, [0x00, 0x00]) => vec![0x01, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00],
                    (TYPE_COMMAND_2, [0x06, 0x00]) => functions.to_vec(),
                    (TYPE_COMMAND_2, [0x60, 0x02]) => vec![0x61, 0x02, 0x02, 0x00, 0x02],
                    (TYPE_COMMAND_2, [0x66, 0x02]) => vec![0x67, 0x02, mode],
                    (TYPE_COMMAND_2, [0x68, 0x02, m]) => {
                        writes.lock().unwrap().push(*m);
                        if change != Change::Failed {
                            mode = *m;
                            end = true;
                        }
                        if change == Change::LinkFirst {
                            return vec![Vec::new()];
                        }
                        vec![0x69, 0x02, *m, u8::from(change == Change::Failed)]
                    }
                    other => panic!("not a command of the setting: {other:02X?}"),
                };
                // In two notifications: a frame may come in pieces
                let answer = sony::frame(f.kind, seq, &answer);
                seq = 1 - seq;
                let (a, b) = answer.split_at(5);
                out.extend([a.to_vec(), b.to_vec()]);
                if end {
                    out.push(Vec::new());
                }
            }
            out
        })
    }

    /// The function list of the issue's INZONE Buds
    const LISTED: &[u8] = &[0x07, 0x00, 0x03, 0x44, 0x0A, 0x60, 0xFF, 0x62, 0x06];

    struct Bench {
        session: Session,
        shown: Receiver<Option<BudsStatus>>,
        writes: Arc<Mutex<Vec<u8>>>,
    }

    impl Bench {
        fn new(change: Change, functions: &'static [u8]) -> Bench {
            let writes = Arc::new(Mutex::new(Vec::new()));
            let host = Arc::new(earbuds(change, functions, writes.clone()));
            let (tx, shown) = mpsc::channel();
            let report = Box::new(move |s| {
                let _ = tx.send(s);
            });
            let session = Session::start_after(host, report, Duration::ZERO).unwrap();
            Bench { session, shown, writes }
        }

        fn quality(&self) -> Option<LeQualityStatus> {
            self.shown.recv_timeout(Duration::from_secs(5)).ok()?.and_then(|b| b.le_quality)
        }
    }

    fn status(mode: LeQuality) -> Option<LeQualityStatus> {
        Some(LeQualityStatus { mode, modes: vec![HighReliability, LowLatencyLimitedEq] })
    }

    #[test]
    fn read_then_changed() {
        let _turn = turn();
        let b = Bench::new(Change::Taken, LISTED);
        // Nothing offered before it was read
        assert!(!b.session.set_le_quality(LowLatencyLimitedEq));
        b.session.le_playing(&[LeDeviceId(9), LE_DEVICE], true);
        assert_eq!(b.quality(), status(HighReliability));
        assert!(b.writes.lock().unwrap().is_empty());
        // Free for an IPC client between two uses
        assert!(claims::claim(LE_DEVICE, SERVICE).is_some());
        // Not a mode these offer
        assert!(!b.session.set_le_quality(LeQuality::LowLatency));
        assert!(b.session.set_le_quality(LowLatencyLimitedEq));
        assert_eq!(b.quality(), status(LowLatencyLimitedEq));
        assert_eq!(*b.writes.lock().unwrap(), [2]);
        // The stream is back on new links: read again
        b.session.le_playing(&[LE_DEVICE], true);
        assert_eq!(b.quality(), status(LowLatencyLimitedEq));
        // Set up anew on the same links: shown again
        b.session.le_playing(&[LE_DEVICE], false);
        assert_eq!(b.quality(), status(LowLatencyLimitedEq));
    }

    #[test]
    fn a_link_that_ends_before_the_answer_is_read_after_it() {
        let _turn = turn();
        let b = Bench::new(Change::LinkFirst, LISTED);
        b.session.le_playing(&[LE_DEVICE], true);
        assert_eq!(b.quality(), status(HighReliability));
        assert!(b.session.set_le_quality(LowLatencyLimitedEq));
        // Not shown as taken without the earbuds' word
        assert_eq!(b.quality(), status(HighReliability));
        b.session.le_playing(&[LE_DEVICE], true);
        assert_eq!(b.quality(), status(LowLatencyLimitedEq));
        assert_eq!(*b.writes.lock().unwrap(), [2]);
    }

    #[test]
    fn a_change_that_failed_shows_the_mode_kept() {
        let _turn = turn();
        let b = Bench::new(Change::Failed, LISTED);
        b.session.le_playing(&[LE_DEVICE], true);
        assert_eq!(b.quality(), status(HighReliability));
        assert!(b.session.set_le_quality(LowLatencyLimitedEq));
        assert_eq!(b.quality(), status(HighReliability));
    }

    #[test]
    fn earbuds_without_the_setting_are_asked_nothing_more() {
        let _turn = turn();
        // The fake panics on any command after the function list
        let b = Bench::new(Change::Taken, &[0x07, 0x00, 0x02, 0x44, 0x0A, 0x60, 0xFF]);
        b.session.le_playing(&[LE_DEVICE], true);
        assert!(b.shown.recv_timeout(Duration::from_millis(700)).is_err());
        assert!(!b.session.set_le_quality(LowLatencyLimitedEq));
    }

    #[test]
    fn a_service_an_ipc_client_has_open_is_left_alone() {
        let _turn = turn();
        const CLIENT: u32 = 4_000_000;
        assert!(claims::open(CLIENT, LE_DEVICE, SERVICE));
        let writes = Arc::default();
        let host = earbuds(Change::Taken, LISTED, writes);
        let stop = AtomicBool::new(false);
        assert_eq!(Link::open(&host, &[LE_DEVICE], &stop).err(), Some(Fail::Taken));
        claims::close(CLIENT);
        assert!(Link::open(&host, &[LE_DEVICE], &stop).is_ok());
    }

    #[test]
    fn characteristics_by_what_they_allow() {
        let mut s = service();
        assert_eq!(characteristics(&[s.clone()]), Some((3, false, 6)));
        s.chars[0].properties = gatt::WRITE;
        assert_eq!(characteristics(&[s.clone()]), Some((3, true, 6)));
        s.chars.pop();
        assert_eq!(characteristics(&[s.clone()]), None);
        s.uuid128 = [1; 16];
        assert_eq!(characteristics(&[s]), None);
    }

    #[test]
    fn payloads_not_whole_or_not_known() {
        assert_eq!(offered(&[0x61, 0x02, 0x03, 0x00, 0x02]), None);
        assert_eq!(offered(&[0x61, 0x02, 0x03, 0x00, 0x07, 0x01]), Some(vec![HighReliability, LeQuality::LowLatency]));
        assert_eq!(mode(&[0x67, 0x02, 0x05]), None);
        assert_eq!(mode(&[0x67, 0x02]), None);
        assert_eq!(mode(&[0x69, 0x02, 0x02, 0x01]), None);
        assert_eq!(mode(&[0x69, 0x02, 0x02, 0x00]), Some(LowLatencyLimitedEq));
    }
}

#[cfg(test)]
mod fuzz {
    use super::*;
    use crate::fuzz;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(fuzz::config())]

        #[test]
        fn any_answer(p in fuzz::payload(vec![vec![0x61, 2, 3, 0, 1, 2], vec![0x67, 2, 1], vec![0x69, 2, 1, 0]])) {
            if let Some(modes) = offered(&p) {
                prop_assert!(modes.len() <= usize::from(p[2]));
            }
            mode(&p);
        }
    }
}
