//! RFCOMM client channels to a device the stack has a link with: a
//! vendor's control channel (battery, noise control, EQ). Data a channel
//! receives goes to its [`RfcommSink`] on the stack's thread; data to send
//! is queued per channel.

use std::sync::mpsc;
use std::time::Duration;

/// Bytes a channel queues for sending before a send is refused; also the
/// largest single send
pub const MAX_SEND_BYTES: usize = 64 * 1024;
/// An open is answered within this time from its request, also while it
/// waits behind other opens
pub const OPEN_DEADLINE: Duration = Duration::from_secs(20);

/// An open channel: its id (unique in this process, also across restarts
/// of the stack) and the largest frame it sends and receives
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RfcommOpened {
    pub id: u32,
    pub mtu: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RfcommError {
    /// The stack has no A2DP connection to the device (or is not running)
    NotConnected,
    /// The device's SDP lists no RFCOMM channel for the UUID
    ServiceNotFound,
    /// The stack or the device refused
    Refused(Refusal),
    /// No open channel with this id (closed, or the stack restarted)
    NoChannel,
    /// Too many channels, the channel's send queue is full, or an open
    /// waited behind others until its deadline
    Busy,
    /// No answer in time: an open ran out of time (its channel is closed if
    /// it opens later); a send or close may still be taken
    NoAnswer,
}

/// Why an open was refused
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    pub why: RefusalReason,
    /// The stack's own status, for the log and for error texts only: what
    /// it means depends on the stack
    pub status: u8,
}

impl std::fmt::Debug for Refusal {
    /// The status alone: the log shows `Refused(13)`
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.status)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalReason {
    /// A channel of ours to the service exists already (another client's)
    AlreadyOpen,
    /// The device declined the channel: a service that takes one client
    /// has another
    Declined,
    /// Anything else (an SDP query that failed, a link that could not carry
    /// RFCOMM): it says nothing about the service
    Other,
}

/// Why a channel closed (not for a close of its own client)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RfcommCloseReason {
    /// The device closed it, or the link to the device went down
    Remote,
    /// The A2DP connection to the device ended (the stream was stopped),
    /// together with the link
    Disconnected,
    /// The Bluetooth stack stopped (restart, adapter removed, core exit)
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RfcommEvent {
    Data(Vec<u8>),
    /// The last event of the channel
    Closed(RfcommCloseReason),
}

/// Receives a channel's events with its id, on the stack's thread: it must
/// not block. The first may come before [`crate::Rfcomm::rfcomm_open`]
/// has returned. False after a [`RfcommEvent::Data`]: close the channel
/// (no event follows).
pub type RfcommSink = Box<dyn FnMut(u32, RfcommEvent) -> bool + Send>;

/// The outcome of [`crate::Rfcomm::rfcomm_send`] / `rfcomm_close`, which
/// return before the stack's thread has taken them
pub struct RfcommReply {
    rx: mpsc::Receiver<Result<(), RfcommError>>,
    timeout: Duration,
}

impl RfcommReply {
    /// The stack answers on `rx`; [`RfcommReply::wait`] waits `timeout`
    /// for it
    pub fn new(rx: mpsc::Receiver<Result<(), RfcommError>>, timeout: Duration) -> RfcommReply {
        RfcommReply { rx, timeout }
    }

    pub fn wait(self) -> Result<(), RfcommError> {
        match self.rx.recv_timeout(self.timeout) {
            Ok(r) => r,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(RfcommError::NoAnswer),
            // The stack stopped: its channels are gone
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(RfcommError::NoChannel),
        }
    }
}

/// "0000xxxx-0000-1000-8000-00805F9B34FB"
pub fn uuid_str(u: &[u8; 16]) -> String {
    let h: String = u.iter().map(|b| format!("{b:02X}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// Parses a service UUID: 128-bit ("00001101-0000-1000-8000-00805F9B34FB",
/// with or without dashes or braces), or 16 / 32-bit ("1101", "0x1101") on
/// the Bluetooth base UUID. Big endian, as printed.
pub fn parse_uuid(s: &str) -> Option<[u8; 16]> {
    let s = s.trim().trim_start_matches('{').trim_end_matches('}');
    let hex: String = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s).replace('-', "");
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut u = [0u8; 16];
    match hex.len() {
        4 | 8 => {
            u = [0, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0x80, 0x5F, 0x9B, 0x34, 0xFB];
            let short = u32::from_str_radix(&hex, 16).ok()?;
            u[..4].copy_from_slice(&short.to_be_bytes());
        }
        32 => {
            for (i, b) in u.iter_mut().enumerate() {
                *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
            }
        }
        _ => return None,
    }
    Some(u)
}

/// Headset (0x1108), Headset AG (0x1112), Hands-Free (0x111E) and
/// Hands-Free AG (0x111F): the services of BlueCaster's own headset
/// microphone link
const VOICE_SERVICES: [u16; 4] = [0x1108, 0x1112, 0x111E, 0x111F];

/// The UUID is one of the headset / hands-free services on the Bluetooth
/// base UUID, which BlueCaster's headset microphone uses itself
pub fn is_voice_service(uuid: &[u8; 16]) -> bool {
    const BASE_TAIL: [u8; 12] = [0, 0, 0x10, 0, 0x80, 0, 0, 0x80, 0x5F, 0x9B, 0x34, 0xFB];
    uuid[..2] == [0, 0] && uuid[4..] == BASE_TAIL && VOICE_SERVICES.contains(&u16::from_be_bytes([uuid[2], uuid[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_shows_its_status_alone() {
        let e = RfcommError::Refused(Refusal { why: RefusalReason::Declined, status: 13 });
        assert_eq!(format!("{e:?}"), "Refused(13)");
    }

    #[test]
    fn voice_services() {
        let voice = |s: &str| is_voice_service(&parse_uuid(s).unwrap());
        for s in ["1108", "1112", "111E", "111f", "0x111E", "0000111F"] {
            assert!(voice(s), "{s}");
        }
        assert!(voice("0000111e-0000-1000-8000-00805f9b34fb"));
        assert!(voice("{00001108-0000-1000-8000-00805F9B34FB}"));
        assert!(voice("0000111200001000800000805F9B34FB"));
        // Other services, and the same short value on another base
        for s in [
            "1101",
            "110B",
            "111D",
            "1120",
            "0001111E",
            "0000111E-0000-1000-8000-00805F9B34FC",
            "0000111E-d102-11e1-9b23-00025b00a5a5",
            "0000079a-d102-11e1-9b23-00025b00a5a5",
        ] {
            assert!(!voice(s), "{s}");
        }
    }

    #[test]
    fn uuids() {
        let spp = [0, 0, 0x11, 0x01, 0, 0, 0x10, 0, 0x80, 0, 0, 0x80, 0x5F, 0x9B, 0x34, 0xFB];
        assert_eq!(parse_uuid("1101"), Some(spp));
        assert_eq!(parse_uuid("0x1101"), Some(spp));
        assert_eq!(parse_uuid("00001101"), Some(spp));
        assert_eq!(parse_uuid("00001101-0000-1000-8000-00805f9b34fb"), Some(spp));
        assert_eq!(parse_uuid("{00001101-0000-1000-8000-00805F9B34FB}"), Some(spp));
        assert_eq!(parse_uuid("000011010000100080000080 5F9B34FB"), None);
        assert_eq!(parse_uuid("110"), None);
        assert_eq!(parse_uuid("g101"), None);
        assert_eq!(uuid_str(&spp), "00001101-0000-1000-8000-00805F9B34FB");
        let vendor = parse_uuid("0000079a-d102-11e1-9b23-00025b00a5a5").unwrap();
        assert_eq!(uuid_str(&vendor), "0000079A-D102-11E1-9B23-00025B00A5A5");
    }
}
