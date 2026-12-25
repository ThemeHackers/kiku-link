//! PC audio link: PCM from one PC to another over UDP on the local network,
//! between PCs paired once, every packet authenticated and encrypted.
//!
//! - Discovery ([`discover`], [`probe`], [`find`]): a sending PC finds the
//!   receiving PCs on its networks; a [`Receiver`] answers.
//! - Pairing: the receiving PC opens pairing ([`Receiver::open_pairing`])
//!   and shows a 6-digit code, the sending PC types it ([`pair`]). Both
//!   keep a [`Pairing`]: the other's install id, name and a long-term key.
//!   Storing it is the caller's job; this crate only takes and returns it.
//! - Sending: a sending PC captures what it plays ([`Sender`], fed by its
//!   [`CaptureSink`]; more than two channels are mixed down to stereo) and
//!   sends s16 stereo in 5 ms packets to the PC with the headphones
//!   ([`Receiver`]), which hands each sender's audio to a [`PeerHandler`]
//!   and answers with a loss report once a second.
//! - Microphone: the receiving PC sends its headset microphone ([`MicFeed`])
//!   back to the sending PCs that ask for it, which get it through a
//!   [`MicHandler`].
//!
//! The datagrams, the key schedule and what each check defends against are
//! in [`wire`]. Nothing here knows the rest of the app.
//!
//! Tests keep the link on this PC ([`set_loopback_only`], or
//! [`LOOPBACK_VAR`] for a whole process): every socket then binds a loopback
//! address, and discovery asks 127.0.0.1 and ::1 instead of the networks.
//! Windows Firewall asks for administrator rights when a new program listens
//! on a network address, as each new test build would.

#![forbid(unsafe_code)]

mod convert;
mod crypto;
mod discovery;
mod mic;
mod pairing;
mod receive;
mod send;
pub mod wire;

pub use crypto::nonce;
pub use discovery::{DISCOVER_TIMEOUT, Found, discover, find, probe};
pub use mic::{MicFeed, MicHandler};
pub use pairing::{PairError, pair};
pub use receive::{
    DEFAULT_PORT, MAX_PEERS, PairingClosed, PairingCode, PairingEvent, PeerHandler, PeerInfo, Receiver, ReceiverConfig,
    ReceiverStats,
};
pub use send::{CaptureSink, Sender, SenderConfig, SenderStats};

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use zeroize::Zeroize;

/// Set (to anything but "" or "0") for a process whose link stays on this
/// PC, as [`set_loopback_only`] does: the emulator's cores
pub const LOOPBACK_VAR: &str = "BLUECASTER_PC_LINK_LOOPBACK";

static LOOPBACK_SET: AtomicBool = AtomicBool::new(false);

/// Keeps this process's link on this PC from now on (tests); there is no
/// way back
pub fn set_loopback_only() {
    LOOPBACK_SET.store(true, Ordering::Relaxed);
}

/// The link stays on this PC: [`set_loopback_only`] was called or
/// [`LOOPBACK_VAR`] is set
pub fn loopback_only() -> bool {
    static FROM_ENV: OnceLock<bool> = OnceLock::new();
    LOOPBACK_SET.load(Ordering::Relaxed)
        || *FROM_ENV.get_or_init(|| std::env::var(LOOPBACK_VAR).is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// The address a socket of the given family binds: any, or loopback only
pub(crate) fn local_ip(v6: bool) -> IpAddr {
    match (v6, loopback_only()) {
        (false, false) => Ipv4Addr::UNSPECIFIED.into(),
        (false, true) => Ipv4Addr::LOCALHOST.into(),
        (true, false) => Ipv6Addr::UNSPECIFIED.into(),
        (true, true) => Ipv6Addr::LOCALHOST.into(),
    }
}

/// The next datagram of a socket with a read timeout. Every timed receive of
/// the link goes through here.
///
/// On Windows a `recv_from` that times out may take a datagram with it: one
/// that arrives after the time is up, but before the waiting thread runs
/// again, is taken off the socket and still reported as a timeout. A busy PC
/// loses datagrams that way, most of all with a short timeout. A peek takes
/// nothing off the socket, so the wait is a peek and the receive after it
/// finds the datagram there.
pub(crate) fn recv_timed(socket: &UdpSocket, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
    if cfg!(windows)
        && let Err(e) = socket.peek_from(buf)
        && matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
    {
        return Err(e);
    }
    // Any other error of the peek is the receive's to report
    socket.recv_from(buf)
}

/// An install id: 16 random bytes, made once per installation and kept
pub type PeerId = [u8; wire::ID_LEN];

/// How long pairing stays open on the receiving PC
pub const PAIRING_OPEN_FOR: std::time::Duration = std::time::Duration::from_secs(120);
/// Wrong codes before the receiving PC closes pairing (a new code is needed)
pub const MAX_PAIR_FAILURES: u32 = 3;

/// This installation, as the other PCs see it
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub id: PeerId,
    /// The computer name; cut to 64 bytes on a character boundary
    pub name: String,
}

/// Another PC this one is paired with: what both sides keep after pairing.
/// The key is zeroized when dropped and never shown by `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct Pairing {
    /// Its install id
    pub peer_id: PeerId,
    /// Its name at pairing time
    pub name: String,
    /// The long-term key both PCs share
    pub key: [u8; wire::KEY_LEN],
}

impl Drop for Pairing {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl std::fmt::Debug for Pairing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pairing").field("peer_id", &id_to_hex(&self.peer_id)).field("key", &"<hidden>").finish()
    }
}

/// A new random install id
pub fn new_install_id() -> PeerId {
    let mut id = [0u8; wire::ID_LEN];
    crypto::random(&mut id);
    id
}

/// An install id as 32 lowercase hex digits (settings, IPC)
pub fn id_to_hex(id: &PeerId) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(2 * id.len());
    for b in id {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// An install id from 32 hex digits (either case); None for anything else
pub fn id_from_hex(text: &str) -> Option<PeerId> {
    let text = text.trim().as_bytes();
    if text.len() != 2 * wire::ID_LEN {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut id = [0u8; wire::ID_LEN];
    for (out, pair) in id.iter_mut().zip(text.as_chunks::<2>().0) {
        *out = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_go_to_hex_and_back() {
        let id: PeerId = std::array::from_fn(|i| (i * 17) as u8);
        let hex = id_to_hex(&id);
        assert_eq!(hex, "00112233445566778899aabbccddeeff");
        assert_eq!(id_from_hex(&hex), Some(id));
        assert_eq!(id_from_hex(&hex.to_uppercase()), Some(id));
        assert_eq!(id_from_hex(&hex[1..]), None);
        assert_eq!(id_from_hex(&format!("{}g", &hex[1..])), None);
        assert_ne!(new_install_id(), new_install_id());
    }

    #[test]
    fn the_key_is_not_in_debug() {
        let p = Pairing { peer_id: [1; 16], name: "Desk".into(), key: [0xAB; 32] };
        let text = format!("{p:?}");
        assert!(!text.contains("171") && !text.to_lowercase().contains("ab, ab"), "{text}");
    }

    /// Datagrams that arrive just as the wait for them times out, again and
    /// again: each is received
    #[cfg(windows)]
    #[test]
    fn a_timeout_takes_no_datagram_with_it() {
        use std::{sync::Arc, thread, time::Duration};
        const SENT: usize = 1_500;
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
        let to = socket.local_addr().unwrap();
        let sent = Arc::new(AtomicBool::new(false));
        let done = sent.clone();
        let receiver = thread::spawn(move || {
            let (mut got, mut timeouts) = (0, 0);
            let mut buf = [0u8; 64];
            loop {
                // Read before the receive: a timeout after the last send
                // means nothing is left
                let last = done.load(Ordering::Acquire);
                match recv_timed(&socket, &mut buf) {
                    Ok(_) => got += 1,
                    Err(_) if last => return (got, timeouts),
                    Err(_) => timeouts += 1,
                }
            }
        });
        let from = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        for _ in 0..SENT {
            from.send_to(&[1; 16], to).unwrap();
            thread::sleep(Duration::from_millis(1));
        }
        sent.store(true, Ordering::Release);
        let (got, timeouts) = receiver.join().unwrap();
        assert_eq!(got, SENT, "{timeouts} timeouts");
    }
}
