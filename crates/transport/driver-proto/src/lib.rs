//! What BlueCaster's USB driver (`BlueCasterUsb`, a KMDF function driver
//! for one USB Bluetooth adapter) and the app say to each other. Shared by
//! both sides: the app's driver link (hci-transport `usb_link::driver`) and
//! the driver itself (`drivers/bluecaster-usb`), so `no_std` and free of
//! dependencies.
//!
//! The driver is a pass-through to the adapter's USB pipes, nothing more:
//! every HCI rule, chip quirk and stream policy stays in the app, written
//! once for every link. The driver checks every request ([`check`]) and
//! never forwards a URB the app made up.
//!
//! # Opening and the handshake
//!
//! The app finds the driver's devices by [`INTERFACE_GUID`] (SetupAPI),
//! opens one for overlapped I/O (the driver allows one open at a time) and
//! sends [`ioctl::GET_VERSION`] first. [`VersionInfo::compatible`] decides:
//! the same [`PROTOCOL_MAJOR`], a minor version of at least
//! [`MIN_DRIVER_MINOR`] and every [`REQUIRED_CAPABILITIES`] bit. Anything
//! else is refused with a [`Mismatch`] the app shows, so app and driver can
//! be updated apart: a minor version only adds IOCTLs or capability bits,
//! a major version changes a layout.
//!
//! After a sleep and resume, or a cycle port, the open handle is dead: its
//! requests fail with `DEVICE_NOT_CONNECTED` while it still holds the
//! exclusive open. The app closes it and opens the device again.
//!
//! # Where the driver differs from WinUSB
//!
//! - RELEASE_INTERFACE and closing the handle put the interface back on
//!   alternate setting 0 (frees isochronous bandwidth); WinUSB keeps it.
//! - [`ISOCH_CONTINUE`] never fails: an isochronous URB is always
//!   scheduled with the ASAP flag, so a stream that fell behind continues
//!   late instead of refusing the transfer as WinUSB does.
//! - SET_ADDRESS, SET_CONFIGURATION, SET_INTERFACE, SET_DESCRIPTOR and
//!   CLEAR_FEATURE to an endpoint are refused as control transfers
//!   ([`check::control`]); SET_ALT_SETTING and RESET_PIPE carry the last
//!   two.
//!
//! # Link trait to IOCTL
//!
//! Every USB operation the app's transport uses (the hci-transport link
//! traits) and the IOCTL that carries it. A row for each method is the
//! proof that the driver link loses nothing the WinUSB link does.
//!
//! | Link trait method | IOCTL | Notes |
//! |---|---|---|
//! | `UsbLink::available` | (SetupAPI, service query) | driver installed |
//! | `UsbLink::list` | (SetupAPI by [`INTERFACE_GUID`]) | path, instance ID, IDs |
//! | `UsbLink::open` | open + [`ioctl::GET_VERSION`], [`ioctl::GET_DEVICE_INFO`], [`ioctl::GET_CONFIG_DESCRIPTOR`] | descriptors cached at open |
//! | `LinkDevice::device_descriptor` | [`ioctl::GET_DEVICE_INFO`] (cached) | |
//! | `LinkDevice::speed` | [`ioctl::GET_DEVICE_INFO`] (cached) | [`Speed`] |
//! | `LinkDevice::active_configuration` | [`ioctl::GET_CONFIG_DESCRIPTOR`] (cached) | |
//! | `LinkDevice::configurations` | [`ioctl::GET_CONFIG_DESCRIPTOR`] per index (cached) | |
//! | `LinkDevice::claim_interface` | [`ioctl::CLAIM_INTERFACE`], [`ioctl::GET_ALT_SETTING`] | released by [`ioctl::RELEASE_INTERFACE`] |
//! | `LinkInterface::descriptors` | (cached configuration) | |
//! | `LinkInterface::alt_setting` | (cached, from [`ioctl::GET_ALT_SETTING`]) | |
//! | `LinkInterface::set_alt_setting` | [`ioctl::SET_ALT_SETTING`] | ends the interface's isochronous streams |
//! | `LinkInterface::interrupt_in/out`, `bulk_in/out` | (checked against the cached descriptors) | the driver checks each transfer again |
//! | `LinkInterface::control_in` | [`ioctl::CONTROL_IN`] | |
//! | `LinkInterface::control_out` | [`ioctl::CONTROL_OUT`] | |
//! | `LinkInterface::control_out_raw` | [`ioctl::CONTROL_OUT`] with [`CONTROL_RAW`] | reserved type / recipient |
//! | `LinkInterface::isoch_pipes` | [`ioctl::QUERY_PIPES`] | any alternate setting |
//! | `LinkInterface::isoch_in` | [`ioctl::ISOCH_REGISTER`] | ends with [`ioctl::ISOCH_UNREGISTER`] |
//! | `LinkInterface::isoch_out` | [`ioctl::ISOCH_REGISTER`] | ends with [`ioctl::ISOCH_UNREGISTER`] |
//! | `LinkPipe::submit` (IN) | [`ioctl::READ_PIPE`] | one overlapped IOCTL per transfer; [`PIPE_READ_TIME`] adds the completion time |
//! | `LinkPipe::submit` (OUT) | [`ioctl::WRITE_PIPE`] | |
//! | `LinkPipe::cancel_all` | [`ioctl::ABORT_PIPE`] (+ CancelIoEx) | |
//! | `LinkPipe::wait_next_complete`, `poll_next_complete`, `pending` | (overlapped completion) | |
//! | `LinkPipe::clear_halt` | [`ioctl::RESET_PIPE`] | CLEAR_FEATURE(ENDPOINT_HALT) + host side reset |
//! | `LinkPipe::address`, `max_packet_size` | (cached descriptors) | |
//! | `IsochInStream::submit` | [`ioctl::ISOCH_READ`] | [`ISOCH_CONTINUE`] = continue stream, else ASAP |
//! | `IsochInStream::complete`, `packets` | (overlapped completion; [`IsochPacket`] per packet) | |
//! | `IsochInStream::abort` | [`ioctl::ABORT_PIPE`] (+ CancelIoEx) | |
//! | `IsochOutStream::submit` | [`ioctl::ISOCH_WRITE`] | [`ISOCH_CONTINUE`] as above |
//! | `IsochOutStream::complete`, `abort` | (overlapped completion), [`ioctl::ABORT_PIPE`] | |
//! | `wait_handle` (both streams) | (the overlapped I/O's event) | |
//! | `LinkDevice::cycle_port` | [`ioctl::CYCLE_PORT`] | re-enumerate, as a replug ([`CAP_CYCLE_PORT`]) |
//! | (the link itself) | [`ioctl::GET_STATS`] | the driver's counters, for the log ([`CAP_STATS`]) |
//!
//! # Status codes
//!
//! The driver completes requests with the NTSTATUS values in [`status`];
//! Windows hands the app the Win32 code beside each, which the app reads as
//! WinUSB's: a stall is `ERROR_GEN_FAILURE` (31) on both links.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod check;

// ---- Names ----

/// The driver's service name (what SetupAPI reports as the device's
/// service, and what the INF installs)
pub const SERVICE_NAME: &str = "BlueCasterUsb";

/// The driver package's INF file name; the app ships it in a `driver`
/// folder beside its driver helper (bluecaster-driver.exe)
pub const INF_NAME: &str = "bluecasterusb.inf";

/// A GUID in Windows' layout
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

/// The device interface the driver registers for each adapter it runs:
/// {1F73149B-FB1B-4487-A8E0-65B7656E2507}
pub const INTERFACE_GUID: Guid =
    Guid { data1: 0x1F73_149B, data2: 0xFB1B, data3: 0x4487, data4: [0xA8, 0xE0, 0x65, 0xB7, 0x65, 0x6E, 0x25, 0x07] };

/// [`INTERFACE_GUID`] as text, the way the registry, the INF and SetupAPI
/// write it (a test keeps the two equal)
pub const INTERFACE_GUID_STR: &str = "{1F73149B-FB1B-4487-A8E0-65B7656E2507}";

impl core::fmt::Display for Guid {
    /// `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`, as INFs and the registry
    /// write GUIDs
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let d = &self.data4;
        write!(
            f,
            "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
            self.data1, self.data2, self.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
        )
    }
}

// ---- Versions ----

/// [`VersionInfo::magic`]: "BCUD"
pub const MAGIC: u32 = u32::from_le_bytes(*b"BCUD");
/// Changes when a layout or a meaning changes: app and driver must agree
pub const PROTOCOL_MAJOR: u16 = 1;
/// Grows when IOCTLs or capability bits are added (1: [`CAP_READ_TIME`],
/// 2: [`CAP_STATS`])
pub const PROTOCOL_MINOR: u16 = 2;
/// The oldest minor version of [`PROTOCOL_MAJOR`] this app works with
pub const MIN_DRIVER_MINOR: u16 = 0;

/// [`VersionInfo::capabilities`]: isochronous streams
/// ([`ioctl::ISOCH_REGISTER`] and the rest)
pub const CAP_ISOCH: u64 = 1 << 0;
/// [`CONTROL_RAW`] control transfers
pub const CAP_CONTROL_RAW: u64 = 1 << 1;
/// [`ioctl::CYCLE_PORT`]
pub const CAP_CYCLE_PORT: u64 = 1 << 2;
/// [`PIPE_READ_TIME`] on [`ioctl::READ_PIPE`] (protocol 1.1). Optional: the
/// app only measures how late reads are picked up with it
pub const CAP_READ_TIME: u64 = 1 << 3;
/// [`ioctl::GET_STATS`] (protocol 1.2). Optional: the app only logs them
pub const CAP_STATS: u64 = 1 << 4;
/// What this app needs: everything the WinUSB link does
pub const REQUIRED_CAPABILITIES: u64 = CAP_ISOCH | CAP_CONTROL_RAW;
/// Everything a driver of this protocol version offers
pub const ALL_CAPABILITIES: u64 = CAP_ISOCH | CAP_CONTROL_RAW | CAP_CYCLE_PORT | CAP_READ_TIME | CAP_STATS;

/// Why the app refuses a driver
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mismatch {
    /// The answer is not a BlueCaster driver's (wrong size or magic)
    NotOurs,
    /// Another major version: the driver or the app has to be updated
    Major { driver: u16, app: u16 },
    /// The driver is older than this app needs
    Minor { driver: u16, needed: u16 },
    /// Capabilities this app needs that the driver lacks
    Capabilities { missing: u64 },
}

impl core::fmt::Display for Mismatch {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Mismatch::NotOurs => f.write_str("the device did not answer as the BlueCaster driver"),
            Mismatch::Major { driver, app } => {
                write!(f, "driver protocol {driver} does not match this app's protocol {app}")
            }
            Mismatch::Minor { driver, needed } => {
                write!(f, "driver protocol 1.{driver} is older than the 1.{needed} this app needs")
            }
            Mismatch::Capabilities { missing } => write!(f, "the driver lacks capabilities 0x{missing:x}"),
        }
    }
}

// ---- IOCTL codes ----

/// The device type in the IOCTL codes (vendor range 0x8000..=0xFFFF)
pub const DEVICE_TYPE: u32 = 0xB1C0;

pub const METHOD_BUFFERED: u32 = 0;
/// The output buffer carries data to the device (an MDL, read by it)
pub const METHOD_IN_DIRECT: u32 = 1;
/// The output buffer carries data from the device (an MDL, written by it)
pub const METHOD_OUT_DIRECT: u32 = 2;
pub const FILE_ANY_ACCESS: u32 = 0;
pub const FILE_READ_ACCESS: u32 = 1;
pub const FILE_WRITE_ACCESS: u32 = 2;

/// CTL_CODE of winioctl.h
pub const fn ctl_code(device_type: u32, function: u32, method: u32, access: u32) -> u32 {
    (device_type << 16) | (access << 14) | (function << 2) | method
}

/// The transfer method of an IOCTL code
pub const fn method_of(code: u32) -> u32 {
    code & 3
}

/// The function number of an IOCTL code
pub const fn function_of(code: u32) -> u32 {
    (code >> 2) & 0xFFF
}

const fn rw(function: u32, method: u32) -> u32 {
    ctl_code(DEVICE_TYPE, function, method, FILE_READ_ACCESS | FILE_WRITE_ACCESS)
}

/// The IOCTLs. Input and output are the structures named; "data" is the
/// DeviceIoControl output buffer of a direct-method IOCTL.
pub mod ioctl {
    use super::*;

    /// no input, out [`VersionInfo`]. Any access: the first request on a
    /// handle.
    pub const GET_VERSION: u32 = ctl_code(DEVICE_TYPE, 0x800, METHOD_BUFFERED, FILE_ANY_ACCESS);
    /// no input, out [`DeviceInfo`]
    pub const GET_DEVICE_INFO: u32 = rw(0x801, METHOD_BUFFERED);
    /// in [`ConfigRequest`], out the configuration descriptor with all its
    /// interfaces (up to the output length; the answer's wTotalLength says
    /// whether it was cut)
    pub const GET_CONFIG_DESCRIPTOR: u32 = rw(0x802, METHOD_BUFFERED);
    /// in [`InterfaceRequest`] (alt ignored): this handle uses the interface
    pub const CLAIM_INTERFACE: u32 = rw(0x803, METHOD_BUFFERED);
    /// in [`InterfaceRequest`] (alt ignored): ends its pending transfers and
    /// streams
    pub const RELEASE_INTERFACE: u32 = rw(0x804, METHOD_BUFFERED);
    /// in [`InterfaceRequest`] (alt ignored), out [`InterfaceRequest`] with
    /// the current alternate setting
    pub const GET_ALT_SETTING: u32 = rw(0x805, METHOD_BUFFERED);
    /// in [`InterfaceRequest`]: selects the alternate setting (SET_INTERFACE)
    pub const SET_ALT_SETTING: u32 = rw(0x806, METHOD_BUFFERED);
    /// in [`InterfaceRequest`], out [`PipeEntry`] for each endpoint of that
    /// alternate setting (any setting, as WinUsb_QueryPipeEx)
    pub const QUERY_PIPES: u32 = rw(0x807, METHOD_BUFFERED);
    /// in [`ControlRequest`] (direction IN), data from the device
    pub const CONTROL_IN: u32 = rw(0x808, METHOD_OUT_DIRECT);
    /// in [`ControlRequest`] (direction OUT), data to the device
    pub const CONTROL_OUT: u32 = rw(0x809, METHOD_IN_DIRECT);
    /// in [`PipeRequest`], data from a bulk / interrupt IN pipe
    pub const READ_PIPE: u32 = rw(0x80A, METHOD_OUT_DIRECT);
    /// in [`PipeRequest`], data to a bulk / interrupt OUT pipe
    pub const WRITE_PIPE: u32 = rw(0x80B, METHOD_IN_DIRECT);
    /// in [`PipeRequest`]: cancels every pending transfer on the pipe
    pub const ABORT_PIPE: u32 = rw(0x80C, METHOD_BUFFERED);
    /// in [`PipeRequest`]: clears a halt (CLEAR_FEATURE and host side)
    pub const RESET_PIPE: u32 = rw(0x80D, METHOD_BUFFERED);
    /// in [`IsochRegister`], out [`IsochStream`]
    pub const ISOCH_REGISTER: u32 = rw(0x80E, METHOD_BUFFERED);
    /// in [`IsochStream`] (only `stream` read): cancels and frees it
    pub const ISOCH_UNREGISTER: u32 = rw(0x80F, METHOD_BUFFERED);
    /// in [`IsochTransfer`], data: [`IsochPacket`] per packet, then the
    /// packets' bytes ([`isoch_read_len`]). Succeeds as long as the
    /// transfer ran, also when every packet failed: each result has its
    /// packet's status.
    pub const ISOCH_READ: u32 = rw(0x810, METHOD_OUT_DIRECT);
    /// in [`IsochTransfer`], data to send (up to the stream's slot length)
    pub const ISOCH_WRITE: u32 = rw(0x811, METHOD_IN_DIRECT);
    /// no input: re-enumerates the adapter (as a replug); the handle is gone
    /// afterwards
    pub const CYCLE_PORT: u32 = rw(0x812, METHOD_BUFFERED);
    /// no input, out [`DriverStats`] ([`CAP_STATS`])
    pub const GET_STATS: u32 = rw(0x813, METHOD_BUFFERED);

    /// Every code, for uniqueness checks and the driver's dispatch table
    pub const ALL: [u32; 20] = [
        GET_VERSION,
        GET_DEVICE_INFO,
        GET_CONFIG_DESCRIPTOR,
        CLAIM_INTERFACE,
        RELEASE_INTERFACE,
        GET_ALT_SETTING,
        SET_ALT_SETTING,
        QUERY_PIPES,
        CONTROL_IN,
        CONTROL_OUT,
        READ_PIPE,
        WRITE_PIPE,
        ABORT_PIPE,
        RESET_PIPE,
        ISOCH_REGISTER,
        ISOCH_UNREGISTER,
        ISOCH_READ,
        ISOCH_WRITE,
        CYCLE_PORT,
        GET_STATS,
    ];
}

// ---- Limits ----

/// Largest control transfer data stage
pub const MAX_CONTROL_DATA: usize = 4096;
/// Longest control transfer timeout the driver accepts
pub const MAX_CONTROL_TIMEOUT_MS: u32 = 60_000;
/// Largest bulk / interrupt transfer
pub const MAX_PIPE_TRANSFER: usize = 1 << 20;
/// Largest configuration descriptor (wTotalLength)
pub const MAX_CONFIG_DESCRIPTOR: usize = 0xFFFF;
/// Most endpoints [`ioctl::QUERY_PIPES`] reports for one setting
pub const MAX_PIPES: usize = 32;
/// Most isochronous packets in one transfer (high speed; full speed: 255)
pub const MAX_ISOCH_PACKETS: u32 = 1024;
/// Most isochronous packets in one full-speed transfer
pub const MAX_ISOCH_PACKETS_FULL_SPEED: u32 = 255;
/// Most transfer slots of one stream
pub const MAX_ISOCH_SLOTS: u32 = 64;
/// Most bytes of one isochronous packet (high-bandwidth high speed: 3 x 1024)
pub const MAX_ISOCH_PACKET_LEN: u32 = 3 * 1024;
/// Most bytes one isochronous slot carries
pub const MAX_ISOCH_SLOT_BYTES: u32 = 256 * 1024;
/// Most streams one handle has registered at a time
pub const MAX_ISOCH_STREAMS: u32 = 8;

// ---- Flags ----

/// [`ControlRequest::flags`]: send the SETUP packet as it is, reserved
/// type and recipient bits included (Adapters > Developer, vendor quirks)
pub const CONTROL_RAW: u32 = 1 << 0;
/// [`IsochTransfer::flags`]: start right after the stream's previous
/// transfer; without it, as soon as possible (WinUSB's ContinueStream)
pub const ISOCH_CONTINUE: u32 = 1 << 0;
/// [`PipeRequest::flags`] of a read ([`CAP_READ_TIME`]): the last
/// [`READ_TIME_LEN`] bytes of the data buffer are not read into. When the
/// transfer completes, the driver writes there the interrupt time
/// (KeQueryInterruptTimePrecise, 100 ns units, little-endian) at which it
/// did, the clock QueryInterruptTimePrecise reads in the app. The bytes
/// returned count the data only.
pub const PIPE_READ_TIME: u32 = 1 << 0;
/// The completion time a [`PIPE_READ_TIME`] read ends with
pub const READ_TIME_LEN: usize = 8;

/// The completion time at the end of a [`PIPE_READ_TIME`] read's buffer
/// (`buffer` whole, as long as it was sent); None if it is too short
pub fn read_time(buffer: &[u8]) -> Option<u64> {
    let at = buffer.len().checked_sub(READ_TIME_LEN)?;
    Some(u64_at(buffer, at))
}

// ---- Speeds ----

/// [`DeviceInfo::speed`]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Speed {
    Unknown = 0,
    Low = 1,
    Full = 2,
    High = 3,
    Super = 4,
    SuperPlus = 5,
}

impl Speed {
    pub fn from_u8(v: u8) -> Speed {
        match v {
            1 => Speed::Low,
            2 => Speed::Full,
            3 => Speed::High,
            4 => Speed::Super,
            5 => Speed::SuperPlus,
            _ => Speed::Unknown,
        }
    }
}

/// [`PipeEntry::kind`]: the endpoint's transfer type (bmAttributes & 3)
pub const PIPE_CONTROL: u8 = 0;
pub const PIPE_ISOCHRONOUS: u8 = 1;
pub const PIPE_BULK: u8 = 2;
pub const PIPE_INTERRUPT: u8 = 3;

// ---- Little-endian helpers ----

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut v = [0u8; 8];
    v.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(v)
}

fn put(b: &mut [u8], at: usize, v: &[u8]) {
    b[at..at + v.len()].copy_from_slice(v);
}

/// A request or answer of fixed size: `#[repr(C)]` for the driver, which
/// reads it in place, and encoded field by field here for the app (no
/// unsafe on that side). The tests check that both agree.
pub trait Wire: Sized {
    const SIZE: usize;
    /// Writes `SIZE` bytes into `out` (at least that long)
    fn encode_into(&self, out: &mut [u8]);
    /// None unless `bytes` is exactly `SIZE` long
    fn decode(bytes: &[u8]) -> Option<Self>;
}

macro_rules! to_bytes {
    ($t:ty) => {
        impl $t {
            pub fn to_bytes(&self) -> [u8; <$t as Wire>::SIZE] {
                let mut b = [0u8; <$t as Wire>::SIZE];
                self.encode_into(&mut b);
                b
            }
        }
    };
}

// ---- Structures ----

/// [`ioctl::GET_VERSION`]'s answer
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VersionInfo {
    /// [`MAGIC`]
    pub magic: u32,
    pub protocol_major: u16,
    pub protocol_minor: u16,
    /// The driver file's version (major, minor, patch, build), for the log
    pub driver_version: [u16; 4],
    /// `CAP_*` bits
    pub capabilities: u64,
}

impl Wire for VersionInfo {
    const SIZE: usize = 24;
    fn encode_into(&self, b: &mut [u8]) {
        put(b, 0, &self.magic.to_le_bytes());
        put(b, 4, &self.protocol_major.to_le_bytes());
        put(b, 6, &self.protocol_minor.to_le_bytes());
        for (i, v) in self.driver_version.iter().enumerate() {
            put(b, 8 + 2 * i, &v.to_le_bytes());
        }
        put(b, 16, &self.capabilities.to_le_bytes());
    }
    fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| VersionInfo {
            magic: u32_at(b, 0),
            protocol_major: u16_at(b, 4),
            protocol_minor: u16_at(b, 6),
            driver_version: [u16_at(b, 8), u16_at(b, 10), u16_at(b, 12), u16_at(b, 14)],
            capabilities: u64_at(b, 16),
        })
    }
}
to_bytes!(VersionInfo);

impl VersionInfo {
    /// What a driver of this protocol version answers
    pub const fn current(driver_version: [u16; 4]) -> VersionInfo {
        VersionInfo {
            magic: MAGIC,
            protocol_major: PROTOCOL_MAJOR,
            protocol_minor: PROTOCOL_MINOR,
            driver_version,
            capabilities: ALL_CAPABILITIES,
        }
    }

    /// Whether this app works with the driver that answered this
    pub fn compatible(&self) -> Result<(), Mismatch> {
        if self.magic != MAGIC {
            return Err(Mismatch::NotOurs);
        }
        if self.protocol_major != PROTOCOL_MAJOR {
            return Err(Mismatch::Major { driver: self.protocol_major, app: PROTOCOL_MAJOR });
        }
        // Always false while MIN_DRIVER_MINOR is 0; the check is for later
        #[allow(clippy::absurd_extreme_comparisons)]
        if self.protocol_minor < MIN_DRIVER_MINOR {
            return Err(Mismatch::Minor { driver: self.protocol_minor, needed: MIN_DRIVER_MINOR });
        }
        let missing = REQUIRED_CAPABILITIES & !self.capabilities;
        if missing != 0 {
            return Err(Mismatch::Capabilities { missing });
        }
        Ok(())
    }
}

/// [`ioctl::GET_DEVICE_INFO`]'s answer
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DeviceInfo {
    /// [`Speed`] as u8
    pub speed: u8,
    /// Index of the active configuration (0 for nearly every device)
    pub active_configuration: u8,
    /// The configurations [`ioctl::GET_CONFIG_DESCRIPTOR`] has, by index
    /// from 0. Early drivers report the device descriptor's
    /// bNumConfigurations here, which can be more.
    pub num_configurations: u8,
    /// Interfaces of the active configuration that the driver has no room
    /// for, so [`ioctl::CLAIM_INTERFACE`] refuses them. Drivers before
    /// 2026-12-28 always report 0.
    pub interfaces_left_out: u8,
    /// The 18-byte device descriptor
    pub device_descriptor: [u8; 18],
    pub reserved2: [u8; 2],
}

impl Wire for DeviceInfo {
    const SIZE: usize = 24;
    fn encode_into(&self, b: &mut [u8]) {
        b[0] = self.speed;
        b[1] = self.active_configuration;
        b[2] = self.num_configurations;
        b[3] = self.interfaces_left_out;
        put(b, 4, &self.device_descriptor);
        put(b, 22, &self.reserved2);
    }
    fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| {
            let mut device_descriptor = [0u8; 18];
            device_descriptor.copy_from_slice(&b[4..22]);
            DeviceInfo {
                speed: b[0],
                active_configuration: b[1],
                num_configurations: b[2],
                interfaces_left_out: b[3],
                device_descriptor,
                reserved2: [b[22], b[23]],
            }
        })
    }
}
to_bytes!(DeviceInfo);

/// [`ioctl::GET_CONFIG_DESCRIPTOR`]'s request
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ConfigRequest {
    /// Configuration index (not bConfigurationValue)
    pub index: u8,
    pub reserved: [u8; 3],
}

impl Wire for ConfigRequest {
    const SIZE: usize = 4;
    fn encode_into(&self, b: &mut [u8]) {
        b[0] = self.index;
        put(b, 1, &self.reserved);
    }
    fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| ConfigRequest { index: b[0], reserved: [b[1], b[2], b[3]] })
    }
}
to_bytes!(ConfigRequest);

/// An interface (and alternate setting) of the device
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InterfaceRequest {
    /// bInterfaceNumber
    pub interface: u8,
    /// bAlternateSetting
    pub alt: u8,
    pub reserved: [u8; 2],
}

impl Wire for InterfaceRequest {
    const SIZE: usize = 4;
    fn encode_into(&self, b: &mut [u8]) {
        b[0] = self.interface;
        b[1] = self.alt;
        put(b, 2, &self.reserved);
    }
    fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| InterfaceRequest { interface: b[0], alt: b[1], reserved: [b[2], b[3]] })
    }
}
to_bytes!(InterfaceRequest);

/// One endpoint of an alternate setting, as the USB stack has it
/// (WINUSB_PIPE_INFORMATION_EX's fields)
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PipeEntry {
    /// bEndpointAddress (bit 7: IN)
    pub address: u8,
    /// `PIPE_*`
    pub kind: u8,
    /// bInterval as in the endpoint descriptor (what
    /// [`check::packets_per_frame`] takes)
    pub interval: u8,
    pub reserved: u8,
    /// wMaxPacketSize (bits 0..=10)
    pub max_packet_size: u16,
    pub reserved2: u16,
    /// Bytes per service interval (high-bandwidth: packets per microframe
    /// times the packet size; SuperSpeed: from the companion descriptor)
    pub max_bytes_per_interval: u32,
}

impl Wire for PipeEntry {
    const SIZE: usize = 12;
    fn encode_into(&self, b: &mut [u8]) {
        b[0] = self.address;
        b[1] = self.kind;
        b[2] = self.interval;
        b[3] = self.reserved;
        put(b, 4, &self.max_packet_size.to_le_bytes());
        put(b, 6, &self.reserved2.to_le_bytes());
        put(b, 8, &self.max_bytes_per_interval.to_le_bytes());
    }
    fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| PipeEntry {
            address: b[0],
            kind: b[1],
            interval: b[2],
            reserved: b[3],
            max_packet_size: u16_at(b, 4),
            reserved2: u16_at(b, 6),
            max_bytes_per_interval: u32_at(b, 8),
        })
    }
}
to_bytes!(PipeEntry);

/// A control transfer on the default pipe
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ControlRequest {
    /// The SETUP packet; wLength must equal the data length
    pub setup: [u8; 8],
    /// 1..=[`MAX_CONTROL_TIMEOUT_MS`]
    pub timeout_ms: u32,
    /// [`CONTROL_RAW`]
    pub flags: u32,
}

impl Wire for ControlRequest {
    const SIZE: usize = 16;
    fn encode_into(&self, b: &mut [u8]) {
        put(b, 0, &self.setup);
        put(b, 8, &self.timeout_ms.to_le_bytes());
        put(b, 12, &self.flags.to_le_bytes());
    }
    fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| {
            let mut setup = [0u8; 8];
            setup.copy_from_slice(&b[..8]);
            ControlRequest { setup, timeout_ms: u32_at(b, 8), flags: u32_at(b, 12) }
        })
    }
}
to_bytes!(ControlRequest);

impl ControlRequest {
    /// wLength of the SETUP packet
    pub fn length(&self) -> u16 {
        u16::from_le_bytes([self.setup[6], self.setup[7]])
    }
}

/// A bulk or interrupt pipe of a claimed interface's current setting
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PipeRequest {
    /// bEndpointAddress
    pub pipe: u8,
    pub reserved: [u8; 3],
    /// [`PIPE_READ_TIME`] (reads, protocol 1.1) or 0
    pub flags: u32,
    /// 0: none (the transfer waits until it completes or is cancelled)
    pub timeout_ms: u32,
}

impl Wire for PipeRequest {
    const SIZE: usize = 12;
    fn encode_into(&self, b: &mut [u8]) {
        b[0] = self.pipe;
        put(b, 1, &self.reserved);
        put(b, 4, &self.flags.to_le_bytes());
        put(b, 8, &self.timeout_ms.to_le_bytes());
    }
    fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| PipeRequest {
            pipe: b[0],
            reserved: [b[1], b[2], b[3]],
            flags: u32_at(b, 4),
            timeout_ms: u32_at(b, 8),
        })
    }
}
to_bytes!(PipeRequest);

/// [`ioctl::ISOCH_REGISTER`]'s request: the equivalent of
/// WinUsb_RegisterIsochBuffer. The driver checks the pipe (isochronous, in
/// a claimed interface's current setting, the direction it says) and keeps
/// what each transfer needs, so the transfers themselves only name a slot.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IsochRegister {
    /// bEndpointAddress: bit 7 says IN or OUT
    pub pipe: u8,
    pub reserved: [u8; 3],
    /// Transfers that may be pending at once (1..=[`MAX_ISOCH_SLOTS`])
    pub slots: u32,
    /// IN: packets per transfer; OUT: 0 (the driver cuts each write into
    /// packets of the pipe's bytes per interval, as WinUSB does)
    pub packets: u32,
    /// IN: bytes per packet (the pipe's bytes per interval); OUT: the most
    /// bytes one write carries
    pub packet_len: u32,
}

impl Wire for IsochRegister {
    const SIZE: usize = 16;
    fn encode_into(&self, b: &mut [u8]) {
        b[0] = self.pipe;
        put(b, 1, &self.reserved);
        put(b, 4, &self.slots.to_le_bytes());
        put(b, 8, &self.packets.to_le_bytes());
        put(b, 12, &self.packet_len.to_le_bytes());
    }
    fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| IsochRegister {
            pipe: b[0],
            reserved: [b[1], b[2], b[3]],
            slots: u32_at(b, 4),
            packets: u32_at(b, 8),
            packet_len: u32_at(b, 12),
        })
    }
}
to_bytes!(IsochRegister);

/// [`ioctl::ISOCH_REGISTER`]'s answer, [`ioctl::ISOCH_UNREGISTER`]'s
/// request
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IsochStream {
    /// The driver's number for the stream (never 0)
    pub stream: u32,
    /// Bytes per isochronous packet the driver uses on the pipe
    pub packet_len: u32,
    pub reserved: [u32; 2],
}

impl Wire for IsochStream {
    const SIZE: usize = 16;
    fn encode_into(&self, b: &mut [u8]) {
        put(b, 0, &self.stream.to_le_bytes());
        put(b, 4, &self.packet_len.to_le_bytes());
        put(b, 8, &self.reserved[0].to_le_bytes());
        put(b, 12, &self.reserved[1].to_le_bytes());
    }
    fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| IsochStream {
            stream: u32_at(b, 0),
            packet_len: u32_at(b, 4),
            reserved: [u32_at(b, 8), u32_at(b, 12)],
        })
    }
}
to_bytes!(IsochStream);

/// One transfer of a registered stream
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IsochTransfer {
    pub stream: u32,
    /// 0..slots; one pending transfer per slot
    pub slot: u32,
    /// [`ISOCH_CONTINUE`]
    pub flags: u32,
    pub reserved: u32,
}

impl Wire for IsochTransfer {
    const SIZE: usize = 16;
    fn encode_into(&self, b: &mut [u8]) {
        put(b, 0, &self.stream.to_le_bytes());
        put(b, 4, &self.slot.to_le_bytes());
        put(b, 8, &self.flags.to_le_bytes());
        put(b, 12, &self.reserved.to_le_bytes());
    }
    fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| IsochTransfer {
            stream: u32_at(b, 0),
            slot: u32_at(b, 4),
            flags: u32_at(b, 8),
            reserved: u32_at(b, 12),
        })
    }
}
to_bytes!(IsochTransfer);

/// The result of one packet of an isochronous IN transfer
/// (USBD_ISO_PACKET_DESCRIPTOR's fields)
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IsochPacket {
    /// Where the packet's bytes start in the data part (`index * packet_len`)
    pub offset: u32,
    /// Bytes received
    pub length: u32,
    /// USBD_STATUS of the packet: 0 = success
    pub status: i32,
    pub reserved: u32,
}

impl Wire for IsochPacket {
    const SIZE: usize = 16;
    fn encode_into(&self, b: &mut [u8]) {
        put(b, 0, &self.offset.to_le_bytes());
        put(b, 4, &self.length.to_le_bytes());
        put(b, 8, &self.status.to_le_bytes());
        put(b, 12, &self.reserved.to_le_bytes());
    }
    fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| IsochPacket {
            offset: u32_at(b, 0),
            length: u32_at(b, 4),
            status: u32_at(b, 8) as i32,
            reserved: u32_at(b, 12),
        })
    }
}
to_bytes!(IsochPacket);

/// The data buffer of an [`ioctl::ISOCH_READ`] of `packets` packets of
/// `packet_len` bytes: the [`IsochPacket`] results, then the data part.
/// (results length, total length); None on overflow.
pub fn isoch_read_len(packets: u32, packet_len: u32) -> Option<(usize, usize)> {
    let results = (packets as usize).checked_mul(IsochPacket::SIZE)?;
    let data = (packets as usize).checked_mul(packet_len as usize)?;
    Some((results, results.checked_add(data)?))
}

/// The packets of a completed [`ioctl::ISOCH_READ`] buffer as the app's
/// stream gives them: the bytes of each packet, or its USBD status. A
/// result that points outside the data part gives an empty packet.
pub fn isoch_read_packets(buffer: &[u8], packets: u32) -> impl Iterator<Item = Result<&[u8], i32>> {
    let results_len = (packets as usize).saturating_mul(IsochPacket::SIZE).min(buffer.len());
    let (results, data) = buffer.split_at(results_len);
    results.as_chunks::<{ IsochPacket::SIZE }>().0.iter().map(move |r| {
        let p = IsochPacket::decode(r).unwrap_or_default();
        if p.status != 0 {
            return Err(p.status);
        }
        let (off, n) = (p.offset as usize, p.length as usize);
        Ok(data.get(off..off.saturating_add(n)).unwrap_or(&[]))
    })
}

/// The transfers of one kind the driver sent to the USB stack, by how they
/// ended. Requests it refused or could not send are not counted.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TransferStats {
    pub completed: u64,
    /// Every other error, a removed adapter included
    pub failed: u64,
    pub cancelled: u64,
    pub timed_out: u64,
    /// Bytes of data of the completed ones. Isochronous reads count their
    /// good packets, isochronous writes all they sent
    pub bytes: u64,
}

impl TransferStats {
    fn zip(self, o: TransferStats, f: impl Fn(u64, u64) -> u64) -> TransferStats {
        TransferStats {
            completed: f(self.completed, o.completed),
            failed: f(self.failed, o.failed),
            cancelled: f(self.cancelled, o.cancelled),
            timed_out: f(self.timed_out, o.timed_out),
            bytes: f(self.bytes, o.bytes),
        }
    }
}

impl Wire for TransferStats {
    const SIZE: usize = 40;
    fn encode_into(&self, b: &mut [u8]) {
        put(b, 0, &self.completed.to_le_bytes());
        put(b, 8, &self.failed.to_le_bytes());
        put(b, 16, &self.cancelled.to_le_bytes());
        put(b, 24, &self.timed_out.to_le_bytes());
        put(b, 32, &self.bytes.to_le_bytes());
    }
    fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| TransferStats {
            completed: u64_at(b, 0),
            failed: u64_at(b, 8),
            cancelled: u64_at(b, 16),
            timed_out: u64_at(b, 24),
            bytes: u64_at(b, 32),
        })
    }
}
to_bytes!(TransferStats);

/// [`ioctl::GET_STATS`]: what the driver counted since it took the adapter
/// (its device object was made), over every open. Each counter is read on
/// its own, so with transfers running they are not of one instant. A later
/// minor version may give a reserved field a meaning; until then it is 0.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DriverStats {
    /// Times the device was opened
    pub opens: u64,
    /// Power-ups (the start is the first) and power-downs of the adapter
    pub d0_entries: u64,
    pub d0_exits: u64,
    /// Packets with an error, in transfers that were not cancelled
    pub isoch_in_packets_failed: u64,
    pub isoch_out_packets_failed: u64,
    /// Reads that succeeded without one good packet
    pub isoch_reads_lost: u64,
    /// Isochronous transfers that did not start in the frame right after
    /// the stream's previous one
    pub isoch_gaps: u64,
    /// The longest the driver took over a completed transfer, from the USB
    /// stack's call to completing the request (100 ns units). Only since
    /// the previous GET_STATS, which sets it back to 0.
    pub completion_max: u64,
    pub reserved: [u64; 8],
    /// Both directions
    pub control: TransferStats,
    /// Bulk and interrupt pipes
    pub pipe_in: TransferStats,
    pub pipe_out: TransferStats,
    pub isoch_in: TransferStats,
    pub isoch_out: TransferStats,
    pub reserved2: [u64; 7],
}

impl DriverStats {
    fn zip(self, o: DriverStats, f: impl Fn(u64, u64) -> u64 + Copy) -> DriverStats {
        DriverStats {
            opens: f(self.opens, o.opens),
            d0_entries: f(self.d0_entries, o.d0_entries),
            d0_exits: f(self.d0_exits, o.d0_exits),
            isoch_in_packets_failed: f(self.isoch_in_packets_failed, o.isoch_in_packets_failed),
            isoch_out_packets_failed: f(self.isoch_out_packets_failed, o.isoch_out_packets_failed),
            isoch_reads_lost: f(self.isoch_reads_lost, o.isoch_reads_lost),
            isoch_gaps: f(self.isoch_gaps, o.isoch_gaps),
            completion_max: self.completion_max,
            reserved: [0; 8],
            control: self.control.zip(o.control, f),
            pipe_in: self.pipe_in.zip(o.pipe_in, f),
            pipe_out: self.pipe_out.zip(o.pipe_out, f),
            isoch_in: self.isoch_in.zip(o.isoch_in, f),
            isoch_out: self.isoch_out.zip(o.isoch_out, f),
            reserved2: [0; 7],
        }
    }

    /// What was counted from `earlier` to this answer. The longest
    /// completion is this answer's.
    pub fn since(self, earlier: &DriverStats) -> DriverStats {
        self.zip(*earlier, u64::saturating_sub)
    }

    /// Two spans together
    pub fn plus(self, other: &DriverStats) -> DriverStats {
        let completion_max = self.completion_max.max(other.completion_max);
        DriverStats { completion_max, ..self.zip(*other, u64::saturating_add) }
    }
}

/// Where [`DriverStats::control`] and the kinds after it start
const STATS_KINDS_AT: usize = 128;

impl Wire for DriverStats {
    const SIZE: usize = 384;
    fn encode_into(&self, b: &mut [u8]) {
        let head = [
            self.opens,
            self.d0_entries,
            self.d0_exits,
            self.isoch_in_packets_failed,
            self.isoch_out_packets_failed,
            self.isoch_reads_lost,
            self.isoch_gaps,
            self.completion_max,
        ];
        for (i, v) in head.iter().chain(&self.reserved).enumerate() {
            put(b, i * 8, &v.to_le_bytes());
        }
        let kinds = [self.control, self.pipe_in, self.pipe_out, self.isoch_in, self.isoch_out];
        for (i, k) in kinds.iter().enumerate() {
            k.encode_into(&mut b[STATS_KINDS_AT + i * TransferStats::SIZE..]);
        }
        for (i, v) in self.reserved2.iter().enumerate() {
            put(b, STATS_KINDS_AT + kinds.len() * TransferStats::SIZE + i * 8, &v.to_le_bytes());
        }
    }
    fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != Self::SIZE {
            return None;
        }
        let kind = |i: usize| {
            let at = STATS_KINDS_AT + i * TransferStats::SIZE;
            TransferStats::decode(&b[at..at + TransferStats::SIZE])
        };
        Some(DriverStats {
            opens: u64_at(b, 0),
            d0_entries: u64_at(b, 8),
            d0_exits: u64_at(b, 16),
            isoch_in_packets_failed: u64_at(b, 24),
            isoch_out_packets_failed: u64_at(b, 32),
            isoch_reads_lost: u64_at(b, 40),
            isoch_gaps: u64_at(b, 48),
            completion_max: u64_at(b, 56),
            reserved: core::array::from_fn(|i| u64_at(b, 64 + i * 8)),
            control: kind(0)?,
            pipe_in: kind(1)?,
            pipe_out: kind(2)?,
            isoch_in: kind(3)?,
            isoch_out: kind(4)?,
            reserved2: core::array::from_fn(|i| u64_at(b, 328 + i * 8)),
        })
    }
}
to_bytes!(DriverStats);

/// The NTSTATUS values the driver completes requests with, and the Win32
/// code each becomes in the app (RtlNtStatusToDosError, checked on
/// Windows 11)
pub mod status {
    pub const SUCCESS: u32 = 0;
    /// A stalled endpoint (USBD_STATUS_STALL_PID, ENDPOINT_HALTED): 31,
    /// ERROR_GEN_FAILURE, which WinUSB gives for a stall too
    pub const UNSUCCESSFUL: u32 = 0xC000_0001;
    /// Cancelled (CancelIoEx, ABORT_PIPE, release, close): 995
    pub const CANCELLED: u32 = 0xC000_0120;
    /// A control transfer or timed transfer ran out of time: 121
    pub const IO_TIMEOUT: u32 = 0xC000_00B5;
    /// The adapter is gone (surprise removal, D0 exit): 1167
    pub const DEVICE_NOT_CONNECTED: u32 = 0xC000_009D;
    /// A request that breaks the rules of [`crate::check`]: 87
    pub const INVALID_PARAMETER: u32 = 0xC000_000D;
    /// An IOCTL the driver does not know: 1
    pub const INVALID_DEVICE_REQUEST: u32 = 0xC000_0010;
    /// The output buffer is too small: 122
    pub const BUFFER_TOO_SMALL: u32 = 0xC000_0023;
    /// The slot or interface is busy (a transfer pending in that slot,
    /// an alternate setting change racing a transfer, a second stream on
    /// one pipe): 170, ERROR_BUSY
    pub const DEVICE_BUSY: u32 = 0x8000_0011;
    /// Another USB error (CRC, babble, an isochronous write without one
    /// packet sent, ...): 57, ERROR_ADAP_HDW_ERR
    pub const ADAPTER_HARDWARE_ERROR: u32 = 0xC000_00C2;
    /// No memory for the request, or [`crate::MAX_ISOCH_STREAMS`] streams
    /// registered already: 1450
    pub const INSUFFICIENT_RESOURCES: u32 = 0xC000_009A;
    /// A second open of the device: 5, which the app reads as "in use"
    pub const ACCESS_DENIED: u32 = 0xC000_0022;

    /// The Win32 codes the app sees
    pub mod win32 {
        pub const GEN_FAILURE: u32 = 31;
        pub const OPERATION_ABORTED: u32 = 995;
        pub const SEM_TIMEOUT: u32 = 121;
        pub const DEVICE_NOT_CONNECTED: u32 = 1167;
        pub const NO_SUCH_DEVICE: u32 = 433;
        pub const FILE_NOT_FOUND: u32 = 2;
        pub const INVALID_PARAMETER: u32 = 87;
        pub const INVALID_FUNCTION: u32 = 1;
        pub const INSUFFICIENT_BUFFER: u32 = 122;
        pub const BUSY: u32 = 170;
        pub const ADAP_HDW_ERR: u32 = 57;
        pub const NO_SYSTEM_RESOURCES: u32 = 1450;
        pub const ACCESS_DENIED: u32 = 5;
        pub const SHARING_VIOLATION: u32 = 32;
        pub const REQUEST_ABORTED: u32 = 1235;
        pub const TIMEOUT: u32 = 1460;
    }
}

#[cfg(test)]
mod tests {
    use core::mem::{align_of, offset_of, size_of};
    use std::collections::BTreeSet;
    use std::format;
    use std::vec::Vec;

    use super::*;

    #[test]
    fn layouts_match_the_wire_sizes() {
        assert_eq!(size_of::<VersionInfo>(), VersionInfo::SIZE);
        assert_eq!(size_of::<DeviceInfo>(), DeviceInfo::SIZE);
        assert_eq!(size_of::<ConfigRequest>(), ConfigRequest::SIZE);
        assert_eq!(size_of::<InterfaceRequest>(), InterfaceRequest::SIZE);
        assert_eq!(size_of::<PipeEntry>(), PipeEntry::SIZE);
        assert_eq!(size_of::<ControlRequest>(), ControlRequest::SIZE);
        assert_eq!(size_of::<PipeRequest>(), PipeRequest::SIZE);
        assert_eq!(size_of::<IsochRegister>(), IsochRegister::SIZE);
        assert_eq!(size_of::<IsochStream>(), IsochStream::SIZE);
        assert_eq!(size_of::<IsochTransfer>(), IsochTransfer::SIZE);
        assert_eq!(size_of::<IsochPacket>(), IsochPacket::SIZE);
        assert_eq!(size_of::<TransferStats>(), TransferStats::SIZE);
        assert_eq!(size_of::<DriverStats>(), DriverStats::SIZE);
        assert_eq!(size_of::<Guid>(), 16);
        // No structure needs more than 8-byte alignment (system buffers
        // are aligned for any of them)
        assert_eq!(align_of::<VersionInfo>(), 8);
        assert!(align_of::<IsochPacket>() <= 8);
    }

    #[test]
    fn field_offsets_match_the_encoding() {
        assert_eq!(offset_of!(VersionInfo, protocol_major), 4);
        assert_eq!(offset_of!(VersionInfo, protocol_minor), 6);
        assert_eq!(offset_of!(VersionInfo, driver_version), 8);
        assert_eq!(offset_of!(VersionInfo, capabilities), 16);
        assert_eq!(offset_of!(DeviceInfo, interfaces_left_out), 3);
        assert_eq!(offset_of!(DeviceInfo, device_descriptor), 4);
        assert_eq!(offset_of!(DeviceInfo, reserved2), 22);
        assert_eq!(offset_of!(PipeEntry, max_packet_size), 4);
        assert_eq!(offset_of!(PipeEntry, max_bytes_per_interval), 8);
        assert_eq!(offset_of!(ControlRequest, timeout_ms), 8);
        assert_eq!(offset_of!(ControlRequest, flags), 12);
        assert_eq!(offset_of!(PipeRequest, flags), 4);
        assert_eq!(offset_of!(PipeRequest, timeout_ms), 8);
        assert_eq!(offset_of!(IsochRegister, slots), 4);
        assert_eq!(offset_of!(IsochRegister, packets), 8);
        assert_eq!(offset_of!(IsochRegister, packet_len), 12);
        assert_eq!(offset_of!(IsochStream, packet_len), 4);
        assert_eq!(offset_of!(IsochTransfer, slot), 4);
        assert_eq!(offset_of!(IsochTransfer, flags), 8);
        assert_eq!(offset_of!(IsochPacket, length), 4);
        assert_eq!(offset_of!(IsochPacket, status), 8);
        assert_eq!(offset_of!(TransferStats, bytes), 32);
        assert_eq!(offset_of!(DriverStats, completion_max), 56);
        assert_eq!(offset_of!(DriverStats, reserved), 64);
        assert_eq!(offset_of!(DriverStats, control), STATS_KINDS_AT);
        assert_eq!(offset_of!(DriverStats, isoch_out), 288);
        assert_eq!(offset_of!(DriverStats, reserved2), 328);
    }

    /// Every counter another value: field `n` of the encoding is `n * step`
    fn stats(step: u64) -> DriverStats {
        let mut b = [0u8; DriverStats::SIZE];
        for (n, field) in b.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            *field = (n as u64 * step).to_le_bytes();
        }
        DriverStats::decode(&b).unwrap()
    }

    #[test]
    fn stats_fields_are_where_the_layout_says() {
        let s = stats(1);
        assert_eq!((s.opens, s.d0_exits, s.isoch_gaps, s.completion_max), (0, 2, 6, 7));
        assert_eq!((s.reserved[0], s.control.completed, s.pipe_in.completed), (8, 16, 21));
        assert_eq!((s.isoch_out.bytes, s.reserved2[0], s.reserved2[6]), (40, 41, 47));
        round_trip(s);
        round_trip(s.control);
    }

    #[test]
    fn stats_of_a_span() {
        let (a, b) = (stats(10), stats(25));
        let d = b.since(&a);
        assert_eq!((d.d0_entries, d.isoch_gaps, d.pipe_in.completed, d.isoch_out.bytes), (15, 90, 315, 600));
        // The driver sets it back at each answer: not a difference
        assert_eq!(d.completion_max, b.completion_max);
        assert_eq!((d.reserved, d.reserved2), ([0; 8], [0; 7]));
        // Counters that went back (another driver instance) give 0
        assert_eq!(a.since(&b).pipe_in, TransferStats::default());
        let sum = d.plus(&a.since(&DriverStats::default()));
        assert_eq!((sum.pipe_in, sum.d0_entries, sum.completion_max), (b.pipe_in, b.d0_entries, b.completion_max));
    }

    fn round_trip<T: Wire + PartialEq + core::fmt::Debug>(v: T) {
        let mut b = std::vec![0u8; T::SIZE];
        v.encode_into(&mut b);
        assert_eq!(T::decode(&b), Some(v));
        assert_eq!(T::decode(&b[..T::SIZE - 1]), None);
        let mut longer = b.clone();
        longer.push(0);
        assert_eq!(T::decode(&longer), None);
    }

    #[test]
    fn structures_round_trip() {
        round_trip(VersionInfo::current([1, 2, 3, 4]));
        round_trip(DeviceInfo {
            speed: 3,
            num_configurations: 1,
            interfaces_left_out: 2,
            device_descriptor: [7; 18],
            ..Default::default()
        });
        round_trip(ConfigRequest { index: 2, ..Default::default() });
        round_trip(InterfaceRequest { interface: 1, alt: 5, ..Default::default() });
        round_trip(PipeEntry {
            address: 0x83,
            kind: PIPE_ISOCHRONOUS,
            interval: 1,
            max_packet_size: 49,
            max_bytes_per_interval: 49,
            ..Default::default()
        });
        round_trip(ControlRequest { setup: [0x20, 0, 0, 0, 0, 0, 3, 0], timeout_ms: 2000, flags: CONTROL_RAW });
        round_trip(PipeRequest { pipe: 0x82, timeout_ms: 5, ..Default::default() });
        round_trip(IsochRegister { pipe: 0x83, slots: 8, packets: 3, packet_len: 17, ..Default::default() });
        round_trip(IsochStream { stream: 7, packet_len: 17, ..Default::default() });
        round_trip(IsochTransfer { stream: 7, slot: 2, flags: ISOCH_CONTINUE, ..Default::default() });
        round_trip(IsochPacket { offset: 34, length: 17, status: -1, ..Default::default() });
    }

    #[test]
    fn ioctl_codes_are_unique_and_well_formed() {
        let set: BTreeSet<u32> = ioctl::ALL.iter().copied().collect();
        assert_eq!(set.len(), ioctl::ALL.len());
        let functions: BTreeSet<u32> = ioctl::ALL.iter().map(|&c| function_of(c)).collect();
        assert_eq!(functions.len(), ioctl::ALL.len());
        for code in ioctl::ALL {
            assert_eq!(code >> 16, DEVICE_TYPE);
            // Customer function numbers have bit 11 set
            assert!(function_of(code) >= 0x800, "{code:#x}");
        }
        // Data to the device rides on IN_DIRECT, data from it on OUT_DIRECT
        for code in [ioctl::CONTROL_OUT, ioctl::WRITE_PIPE, ioctl::ISOCH_WRITE] {
            assert_eq!(method_of(code), METHOD_IN_DIRECT);
        }
        for code in [ioctl::CONTROL_IN, ioctl::READ_PIPE, ioctl::ISOCH_READ] {
            assert_eq!(method_of(code), METHOD_OUT_DIRECT);
        }
        // Only the handshake goes with any access
        for code in ioctl::ALL {
            let access = (code >> 14) & 3;
            if code == ioctl::GET_VERSION {
                assert_eq!(access, FILE_ANY_ACCESS);
            } else {
                assert_eq!(access, FILE_READ_ACCESS | FILE_WRITE_ACCESS);
            }
        }
        // winioctl.h's CTL_CODE, by hand once
        assert_eq!(ctl_code(0x22, 0x800, METHOD_BUFFERED, FILE_ANY_ACCESS), 0x0022_2000);
    }

    #[test]
    fn guid_prints_as_windows_does() {
        assert_eq!(format!("{INTERFACE_GUID}"), "{1F73149B-FB1B-4487-A8E0-65B7656E2507}");
        assert_eq!(format!("{INTERFACE_GUID}"), INTERFACE_GUID_STR);
    }

    #[test]
    fn handshake_refuses_other_versions() {
        let ok = VersionInfo::current([1, 0, 0, 0]);
        assert_eq!(ok.compatible(), Ok(()));
        let newer_minor = VersionInfo { protocol_minor: PROTOCOL_MINOR + 3, ..ok };
        assert_eq!(newer_minor.compatible(), Ok(()));
        let major = VersionInfo { protocol_major: PROTOCOL_MAJOR + 1, ..ok };
        assert_eq!(major.compatible(), Err(Mismatch::Major { driver: PROTOCOL_MAJOR + 1, app: PROTOCOL_MAJOR }));
        let lacking = VersionInfo { capabilities: CAP_CONTROL_RAW, ..ok };
        assert_eq!(lacking.compatible(), Err(Mismatch::Capabilities { missing: CAP_ISOCH }));
        let other = VersionInfo { magic: 0, ..ok };
        assert_eq!(other.compatible(), Err(Mismatch::NotOurs));
        assert!(format!("{}", Mismatch::Major { driver: 2, app: 1 }).contains("protocol 2"));
        // A 1.0 driver (before CAP_READ_TIME) is still taken: the read time
        // is optional
        let v1_0 = VersionInfo { protocol_minor: 0, capabilities: CAP_ISOCH | CAP_CONTROL_RAW | CAP_CYCLE_PORT, ..ok };
        assert_eq!(v1_0.compatible(), Ok(()));
        assert_eq!(REQUIRED_CAPABILITIES & CAP_READ_TIME, 0);
        assert_ne!(ALL_CAPABILITIES & CAP_READ_TIME, 0);
        // And a 1.1 driver (before CAP_STATS)
        let v1_1 = VersionInfo { protocol_minor: 1, capabilities: ALL_CAPABILITIES & !CAP_STATS, ..ok };
        assert_eq!(v1_1.compatible(), Ok(()));
        assert_eq!(REQUIRED_CAPABILITIES & CAP_STATS, 0);
    }

    #[test]
    fn read_time_is_the_buffers_last_eight_bytes() {
        let mut b = [0u8; 20];
        b[12..].copy_from_slice(&0x0102_0304_0506_0708u64.to_le_bytes());
        assert_eq!(read_time(&b), Some(0x0102_0304_0506_0708));
        assert_eq!(read_time(&b[..7]), None);
        assert_eq!(read_time(&[0; 8]), Some(0));
    }

    #[test]
    fn isoch_read_buffers() {
        assert_eq!(isoch_read_len(3, 17), Some((48, 48 + 51)));
        // 64-bit targets only (x64, arm64)
        assert_eq!(isoch_read_len(u32::MAX, u32::MAX), None);
        let mut buf = std::vec![0u8; 48 + 51];
        IsochPacket { offset: 0, length: 17, status: 0, reserved: 0 }.encode_into(&mut buf[0..16]);
        IsochPacket { offset: 17, length: 0, status: 0, reserved: 0 }.encode_into(&mut buf[16..32]);
        IsochPacket { offset: 34, length: 17, status: -5, reserved: 0 }.encode_into(&mut buf[32..48]);
        buf[48] = 0xAA;
        let packets: Vec<_> = isoch_read_packets(&buf, 3).collect();
        assert_eq!(packets.len(), 3);
        assert_eq!(packets[0].unwrap().len(), 17);
        assert_eq!(packets[0].unwrap()[0], 0xAA);
        assert_eq!(packets[1], Ok(&[][..]));
        assert_eq!(packets[2], Err(-5));
        // A result pointing outside the data part is empty, not a panic
        IsochPacket { offset: 1000, length: 17, status: 0, reserved: 0 }.encode_into(&mut buf[0..16]);
        assert_eq!(isoch_read_packets(&buf, 3).next(), Some(Ok(&[][..])));
    }
}
