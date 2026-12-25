//! The A2DP sink tool (developer mode): the role [`SinkTool`], what it is
//! given, and the state of its source. The packets come as they arrived and
//! the configuration as its codec information: nothing of a codec belongs
//! here.

use std::sync::atomic::AtomicU64;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use media_queue::stats::RemoteFeatures;

/// What the tool is given when it turns it on
pub struct SinkSetup {
    /// Where the media packets go (never waited on: a full queue drops)
    pub media: SyncSender<SinkPacket>,
    /// How long other devices can find the PC
    pub visible: Duration,
    /// The endpoints offered to a source, by their tags
    /// ([`crate::EndpointDef::tag`]); the others are not offered
    pub listed: Vec<u16>,
}

/// A media packet as the source sent it
#[derive(Debug)]
pub struct SinkPacket {
    /// The configuration it belongs to ([`SinkState::generation`])
    pub generation: u32,
    pub data: Vec<u8>,
}

/// The configuration a source set on one of the sink's endpoints
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkConfig {
    /// The endpoint configured ([`crate::EndpointDef::tag`])
    pub tag: u16,
    /// The codec information the source set (vendor codecs: vendor and
    /// codec ID first)
    pub info: Vec<u8>,
}

/// Radio readings of the source's link (its ACL link to this adapter),
/// read while a source is connected
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SinkRadio {
    /// BR/EDR RSSI: relative to the golden receive range, not dBm
    pub rssi: Option<i8>,
    /// Channels the link hops over (Read AFH Channel Map), and which: bit n
    /// = channel n (all set while AFH is off)
    pub afh_in_use: Option<u32>,
    pub afh_map: Option<[u8; 10]>,
    /// The source's LMP features (page 0): the packet types it can send
    pub features: Option<RemoteFeatures>,
}

/// The tool as the code above reads it
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SinkState {
    pub on: bool,
    /// Other devices can find the PC now
    pub visible: bool,
    /// The device whose AVDTP connection is open (never logged)
    pub remote: Option<[u8; 6]>,
    pub config: Option<SinkConfig>,
    /// The source started the stream (and did not suspend it)
    pub streaming: bool,
    /// The source's absolute volume (0..127), once it set one
    pub volume: Option<u8>,
    /// Counts configurations: packets of an older one are stale
    pub generation: u32,
    /// The source's link
    pub radio: SinkRadio,
}

/// What the stack's thread and the code above share
#[derive(Debug, Default)]
pub struct SinkShared {
    state: Mutex<SinkState>,
    /// Media packets received, and those the caller's queue had no room for
    pub packets: AtomicU64,
    pub dropped: AtomicU64,
    /// The bytes of the media packets received (L2CAP payload: RTP and
    /// media headers included)
    pub bytes: AtomicU64,
}

impl SinkShared {
    pub fn state(&self) -> SinkState {
        self.lock().clone()
    }

    /// The state as another process's stack reported it (the tool on an
    /// adapter of its own)
    pub fn set(&self, state: SinkState) {
        *self.lock() = state;
    }

    /// Changes the state (the stack's side); it stays locked while `f`
    /// runs
    pub fn update<R>(&self, f: impl FnOnce(&mut SinkState) -> R) -> R {
        f(&mut self.lock())
    }

    fn lock(&self) -> MutexGuard<'_, SinkState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The A2DP sink tool (developer mode): the PC as a Bluetooth speaker for a
/// phone or another PC, beside a stream to headphones.
pub trait SinkTool: Send + Sync {
    /// Turns the tool on: other devices can find the PC for
    /// `setup.visible`, connect and stream to it; the media packets go to
    /// `setup.media`. The source's state lives in the returned
    /// [`SinkShared`]. None when the stack did not answer.
    fn sink_enable(&self, setup: SinkSetup) -> Option<Arc<SinkShared>>;

    /// Turns the A2DP sink tool off: a source's connection closes, the
    /// stack offers what it did before
    fn sink_disable(&self);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host with no stack behind it: a source that streams one packet as
    /// soon as the tool is on
    #[derive(Default)]
    struct Fake(Mutex<Option<Arc<SinkShared>>>);

    impl SinkTool for Fake {
        fn sink_enable(&self, setup: SinkSetup) -> Option<Arc<SinkShared>> {
            let shared = Arc::new(SinkShared::default());
            shared.update(|s| {
                s.on = true;
                s.generation += 1;
                s.config = Some(SinkConfig { tag: setup.listed[0], info: vec![0x21, 0x15, 2, 53] });
                s.streaming = true;
            });
            setup.media.try_send(SinkPacket { generation: 1, data: vec![0x80, 0x60] }).ok()?;
            *self.0.lock().unwrap() = Some(shared.clone());
            Some(shared)
        }

        fn sink_disable(&self) {
            if let Some(shared) = self.0.lock().unwrap().take() {
                shared.set(SinkState::default());
            }
        }
    }

    #[test]
    fn the_tool_receives_from_a_host_without_a_stack() {
        let host: &dyn SinkTool = &Fake::default();
        let (media, packets) = std::sync::mpsc::sync_channel(1);
        let shared = host.sink_enable(SinkSetup { media, visible: Duration::ZERO, listed: vec![5] }).unwrap();
        let state = shared.state();
        assert!(state.on && state.streaming);
        assert_eq!(state.config.map(|c| c.tag), Some(5));
        let packet = packets.recv().unwrap();
        assert_eq!((packet.generation, packet.data), (state.generation, vec![0x80, 0x60]));
        host.sink_disable();
        assert_eq!(shared.state(), SinkState::default());
    }
}
