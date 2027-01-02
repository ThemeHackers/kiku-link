//! What is known of the links and the stream. The stack's thread writes it
//! (watcher.rs) before the call that caused it returns.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU16};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bt_api::{ConnectFailure, HostEvent, RawSep, RemoteSeps, SetConfiguration};
use bt_stack::{ControllerInfo, RemoteEndpoint, StreamConfig};
use media_queue::LinkStats;
use media_queue::stats::LinkDetails;

use crate::afh::Afh;
use crate::discovery::Scan;
use crate::outputs::Slots;

pub type Addr = [u8; 6];

pub fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A link that is up
pub struct Link {
    pub addr: Addr,
    pub since: Instant,
    /// The device opened it, and nobody has taken it yet
    pub from_device: bool,
    /// The device opened it
    pub by_device: bool,
    /// This side is the central
    pub central: bool,
    pub role_changes: u32,
    pub key_size: Option<u8>,
    /// The stored or a new key encrypted it
    pub encrypted: bool,
    /// The device opened A2DP on it, without a connect of ours under way
    pub a2dp_by_device: bool,
    /// Its A2DP connection is up: the device's audio sinks
    pub endpoints: Option<Vec<RemoteEndpoint>>,
    /// The stream the device set up itself and nobody has replaced
    pub device_stream: Option<StreamConfig>,
    /// Its stream may follow the link's clock
    pub wants_clock: bool,
    /// What else is known of it (details.rs)
    pub details: LinkDetails,
    /// When the failed contacts were last read
    pub contacts_read: Option<Instant>,
}

/// The stream before the connection was lost
#[derive(Clone)]
pub struct LastStream {
    pub addr: Addr,
    pub config: SetConfiguration,
}

#[derive(Default)]
pub struct State {
    pub controller: ControllerInfo,
    /// It lists Read Clock and does not have it
    pub clock_missing: bool,
    pub scan: Scan,
    /// The start is over: an end from now on is a failure of its own
    pub ready: bool,
    /// The stack ended without being asked to
    pub stalled: bool,
    pub links: Vec<Link>,
    /// The device that last opened a link, until asked for
    pub came_up: Option<Addr>,
    /// The device the stream goes to, also after it is gone
    pub target: Option<Addr>,
    /// A connect to it is under way
    pub connecting: bool,
    /// ... to get a lost stream back
    pub reconnecting: bool,
    /// The last connect's encryption collided with the device's own, which
    /// did not come
    pub encryption_collided: bool,
    /// The device did not configure a channel of the last connect
    pub config_stalled: bool,
    /// Its connection ends because this side wants it to
    pub leaving: bool,
    /// Its A2DP connection is up and was asked for
    pub connected: bool,
    pub streaming: bool,
    pub caps: RemoteSeps,
    /// The connection was lost, until asked for
    pub lost: bool,
    /// The HCI reason of the last loss
    pub lost_reason: u8,
    pub last_failure: Option<ConnectFailure>,
    /// The HCI status that failed the last connect's authentication
    pub security: Option<u8>,
    /// The key encrypted the link of the last connect
    pub encrypted: bool,
    /// The stream's link hops over the channels as asked for, since a start
    /// waited for it
    pub afh_in_force: bool,
}

impl State {
    pub fn link(&mut self, addr: Addr) -> Option<&mut Link> {
        self.links.iter_mut().find(|l| l.addr == addr)
    }

    pub fn is_target(&self, addr: Addr) -> bool {
        self.target == Some(addr)
    }

    /// Nothing of the stream is left
    pub fn end_stream(&mut self) {
        self.connected = false;
        self.streaming = false;
    }

    fn details(&self) -> LinkDetails {
        let link = self.links.iter().find(|l| self.is_target(l.addr));
        let mut d = link.map(|l| l.details.clone()).unwrap_or_default();
        d.piconet_clock_unavailable = self.clock_missing || !self.controller.commands.read_clock();
        if let Some(l) = link {
            d.central = Some(l.central);
            d.by_device = Some(l.by_device);
            d.role_changes = l.role_changes;
            d.encryption_key_size = l.key_size;
        }
        d
    }
}

pub struct Shared {
    state: Mutex<State>,
    events: Mutex<Sender<HostEvent>>,
    pub stats: Arc<LinkStats>,
    /// The scan went on (discovery.rs), or AFH came on (stream.rs)
    pub changed: Condvar,
    /// Upper limit of the media payload, for the streams set up next
    pub payload_limit: AtomicU16,
    /// The headphones' volume: unknown (-1) without AVRCP
    pub volume: Arc<AtomicI32>,
    /// Buttons become media keys
    pub media_keys: Arc<AtomicBool>,
    /// More headphones
    pub outputs: Slots,
    /// This PC as a speaker
    pub sink: crate::sink::Tool,
    /// The channels left to Wi-Fi
    pub afh: Afh,
}

impl Shared {
    pub fn new(events: Sender<HostEvent>, stats: Arc<LinkStats>) -> Shared {
        Shared {
            state: Mutex::default(),
            events: Mutex::new(events),
            stats,
            changed: Condvar::new(),
            payload_limit: AtomicU16::new(0),
            volume: Arc::new(AtomicI32::new(-1)),
            media_keys: Arc::new(AtomicBool::new(true)),
            outputs: Slots::default(),
            sink: crate::sink::Tool::default(),
            afh: Afh::default(),
        }
    }

    pub fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut lock(&self.state))
    }

    /// Waits until `f` gives a result, or for `time` at most
    pub fn wait_for<R>(&self, time: Duration, mut f: impl FnMut(&mut State) -> Option<R>) -> Option<R> {
        let until = Instant::now() + time;
        let mut state = lock(&self.state);
        loop {
            if let Some(r) = f(&mut state) {
                return Some(r);
            }
            let left = until.checked_duration_since(Instant::now())?;
            state = self.changed.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    pub fn send(&self, event: HostEvent) {
        let _ = lock(&self.events).send(event);
    }

    /// Shows the stream's link in the statistics
    pub fn publish_link(&self) {
        let details = self.update(|s| s.details());
        self.stats.set_link(details);
    }
}

/// The endpoints the way bt-api lists them: those in use are only counted
pub fn remote_seps(endpoints: &[RemoteEndpoint]) -> RemoteSeps {
    let count = |n: usize| u8::try_from(n).unwrap_or(u8::MAX);
    RemoteSeps {
        seps: endpoints
            .iter()
            .filter(|e| !e.in_use)
            .map(|e| RawSep { seid: e.seid, codec_type: e.codec_type, info: e.info.clone() })
            .collect(),
        audio_sinks: count(endpoints.len()),
        audio_sinks_in_use: count(endpoints.iter().filter(|e| e.in_use).count()),
    }
}
