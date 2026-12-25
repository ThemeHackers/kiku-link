//! How a codec's encoder output goes into A2DP media packets: the
//! [`PacketRules`] each codec family implements next to its encoder, which
//! the packetizer follows without knowing the codec.
//!
//! The rules object is made once per stream ([`crate::Encoder::packet_rules`]).
//! The packetizer reads [`PacketRules::layout`] and
//! [`PacketRules::max_payload`] when it starts and calls
//! [`PacketRules::finish_packet`] once per packet.

/// The facts of a codec's packets that hold for the whole stream
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacketLayout {
    /// The packets go out behind BTstack's RTP header
    pub rtp: bool,
    /// Bytes of media payload header in front of the codec data
    pub header_len: usize,
    /// Each encoder output is a packet of its own, never merged with the
    /// next
    pub one_output_per_packet: bool,
    /// Most codec frames one packet holds (`u32::MAX`: no limit)
    pub max_frames: u32,
    /// The packets may be held back until full instead of sent at each
    /// encode round's end (`Packetizer::set_fill`)
    pub may_fill: bool,
    /// A packet goes out only when full: a round's end does not send one
    /// that has room left
    pub whole_packets: bool,
    /// Adaptive bit rate steps once per packet sent, with the queue depth
    /// seen before the round, instead of every 100 ms
    pub abr_per_packet: bool,
}

/// What limits a packet besides the codec, for
/// [`PacketRules::max_payload`]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PayloadLimits {
    /// The stream's media payload size (RTP header excluded)
    pub mtu: u16,
    pub sample_rate: u32,
    /// Bytes of the RTP header that BTstack puts in front
    pub rtp_header: usize,
    /// Largest media packet the send queue takes
    pub max_packet: usize,
}

/// Per-stream state of a codec's packets (a sequence number, a packet
/// count), carried from one packetizer to the next on the same stream.
/// Only the rules that wrote it read it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PacketState(u32);

impl PacketState {
    pub const fn new(value: u32) -> PacketState {
        PacketState(value)
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

/// A codec's packet rules. Made once per stream; used on the encode thread
/// only, where [`PacketRules::finish_packet`] must not allocate.
pub trait PacketRules: Send {
    /// The facts that hold for the whole stream
    fn layout(&self) -> PacketLayout;

    /// Codec bytes that fit one packet, media payload header excluded
    fn max_payload(&self, limits: PayloadLimits) -> usize;

    /// A packet of `frames` codec frames is complete: writes its media
    /// payload header into `header` ([`PacketLayout::header_len`] bytes)
    /// and returns its RTP timestamp, `timestamp` being its first frame's
    fn finish_packet(&mut self, header: &mut [u8], frames: u32, timestamp: u32) -> u32;

    /// The state the next packetizer of the stream goes on from
    fn state(&self) -> PacketState {
        PacketState::default()
    }

    /// Goes on from `state` ([`PacketState::default`]: the stream starts
    /// over)
    fn set_state(&mut self, _state: PacketState) {}
}
