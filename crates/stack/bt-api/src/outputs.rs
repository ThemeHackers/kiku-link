//! More headphones beside the stream's (developer mode): the role
//! [`Outputs`], one's connection and what the caller streams with.

use std::sync::Arc;

use media_queue::MediaSink;
use media_queue::stats::LinkStats;

use crate::a2dp::{ConfigureError, ConnectFailure, RemoteSeps, SetConfiguration};

/// Further headphones beside the stream's at most
pub const MAX_OUTPUTS: usize = 3;

/// A further headphone's connection now
#[derive(Debug, Clone, Default)]
pub struct OutputLink {
    /// The slot is in use (connecting or connected)
    pub used: bool,
    /// The capability discovery ended: Ok, or why the connection failed
    pub connect_done: Option<Result<(), ConnectFailure>>,
    pub caps: RemoteSeps,
    /// SET_CONFIGURATION answered: the stream is open, or refused
    pub stream_done: Option<bool>,
    /// START answered
    pub start_done: Option<bool>,
    /// Media payload size of the open stream
    pub mtu: u16,
    pub connected: bool,
    pub streaming: bool,
    /// The connection closed after it was up (released, or the link lost)
    pub closed: bool,
    /// Its AVRCP is up (control asked for)
    pub avrcp: bool,
    /// Its absolute volume (0..127) as set or reported; None: unknown
    pub volume: Option<u8>,
}

/// A further headphone the core streams to: its slot and its end of the
/// media queue
pub struct OutputStream {
    pub slot: usize,
    pub caps: RemoteSeps,
    pub media: MediaSink,
    pub stats: Arc<LinkStats>,
}

/// More headphones (developer mode): further A2DP connections beside the
/// stream's ([`crate::A2dpSource`]), each with a slot (at most
/// [`MAX_OUTPUTS`]), its own media queue and statistics.
pub trait Outputs: Send + Sync {
    /// Connects a further headphone beside the stream: its A2DP connection
    /// and capability discovery. The first free slot; its queue and
    /// statistics are new. `control`: its AVRCP is kept for its volume and
    /// buttons (a TWS pair's second).
    fn output_connect(&self, addr: [u8; 6], control: bool) -> Result<OutputStream, ConnectFailure>;

    /// SET_CONFIGURATION of the slot's stream; the media payload size
    fn output_configure(&self, slot: usize, config: &SetConfiguration) -> Result<u16, ConfigureError>;

    /// AVDTP Start of the slot's stream; waits for the answer
    fn output_start(&self, slot: usize) -> bool;

    /// Sets the slot's absolute volume (0..127) over its AVRCP (control
    /// asked for); a newer value replaces one not sent yet
    fn output_set_volume(&self, slot: usize, volume: u8);

    /// The slot's connection now
    fn output_link(&self, slot: usize) -> OutputLink;

    /// Closes the slot's connection and link; waits a moment for it
    fn output_close(&self, slot: usize);
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// A host with no stack behind it: every headphone connects
    #[derive(Default)]
    struct Fake(Mutex<[OutputLink; MAX_OUTPUTS]>);

    impl Outputs for Fake {
        fn output_connect(&self, _: [u8; 6], control: bool) -> Result<OutputStream, ConnectFailure> {
            let mut slots = self.0.lock().unwrap();
            let slot = slots.iter().position(|s| !s.used).ok_or(ConnectFailure::Other)?;
            slots[slot] = OutputLink { used: true, connected: true, avrcp: control, ..Default::default() };
            let stats = Arc::new(LinkStats::default());
            let (media, _, _) = media_queue::media::queue(stats.clone(), Arc::new(|| {}));
            Ok(OutputStream { slot, caps: RemoteSeps::default(), media, stats })
        }

        fn output_configure(&self, slot: usize, _: &SetConfiguration) -> Result<u16, ConfigureError> {
            if self.output_link(slot).connected { Ok(660) } else { Err(ConfigureError::NotConnected) }
        }

        fn output_start(&self, slot: usize) -> bool {
            self.0.lock().unwrap()[slot].streaming = true;
            true
        }

        fn output_set_volume(&self, slot: usize, volume: u8) {
            let link = &mut self.0.lock().unwrap()[slot];
            link.volume = link.avrcp.then_some(volume);
        }

        fn output_link(&self, slot: usize) -> OutputLink {
            self.0.lock().unwrap()[slot].clone()
        }

        fn output_close(&self, slot: usize) {
            self.0.lock().unwrap()[slot] = OutputLink::default();
        }
    }

    #[test]
    fn more_headphones_play_over_a_host_without_a_stack() {
        let host: &dyn Outputs = &Fake::default();
        let sbc = SetConfiguration { tag: 0, label: "SBC", remote_seid: 1, codec_type: 0, info: Vec::new() };
        assert_eq!(host.output_configure(0, &sbc), Err(ConfigureError::NotConnected));
        for slot in 0..MAX_OUTPUTS {
            assert_eq!(host.output_connect([1; 6], slot == 0).map(|o| o.slot).ok(), Some(slot));
        }
        assert_eq!(host.output_connect([2; 6], false).err(), Some(ConnectFailure::Other));
        assert_eq!(host.output_configure(0, &sbc), Ok(660));
        assert!(host.output_start(0));
        host.output_set_volume(0, 40);
        host.output_set_volume(1, 40);
        assert_eq!((host.output_link(0).volume, host.output_link(1).volume), (Some(40), None));
        host.output_close(1);
        assert_eq!(host.output_connect([2; 6], false).map(|o| o.slot).ok(), Some(1));
    }
}
