//! What BlueCaster's virtual audio device (`BlueCasterAudio`, a KMDF and
//! ACX driver) and the app say to each other. Shared by both sides, so
//! `no_std` and free of dependencies.
//!
//! # Opening and the handshake
//!
//! Every cable has a private device of its own. The app finds them by
//! [`INTERFACE_GUID`] (SetupAPI), picks one by its cable's number ([`cable`])
//! and opens it for overlapped I/O. It sends [`ioctl::GET_VERSION`] first, and
//! [`VersionInfo::compatible`] decides: the same [`PROTOCOL_MAJOR`] and every
//! [`REQUIRED_CAPABILITIES`] bit.
//!
//! # Reading what apps play
//!
//! One handle at a time can read: the first one that sends [`ioctl::READ`],
//! until it is closed. The driver refuses the reads of any other handle, and
//! every read while a program writes (below).
//! [`ioctl::GET_STATUS`] works on every handle, so that a program can show
//! what a cable does while another one reads from it. A program without
//! administrator rights asks the device of [`STATUS_INTERFACE_GUID`] instead.
//!
//! The app keeps several [`ioctl::READ`] requests pending. Whenever Windows
//! has written a packet to the speaker, the driver copies it into the oldest
//! pending read, behind a [`PacketHeader`], and completes it. The pending
//! reads are the only buffer: audio that finds none is dropped, and the gap
//! shows in the next [`PacketHeader::position`].
//!
//! The speaker runs on the PC's clock. A reader that plays on another one can
//! make it a little faster or slower ([`rate`]).
//!
//! Every read says which stream its audio belongs to and in which format, so
//! a reader needs no other request to follow format changes. When a stream
//! closes, a read without audio carries [`FLAG_END`] (if one is pending).
//!
//! # Writing what apps record
//!
//! The first handle that sends [`ioctl::WRITE`] has the microphone until it is
//! closed ([`WriteHeader`]). Recordings then get its audio and not the
//! speaker's; what other programs play goes nowhere. The speaker's volume does
//! not change what is written. A cable has a reader or a writer, never both.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod cable;
pub mod check;
pub mod rate;
mod status;
pub mod volume;
mod write;

pub use status::Status;
pub use write::{MAX_TARGET_US, WriteHeader, Written};

// ---- Names ----

/// The driver's service name (what the INF installs)
pub const SERVICE_NAME: &str = "BlueCasterAudio";

/// The hardware ID of every cable's device
pub const HARDWARE_ID: &str = r"ROOT\BlueCasterAudio";

/// The interface of the private device, as GUID fields:
/// {8D0C6C0E-3B0F-4B8E-9C0B-6C7E5A1F4D23}
pub const INTERFACE_GUID: (u32, u16, u16, [u8; 8]) =
    (0x8D0C_6C0E, 0x3B0F, 0x4B8E, [0x9C, 0x0B, 0x6C, 0x7E, 0x5A, 0x1F, 0x4D, 0x23]);

/// The interface of the device that only answers [`ioctl::GET_VERSION`] and
/// [`ioctl::GET_STATUS`]. Every cable has one, and signed-in users can open it
/// for reading: {8D0C6C0E-3B0F-4B8E-9C0B-6C7E5A1F4D24}
pub const STATUS_INTERFACE_GUID: (u32, u16, u16, [u8; 8]) =
    (0x8D0C_6C0E, 0x3B0F, 0x4B8E, [0x9C, 0x0B, 0x6C, 0x7E, 0x5A, 0x1F, 0x4D, 0x24]);

// ---- Versions ----

/// [`VersionInfo::magic`]: "BCAD"
pub const MAGIC: u32 = u32::from_le_bytes(*b"BCAD");
/// Changes when a layout or a meaning changes: app and driver must agree
///
/// 2: the speaker has a volume. The audio of a read stays at full scale, and
/// [`PacketHeader::levels`] says how loud it is meant to be. A program made
/// for version 1 would play it too loud, even while the speaker is muted.
pub const PROTOCOL_MAJOR: u16 = 2;
/// Grows when IOCTLs, capability bits or fields are added. 2.1 added
/// [`ioctl::SET_RATE`] and [`Status::rate_ppb`], 2.2 [`STATUS_INTERFACE_GUID`]
/// and [`Status::dropped`], 2.3 [`ioctl::WRITE`] and [`Status::writer`],
/// 2.4 [`Written::catching_up`].
pub const PROTOCOL_MINOR: u16 = 4;

/// [`VersionInfo::capabilities`]: [`ioctl::READ`]
pub const CAP_READ: u64 = 1 << 0;
/// [`VersionInfo::capabilities`]: [`ioctl::GET_STATUS`]
pub const CAP_STATUS: u64 = 1 << 1;
/// [`VersionInfo::capabilities`]: [`ioctl::SET_RATE`]
pub const CAP_RATE: u64 = 1 << 2;
/// [`VersionInfo::capabilities`]: [`ioctl::WRITE`]
pub const CAP_WRITE: u64 = 1 << 3;
/// What this app needs
pub const REQUIRED_CAPABILITIES: u64 = CAP_READ;
/// Everything a driver of this protocol version offers
pub const ALL_CAPABILITIES: u64 = CAP_READ | CAP_STATUS | CAP_RATE | CAP_WRITE;

/// Why the app refuses a driver
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mismatch {
    /// The answer is not a BlueCaster audio driver's (wrong size or magic)
    NotOurs,
    /// Another major version: the driver or the app has to be updated
    Major { driver: u16, app: u16 },
    /// Capabilities this app needs that the driver lacks
    Capabilities { missing: u64 },
}

impl core::fmt::Display for Mismatch {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Mismatch::NotOurs => f.write_str("the device did not answer as the BlueCaster audio driver"),
            Mismatch::Major { driver, app } => {
                write!(f, "audio driver protocol {driver} does not match this app's protocol {app}")
            }
            Mismatch::Capabilities { missing } => write!(f, "the audio driver lacks capabilities 0x{missing:x}"),
        }
    }
}

// ---- IOCTL codes ----

/// The device type in the IOCTL codes (vendor range 0x8000..=0xFFFF), next
/// to the USB driver's
pub const DEVICE_TYPE: u32 = 0xB1C1;

const METHOD_BUFFERED: u32 = 0;
/// The driver writes to the output buffer through an MDL
const METHOD_OUT_DIRECT: u32 = 2;
const FILE_ANY_ACCESS: u32 = 0;
const FILE_READ_ACCESS: u32 = 1;
const FILE_WRITE_ACCESS: u32 = 2;

/// CTL_CODE of winioctl.h
const fn ctl_code(function: u32, method: u32, access: u32) -> u32 {
    (DEVICE_TYPE << 16) | (access << 14) | (function << 2) | method
}

/// The IOCTLs. [`SET_RATE`](ioctl::SET_RATE) and [`WRITE`](ioctl::WRITE) take
/// input.
pub mod ioctl {
    use super::*;

    /// out [`VersionInfo`]. Any access: the first request on a handle.
    pub const GET_VERSION: u32 = ctl_code(0x800, METHOD_BUFFERED, FILE_ANY_ACCESS);
    /// out [`PacketHeader`], then the audio. Stays pending until there is
    /// some. The buffer holds between [`MIN_READ`] and [`MAX_READ`] bytes; a
    /// packet that is longer continues in the next read.
    pub const READ: u32 = ctl_code(0x801, METHOD_OUT_DIRECT, FILE_READ_ACCESS);
    /// out [`Status`]
    pub const GET_STATUS: u32 = ctl_code(0x802, METHOD_BUFFERED, FILE_READ_ACCESS);
    /// in: how much faster than the PC's clock the cable is to run, an `i32`
    /// in parts per billion, at most [`rate::MAX_PPB`] either way. Only for the
    /// handle that reads or writes; the correction ends when that is closed.
    pub const SET_RATE: u32 = ctl_code(0x803, METHOD_BUFFERED, FILE_WRITE_ACCESS);
    /// in [`WriteHeader`], then whole frames of audio, up to
    /// [`MAX_WRITE`] bytes in all; out [`Written`]. Never stays pending.
    pub const WRITE: u32 = ctl_code(0x804, METHOD_BUFFERED, FILE_WRITE_ACCESS);
}

/// Smallest buffer of a read: the header and 4 KB of audio
pub const MIN_READ: usize = PacketHeader::SIZE + 4096;
/// Largest buffer of a read
pub const MAX_READ: usize = PacketHeader::SIZE + 64 * 1024;
/// Longest input of a write: the header and 16 KB of audio
pub const MAX_WRITE: usize = WriteHeader::SIZE + 16 * 1024;

// ---- Structures ----

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn i32_at(b: &[u8], at: usize) -> i32 {
    u32_at(b, at).cast_signed()
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from(u32_at(b, at)) | u64::from(u32_at(b, at + 4)) << 32
}

fn put(b: &mut [u8], at: usize, v: &[u8]) {
    b[at..at + v.len()].copy_from_slice(v);
}

/// [`ioctl::GET_VERSION`]'s answer
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionInfo {
    /// [`MAGIC`]
    pub magic: u32,
    pub protocol_major: u16,
    pub protocol_minor: u16,
    /// The driver file's version (major, minor, patch, 0), for the log
    pub driver_version: [u16; 4],
    /// `CAP_*` bits
    pub capabilities: u64,
}

impl VersionInfo {
    pub const SIZE: usize = 24;

    /// What a driver of this protocol version answers
    pub const fn current(driver_version: [u16; 4]) -> Self {
        Self {
            magic: MAGIC,
            protocol_major: PROTOCOL_MAJOR,
            protocol_minor: PROTOCOL_MINOR,
            driver_version,
            capabilities: ALL_CAPABILITIES,
        }
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut b = [0; Self::SIZE];
        put(&mut b, 0, &self.magic.to_le_bytes());
        put(&mut b, 4, &self.protocol_major.to_le_bytes());
        put(&mut b, 6, &self.protocol_minor.to_le_bytes());
        for (i, v) in self.driver_version.iter().enumerate() {
            put(&mut b, 8 + 2 * i, &v.to_le_bytes());
        }
        put(&mut b, 16, &self.capabilities.to_le_bytes());
        b
    }

    /// None unless `b` is exactly [`Self::SIZE`] long
    pub fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| Self {
            magic: u32_at(b, 0),
            protocol_major: u16_at(b, 4),
            protocol_minor: u16_at(b, 6),
            driver_version: [u16_at(b, 8), u16_at(b, 10), u16_at(b, 12), u16_at(b, 14)],
            capabilities: u64_at(b, 16),
        })
    }

    /// Whether this app works with the driver that answered this
    pub fn compatible(&self) -> Result<(), Mismatch> {
        if self.magic != MAGIC {
            return Err(Mismatch::NotOurs);
        }
        if self.protocol_major != PROTOCOL_MAJOR {
            return Err(Mismatch::Major { driver: self.protocol_major, app: PROTOCOL_MAJOR });
        }
        match REQUIRED_CAPABILITIES & !self.capabilities {
            0 => Ok(()),
            missing => Err(Mismatch::Capabilities { missing }),
        }
    }
}

/// [`PacketHeader::flags`]: the stream closed; the read has no audio
pub const FLAG_END: u32 = 1 << 0;
/// This read's audio is copy-protected: the driver sends silence in its
/// place. Goes on for up to a few packets after the protection has ended.
pub const FLAG_PROTECTED: u32 = 1 << 1;

/// A stream's sample format: integer PCM, interleaved, little-endian, the
/// valid bits at the top of each container
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub sample_rate: u32,
    pub channels: u16,
    /// Bits a sample occupies
    pub container_bits: u16,
    /// Bits of them that carry audio
    pub valid_bits: u16,
}

impl Format {
    /// Bytes per audio frame
    pub const fn block(&self) -> usize {
        self.channels as usize * (self.container_bits / 8) as usize
    }
}

/// What every read starts with; the audio follows
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacketHeader {
    /// Audio frames of the stream before this audio
    pub position: u64,
    /// The performance counter (QueryPerformanceCounter) when the driver
    /// got the audio
    pub written: u64,
    /// The stream's number: another one for each stream, never 0
    pub stream: u32,
    /// `FLAG_*` bits
    pub flags: u32,
    pub format: Format,
    /// Bytes of audio behind the header, whole frames
    pub bytes: u32,
    /// How loud the left and the right channel are meant to be, in
    /// 1/65536 dB: 0 or less, or [`volume::SILENT`]. The audio itself is at
    /// full scale.
    pub levels: [i32; volume::CHANNELS],
}

impl PacketHeader {
    pub const SIZE: usize = 48;

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut b = [0; Self::SIZE];
        put(&mut b, 0, &self.position.to_le_bytes());
        put(&mut b, 8, &self.written.to_le_bytes());
        put(&mut b, 16, &self.stream.to_le_bytes());
        put(&mut b, 20, &self.flags.to_le_bytes());
        put(&mut b, 24, &self.format.sample_rate.to_le_bytes());
        put(&mut b, 28, &self.format.channels.to_le_bytes());
        put(&mut b, 30, &self.format.container_bits.to_le_bytes());
        put(&mut b, 32, &self.format.valid_bits.to_le_bytes());
        // 34: reserved, 0
        put(&mut b, 36, &self.bytes.to_le_bytes());
        put(&mut b, 40, &self.levels[0].to_le_bytes());
        put(&mut b, 44, &self.levels[1].to_le_bytes());
        b
    }

    /// The header and the audio of a completed read (`read`: as many bytes
    /// as the request returned). None if the two do not fit together, or the
    /// format makes no sense.
    pub fn split(read: &[u8]) -> Option<(Self, &[u8])> {
        let (head, audio) = read.split_at_checked(Self::SIZE)?;
        let header = Self {
            position: u64_at(head, 0),
            written: u64_at(head, 8),
            stream: u32_at(head, 16),
            flags: u32_at(head, 20),
            format: Format {
                sample_rate: u32_at(head, 24),
                channels: u16_at(head, 28),
                container_bits: u16_at(head, 30),
                valid_bits: u16_at(head, 32),
            },
            bytes: u32_at(head, 36),
            levels: [i32_at(head, 40), i32_at(head, 44)],
        };
        let f = &header.format;
        let sound = header.stream != 0
            && f.sample_rate != 0
            && f.channels != 0
            && matches!(f.container_bits, 16 | 24 | 32)
            && (1..=f.container_bits).contains(&f.valid_bits)
            && audio.len() == header.bytes as usize
            && audio.len().is_multiple_of(f.block())
            && (header.flags & FLAG_END == 0 || audio.is_empty());
        sound.then_some((header, audio))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn header(bytes: u32) -> PacketHeader {
        PacketHeader {
            position: 0x0102_0304_0506_0708,
            written: 0x1112_1314_1516_1718,
            stream: 0x2122_2324,
            flags: FLAG_PROTECTED,
            format: Format { sample_rate: 48_000, channels: 2, container_bits: 32, valid_bits: 24 },
            bytes,
            levels: [-2, volume::SILENT],
        }
    }

    fn read(header: &PacketHeader, audio: usize) -> Vec<u8> {
        let mut b = header.to_bytes().to_vec();
        b.resize(PacketHeader::SIZE + audio, 7);
        b
    }

    /// The codes as numbers: a change here breaks every installed driver
    #[test]
    fn codes_and_layouts_are_fixed() {
        assert_eq!((ioctl::GET_VERSION, ioctl::READ), (0xB1C1_2000, 0xB1C1_6006));
        assert_eq!((ioctl::GET_STATUS, ioctl::SET_RATE), (0xB1C1_6008, 0xB1C1_A00C));
        assert_eq!(ioctl::WRITE, 0xB1C1_A010);
        let b = header(8).to_bytes();
        assert_eq!(b[..8], [8, 7, 6, 5, 4, 3, 2, 1]);
        assert_eq!(b[16..24], [0x24, 0x23, 0x22, 0x21, 2, 0, 0, 0]);
        assert_eq!(b[24..40], [0x80, 0xBB, 0, 0, 2, 0, 32, 0, 24, 0, 0, 0, 8, 0, 0, 0]);
        assert_eq!(b[40..], [0xFE, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0x80]);
        let v = VersionInfo::current([1, 2, 3, 0]).to_bytes();
        assert_eq!(v[..16], [b'B', b'C', b'A', b'D', 2, 0, 4, 0, 1, 0, 2, 0, 3, 0, 0, 0]);
    }

    #[test]
    fn a_read_comes_back() {
        let h = header(16);
        let b = read(&h, 16);
        assert_eq!(PacketHeader::split(&b), Some((h, &b[PacketHeader::SIZE..])));
    }

    #[test]
    fn refuses_reads_that_do_not_fit_together() {
        let bad = |change: fn(&mut PacketHeader)| {
            let mut h = header(16);
            change(&mut h);
            PacketHeader::split(&read(&h, 16)).is_none()
        };
        assert!(!bad(|_| {}));
        assert!(bad(|h| h.bytes = 8));
        assert!(bad(|h| h.stream = 0));
        assert!(bad(|h| h.format.channels = 0));
        assert!(bad(|h| h.format.sample_rate = 0));
        assert!(bad(|h| h.format.container_bits = 20));
        assert!(bad(|h| h.format.valid_bits = 33));
        assert!(bad(|h| h.flags = FLAG_END));
        assert!(PacketHeader::split(&read(&header(12), 12)).is_none());
        assert!(PacketHeader::split(&[0; PacketHeader::SIZE - 1]).is_none());
    }

    #[test]
    fn handshake() {
        let v = VersionInfo::current([0, 1, 0, 0]);
        assert_eq!(VersionInfo::decode(&v.to_bytes()), Some(v));
        assert_eq!(VersionInfo::decode(&v.to_bytes()[1..]), None);
        assert_eq!(v.compatible(), Ok(()));
        assert_eq!(VersionInfo { magic: 1, ..v }.compatible(), Err(Mismatch::NotOurs));
        assert_eq!(VersionInfo { protocol_major: 1, ..v }.compatible(), Err(Mismatch::Major { driver: 1, app: 2 }));
        assert_eq!(VersionInfo { protocol_minor: 9, ..v }.compatible(), Ok(()));
        assert_eq!(
            VersionInfo { capabilities: 0, ..v }.compatible(),
            Err(Mismatch::Capabilities { missing: CAP_READ })
        );
    }
}
