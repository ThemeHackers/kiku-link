//! LE Audio unicast sink tool (developer mode): the role [`LeSinkTool`],
//! what the stack reports to the decoder and the state it keeps. Nothing of
//! LC3 belongs here: the SDUs travel as they arrived.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};

pub use le_audio::sink_server::{LeSinkConfig, LeSinkStream};

/// What the tool is given when it turns it on
pub struct LeSinkSetup {
    /// Where the stack's events go (never waited on: a full queue drops)
    pub media: SyncSender<LeSinkEvent>,
}

/// What the stack sends to the decoder
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeSinkEvent {
    /// The ASEs are configured: a new decoder (stream index = ASE id - 1)
    Config { generation: u32, config: LeSinkConfig },
    /// One ISO SDU of a stream
    Sdu { stream: u8, sequence: u16, status: u8, data: Vec<u8> },
    /// The stream ended (ASEs released, link lost or the tool turned off)
    Stopped,
}

/// The tool as the code above reads it
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeSinkState {
    pub on: bool,
    /// Other devices can find the PC now
    pub visible: bool,
    /// A source is connected
    pub connected: bool,
    /// The device connected to the sink (never logged)
    pub remote: Option<[u8; 6]>,
    /// At least one ASE is Streaming
    pub streaming: bool,
    pub config: Option<LeSinkConfig>,
    /// Counts configurations: SDUs of an older one are stale
    pub generation: u32,
}

/// What the stack's thread and the code above share
#[derive(Debug, Default)]
pub struct LeSinkShared {
    state: Mutex<LeSinkState>,
    /// ISO SDUs received, and those the caller's queue had no room for
    pub packets: AtomicU64,
    pub dropped: AtomicU64,
    /// Bytes of the SDUs received
    pub bytes: AtomicU64,
}

impl LeSinkShared {
    pub fn state(&self) -> LeSinkState {
        self.lock().clone()
    }

    pub fn update<R>(&self, f: impl FnOnce(&mut LeSinkState) -> R) -> R {
        f(&mut self.lock())
    }

    fn lock(&self) -> MutexGuard<'_, LeSinkState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// What a stack tells the decoder and the code above while the tool is on.
/// Nothing here waits.
#[derive(Debug)]
pub struct LeSinkFeed {
    media: SyncSender<LeSinkEvent>,
    shared: Arc<LeSinkShared>,
}

impl LeSinkFeed {
    /// The tool is on
    pub fn new(setup: LeSinkSetup) -> LeSinkFeed {
        let shared = Arc::<LeSinkShared>::default();
        shared.update(|s| (s.on, s.visible) = (true, true));
        LeSinkFeed { media: setup.media, shared }
    }

    pub fn shared(&self) -> Arc<LeSinkShared> {
        self.shared.clone()
    }

    fn send(&self, event: LeSinkEvent) {
        if let Err(TrySendError::Full(_)) = self.media.try_send(event) {
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn visible(&self, visible: bool) {
        self.shared.update(|s| s.visible = visible);
    }

    pub fn connected(&self, remote: [u8; 6]) {
        self.shared.update(|s| (s.connected, s.remote, s.streaming) = (true, Some(remote), false));
    }

    /// The source's pairing told its identity
    pub fn identified(&self, remote: [u8; 6]) {
        self.shared.update(|s| s.remote = Some(remote));
    }

    pub fn disconnected(&self) {
        self.shared.update(|s| (s.connected, s.remote, s.streaming) = (false, None, false));
    }

    pub fn configured(&self, generation: u32, config: LeSinkConfig) {
        self.send(LeSinkEvent::Config { generation, config: config.clone() });
        // Counters are per configuration: the decoder starts fresh too
        for counter in [&self.shared.packets, &self.shared.bytes, &self.shared.dropped] {
            counter.store(0, Ordering::Relaxed);
        }
        self.shared.update(|s| (s.config, s.generation, s.streaming) = (Some(config), generation, false));
    }

    pub fn streaming(&self, streaming: bool) {
        self.shared.update(|s| s.streaming = streaming);
    }

    pub fn sdu(&self, stream: u8, sequence: u16, status: u8, data: Vec<u8>) {
        self.shared.packets.fetch_add(1, Ordering::Relaxed);
        self.shared.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
        self.send(LeSinkEvent::Sdu { stream, sequence, status, data });
    }

    /// The stream ended, the tool stays on
    pub fn stopped(&self) {
        self.shared.update(|s| s.config = None);
        self.send(LeSinkEvent::Stopped);
    }

    /// The tool is off
    pub fn end(self) {
        self.shared.update(|s| (s.on, s.visible, s.connected, s.streaming) = (false, false, false, false));
        let _ = self.media.try_send(LeSinkEvent::Stopped);
    }
}

/// The LE Audio unicast sink tool (developer mode): the PC as a Bluetooth LE
/// Audio speaker for a phone or another LE Audio source.
pub trait LeSinkTool: Send + Sync {
    /// Turns the tool on: other devices can find the PC while it is on,
    /// connect and stream to it; the SDUs go to `setup.media`. The source's
    /// state lives in the returned [`LeSinkShared`]. None when the stack did
    /// not answer or its LE core does not run.
    fn le_sink_enable(&self, setup: LeSinkSetup) -> Option<Arc<LeSinkShared>>;

    /// Turns the tool off: the source's link closes, advertising stops.
    fn le_sink_disable(&self);
}
