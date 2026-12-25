//! The rules the driver applies to every request before it touches the
//! device. Pure functions: the driver calls them with what it read from
//! the request (lengths it got from the I/O manager, never from the
//! request's own fields), and they are tested here without a kernel.
//!
//! What the driver checks itself, against its own state: the input length
//! is exactly the structure's [`crate::Wire::SIZE`]; the interface is one
//! of the device's and claimed by this handle; a pipe belongs to a claimed
//! interface's current alternate setting and has the transfer type and
//! direction the IOCTL is for; a stream number and slot are this handle's.

use crate::{
    CONTROL_RAW, ControlRequest, DriverStats, ISOCH_CONTINUE, IsochRegister, MAX_CONFIG_DESCRIPTOR, MAX_CONTROL_DATA,
    MAX_CONTROL_TIMEOUT_MS, MAX_ISOCH_PACKET_LEN, MAX_ISOCH_PACKETS, MAX_ISOCH_PACKETS_FULL_SPEED,
    MAX_ISOCH_SLOT_BYTES, MAX_ISOCH_SLOTS, MAX_PIPE_TRANSFER, PIPE_READ_TIME, READ_TIME_LEN, Wire, status,
};

/// Why a request is refused
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    /// A length, count or field out of range
    Parameter,
    /// A request the driver never forwards (SET_ADDRESS, ...)
    Forbidden,
    /// The output buffer cannot hold the answer
    BufferTooSmall,
}

impl Invalid {
    /// The NTSTATUS the request is completed with
    pub const fn status(self) -> u32 {
        match self {
            Invalid::Parameter | Invalid::Forbidden => status::INVALID_PARAMETER,
            Invalid::BufferTooSmall => status::BUFFER_TOO_SMALL,
        }
    }
}

const STANDARD: u8 = 0;
const RESERVED_TYPE: u8 = 3;
const SET_ADDRESS: u8 = 5;
const SET_DESCRIPTOR: u8 = 7;
const SET_CONFIGURATION: u8 = 9;
const SET_INTERFACE: u8 = 11;
const CLEAR_FEATURE: u8 = 1;
const RECIPIENT_ENDPOINT: u8 = 2;

/// A control transfer: `ioctl_in` whether it came as CONTROL_IN, `data_len`
/// the length of its data buffer as the I/O manager gives it.
///
/// - the direction bit of bmRequestType matches the IOCTL
/// - wLength equals the data buffer's length, at most [`MAX_CONTROL_DATA`]
/// - a timeout of 1..=[`MAX_CONTROL_TIMEOUT_MS`]
/// - no unknown flag
/// - the reserved type (3) and recipients (4..=31) only with
///   [`CONTROL_RAW`]
/// - never the standard requests that change what the USB stack owns:
///   SET_ADDRESS, SET_CONFIGURATION, SET_INTERFACE (that is
///   SET_ALT_SETTING), SET_DESCRIPTOR, and CLEAR_FEATURE to an endpoint
///   (that is RESET_PIPE, which resets the host side too)
pub fn control(ioctl_in: bool, request: &ControlRequest, data_len: usize) -> Result<(), Invalid> {
    let setup = request.setup;
    let request_type = setup[0];
    let device_to_host = request_type & 0x80 != 0;
    if device_to_host != ioctl_in {
        return Err(Invalid::Parameter);
    }
    let length = request.length() as usize;
    if length != data_len || length > MAX_CONTROL_DATA {
        return Err(Invalid::Parameter);
    }
    if request.timeout_ms == 0 || request.timeout_ms > MAX_CONTROL_TIMEOUT_MS {
        return Err(Invalid::Parameter);
    }
    if request.flags & !CONTROL_RAW != 0 {
        return Err(Invalid::Parameter);
    }
    let kind = (request_type >> 5) & 3;
    let recipient = request_type & 0x1F;
    if request.flags & CONTROL_RAW == 0 && (kind == RESERVED_TYPE || recipient > 3) {
        return Err(Invalid::Parameter);
    }
    if kind == STANDARD {
        let forbidden = matches!(setup[1], SET_ADDRESS | SET_CONFIGURATION | SET_INTERFACE | SET_DESCRIPTOR)
            || (setup[1] == CLEAR_FEATURE && recipient == RECIPIENT_ENDPOINT);
        if forbidden && !device_to_host {
            return Err(Invalid::Forbidden);
        }
    }
    Ok(())
}

/// A bulk or interrupt transfer with a data buffer of `len` bytes; reads
/// need at least one byte to read into. Only reads take a flag
/// ([`PIPE_READ_TIME`], whose time comes after the bytes read). Ok: the
/// bytes the USB transfer moves at most.
pub fn pipe_transfer(read: bool, len: usize, flags: u32) -> Result<usize, Invalid> {
    if len > MAX_PIPE_TRANSFER {
        return Err(Invalid::Parameter);
    }
    let data = match flags {
        0 => len,
        PIPE_READ_TIME if read => len.checked_sub(READ_TIME_LEN).ok_or(Invalid::Parameter)?,
        _ => return Err(Invalid::Parameter),
    };
    if read && data == 0 {
        return Err(Invalid::Parameter);
    }
    Ok(data)
}

/// The output buffer of GET_CONFIG_DESCRIPTOR: room for the 9-byte header
pub fn config_buffer(len: usize) -> Result<usize, Invalid> {
    if len < 9 {
        return Err(Invalid::BufferTooSmall);
    }
    Ok(len.min(MAX_CONFIG_DESCRIPTOR))
}

/// GET_STATS: no input, and room for the whole answer (more is fine)
pub fn stats(input_len: usize, output_len: usize) -> Result<(), Invalid> {
    if input_len != 0 {
        return Err(Invalid::Parameter);
    }
    if output_len < DriverStats::SIZE {
        return Err(Invalid::BufferTooSmall);
    }
    Ok(())
}

/// Isochronous packets per 1 ms frame of a pipe: 1 on full speed, 8 /
/// 2^(interval-1) on high speed and faster (interval in microframes as the
/// descriptor's bInterval, 1..=16)
pub const fn packets_per_frame(high_speed: bool, interval: u8) -> u32 {
    if !high_speed {
        return 1;
    }
    let exp = if interval == 0 {
        0
    } else if interval > 16 {
        15
    } else {
        interval - 1
    };
    if exp >= 3 { 1 } else { 8 >> exp }
}

/// What the driver knows of the pipe a stream is for
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IsochPipe {
    pub is_in: bool,
    /// The pipe's bytes per service interval
    pub bytes_per_interval: u32,
    pub high_speed: bool,
    /// bInterval
    pub interval: u8,
}

/// ISOCH_REGISTER: `pipe` is the endpoint `request.pipe` names, found
/// isochronous in a claimed interface's current setting (the driver's own
/// lookup). Ok: the bytes per packet the stream uses.
pub fn isoch_register(request: &IsochRegister, pipe: &IsochPipe) -> Result<u32, Invalid> {
    if (request.pipe & 0x80 != 0) != pipe.is_in || request.reserved != [0; 3] {
        return Err(Invalid::Parameter);
    }
    if request.slots == 0 || request.slots > MAX_ISOCH_SLOTS {
        return Err(Invalid::Parameter);
    }
    let bpi = pipe.bytes_per_interval;
    if bpi == 0 || bpi > MAX_ISOCH_PACKET_LEN {
        return Err(Invalid::Parameter);
    }
    let max_packets = if pipe.high_speed { MAX_ISOCH_PACKETS } else { MAX_ISOCH_PACKETS_FULL_SPEED };
    if pipe.is_in {
        // Each packet's room holds what the endpoint may send in one interval
        let (packets, len) = (request.packets, request.packet_len);
        if packets == 0 || packets > max_packets || packets % packets_per_frame(pipe.high_speed, pipe.interval) != 0 {
            return Err(Invalid::Parameter);
        }
        if len < bpi || len > MAX_ISOCH_PACKET_LEN {
            return Err(Invalid::Parameter);
        }
        if packets.checked_mul(len).is_none_or(|b| b > MAX_ISOCH_SLOT_BYTES) {
            return Err(Invalid::Parameter);
        }
        Ok(len)
    } else {
        let slot_len = request.packet_len;
        if request.packets != 0 || slot_len == 0 || slot_len > MAX_ISOCH_SLOT_BYTES {
            return Err(Invalid::Parameter);
        }
        match isoch_out_packets(slot_len, pipe) {
            Some(n) if n <= max_packets => Ok(bpi),
            _ => Err(Invalid::Parameter),
        }
    }
}

/// The packets an isochronous write of `len` bytes goes out in: one per
/// service interval of `bytes_per_interval` bytes, the last one shorter;
/// on high speed padded with zero-length packets to whole frames, which
/// the USB stack requires. None for an empty write.
pub fn isoch_out_packets(len: u32, pipe: &IsochPipe) -> Option<u32> {
    if len == 0 || pipe.bytes_per_interval == 0 {
        return None;
    }
    let packets = len.div_ceil(pipe.bytes_per_interval);
    let per_frame = packets_per_frame(pipe.high_speed, pipe.interval);
    Some(packets.div_ceil(per_frame) * per_frame)
}

/// ISOCH_READ / ISOCH_WRITE of a registered stream with `slots` slots:
/// the slot exists and no unknown flag is set. (A slot with a transfer
/// pending is DEVICE_BUSY, the driver's own state.)
pub fn isoch_transfer(slot: u32, slots: u32, flags: u32, reserved: u32) -> Result<(), Invalid> {
    if slot >= slots || flags & !ISOCH_CONTINUE != 0 || reserved != 0 {
        return Err(Invalid::Parameter);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(setup: [u8; 8]) -> ControlRequest {
        ControlRequest { setup, timeout_ms: 2000, flags: 0 }
    }

    #[test]
    fn hci_commands_and_get_status_pass() {
        // HCI Reset: class, device, OUT, 3 bytes
        assert_eq!(control(false, &req([0x20, 0, 0, 0, 0, 0, 3, 0]), 3), Ok(()));
        // GET_STATUS of endpoint 0x81
        assert_eq!(control(true, &req([0x82, 0, 0, 0, 0x81, 0, 2, 0]), 2), Ok(()));
        // GET_DESCRIPTOR
        assert_eq!(control(true, &req([0x80, 6, 0, 2, 0, 0, 0xFF, 0]), 255), Ok(()));
    }

    #[test]
    fn control_lengths_and_direction_must_agree() {
        assert_eq!(control(true, &req([0x20, 0, 0, 0, 0, 0, 3, 0]), 3), Err(Invalid::Parameter));
        assert_eq!(control(false, &req([0x20, 0, 0, 0, 0, 0, 3, 0]), 4), Err(Invalid::Parameter));
        let too_long = (MAX_CONTROL_DATA as u16 + 1).to_le_bytes();
        let setup = [0x40, 1, 0, 0, 0, 0, too_long[0], too_long[1]];
        assert_eq!(control(false, &req(setup), MAX_CONTROL_DATA + 1), Err(Invalid::Parameter));
        let mut no_timeout = req([0x20, 0, 0, 0, 0, 0, 0, 0]);
        no_timeout.timeout_ms = 0;
        assert_eq!(control(false, &no_timeout, 0), Err(Invalid::Parameter));
        let mut unknown_flag = req([0x20, 0, 0, 0, 0, 0, 0, 0]);
        unknown_flag.flags = 4;
        assert_eq!(control(false, &unknown_flag, 0), Err(Invalid::Parameter));
    }

    #[test]
    fn reserved_bits_need_the_raw_flag() {
        // Vendor type, reserved recipient 0x1F
        let setup = [0x5F, 0x01, 0, 0, 0, 0, 2, 0];
        assert_eq!(control(false, &req(setup), 2), Err(Invalid::Parameter));
        assert_eq!(control(false, &ControlRequest { flags: CONTROL_RAW, ..req(setup) }, 2), Ok(()));
        // Reserved type 3
        let setup = [0x60, 0x01, 0, 0, 0, 0, 0, 0];
        assert_eq!(control(false, &req(setup), 0), Err(Invalid::Parameter));
        assert_eq!(control(false, &ControlRequest { flags: CONTROL_RAW, ..req(setup) }, 0), Ok(()));
    }

    #[test]
    fn requests_the_usb_stack_owns_are_never_forwarded() {
        for request in [SET_ADDRESS, SET_CONFIGURATION, SET_INTERFACE, SET_DESCRIPTOR] {
            for raw in [0, CONTROL_RAW] {
                let r = ControlRequest { flags: raw, ..req([0x00, request, 1, 0, 0, 0, 0, 0]) };
                assert_eq!(control(false, &r, 0), Err(Invalid::Forbidden), "request {request}");
            }
        }
        // CLEAR_FEATURE(ENDPOINT_HALT) goes through RESET_PIPE
        assert_eq!(control(false, &req([0x02, 1, 0, 0, 0x81, 0, 0, 0]), 0), Err(Invalid::Forbidden));
        // CLEAR_FEATURE to the device (remote wakeup) is fine
        assert_eq!(control(false, &req([0x00, 1, 1, 0, 0, 0, 0, 0]), 0), Ok(()));
    }

    #[test]
    fn pipe_transfers() {
        assert_eq!(pipe_transfer(true, 1024, 0), Ok(1024));
        assert_eq!(pipe_transfer(true, 0, 0), Err(Invalid::Parameter));
        // A zero-length write is a real USB transfer
        assert_eq!(pipe_transfer(false, 0, 0), Ok(0));
        assert_eq!(pipe_transfer(false, MAX_PIPE_TRANSFER + 1, 0), Err(Invalid::Parameter));
        // The completion time: reads only, after at least one byte of data
        assert_eq!(pipe_transfer(false, 10, PIPE_READ_TIME), Err(Invalid::Parameter));
        assert_eq!(pipe_transfer(true, 512 + READ_TIME_LEN, PIPE_READ_TIME), Ok(512));
        assert_eq!(pipe_transfer(true, READ_TIME_LEN, PIPE_READ_TIME), Err(Invalid::Parameter));
        assert_eq!(pipe_transfer(true, 3, PIPE_READ_TIME), Err(Invalid::Parameter));
        assert_eq!(pipe_transfer(true, 1024, 2), Err(Invalid::Parameter));
        assert_eq!(pipe_transfer(true, 1024, PIPE_READ_TIME | 2), Err(Invalid::Parameter));
        assert_eq!(config_buffer(8), Err(Invalid::BufferTooSmall));
        assert_eq!(config_buffer(1 << 20), Ok(MAX_CONFIG_DESCRIPTOR));
    }

    const FULL_IN: IsochPipe = IsochPipe { is_in: true, bytes_per_interval: 17, high_speed: false, interval: 1 };
    const FULL_OUT: IsochPipe = IsochPipe { is_in: false, ..FULL_IN };

    #[test]
    fn stats_need_room_for_the_whole_answer() {
        assert_eq!(stats(0, DriverStats::SIZE), Ok(()));
        assert_eq!(stats(0, DriverStats::SIZE + 100), Ok(()));
        assert_eq!(stats(0, DriverStats::SIZE - 1), Err(Invalid::BufferTooSmall));
        assert_eq!(stats(0, 0), Err(Invalid::BufferTooSmall));
        assert_eq!(stats(4, DriverStats::SIZE), Err(Invalid::Parameter));
    }

    #[test]
    fn isoch_streams_as_the_sco_path_registers_them() {
        // 8 reads of 3 packets of 17 bytes; 20 write slots of 258 bytes
        let read = IsochRegister { pipe: 0x83, slots: 8, packets: 3, packet_len: 17, ..Default::default() };
        assert_eq!(isoch_register(&read, &FULL_IN), Ok(17));
        let write = IsochRegister { pipe: 0x03, slots: 20, packets: 0, packet_len: 258, ..Default::default() };
        assert_eq!(isoch_register(&write, &FULL_OUT), Ok(17));
        // Direction must match the pipe
        assert_eq!(isoch_register(&IsochRegister { pipe: 0x03, ..read }, &FULL_IN), Err(Invalid::Parameter));
        // A packet smaller than what the endpoint may send
        assert_eq!(isoch_register(&IsochRegister { packet_len: 9, ..read }, &FULL_IN), Err(Invalid::Parameter));
        assert_eq!(isoch_register(&IsochRegister { slots: 0, ..read }, &FULL_IN), Err(Invalid::Parameter));
        assert_eq!(isoch_register(&IsochRegister { slots: 65, ..read }, &FULL_IN), Err(Invalid::Parameter));
        assert_eq!(isoch_register(&IsochRegister { packets: 256, ..read }, &FULL_IN), Err(Invalid::Parameter));
        assert_eq!(isoch_register(&IsochRegister { packets: 1, ..write }, &FULL_OUT), Err(Invalid::Parameter));
    }

    #[test]
    fn high_speed_needs_whole_frames() {
        let hs_in = IsochPipe { high_speed: true, interval: 1, ..FULL_IN };
        let read = IsochRegister { pipe: 0x83, slots: 8, packets: 24, packet_len: 17, ..Default::default() };
        assert_eq!(isoch_register(&read, &hs_in), Ok(17));
        assert_eq!(isoch_register(&IsochRegister { packets: 20, ..read }, &hs_in), Err(Invalid::Parameter));
        // Every 4 microframes: 2 per frame
        let every4 = IsochPipe { interval: 3, ..hs_in };
        assert_eq!(packets_per_frame(true, 3), 2);
        assert_eq!(isoch_register(&IsochRegister { packets: 6, ..read }, &every4), Ok(17));
        // A 60-byte write on 17-byte intervals: 4 packets, padded to 8 on
        // high speed
        let hs_out = IsochPipe { is_in: false, ..hs_in };
        assert_eq!(isoch_out_packets(60, &FULL_OUT), Some(4));
        assert_eq!(isoch_out_packets(60, &hs_out), Some(8));
        assert_eq!(isoch_out_packets(0, &hs_out), None);
        assert_eq!(packets_per_frame(true, 0), 8);
        assert_eq!(packets_per_frame(true, 200), 1);
    }

    #[test]
    fn isoch_transfers_name_a_slot() {
        assert_eq!(isoch_transfer(7, 8, ISOCH_CONTINUE, 0), Ok(()));
        assert_eq!(isoch_transfer(8, 8, 0, 0), Err(Invalid::Parameter));
        assert_eq!(isoch_transfer(0, 8, 2, 0), Err(Invalid::Parameter));
        assert_eq!(isoch_transfer(0, 8, 0, 1), Err(Invalid::Parameter));
        assert_eq!(Invalid::Forbidden.status(), status::INVALID_PARAMETER);
    }
}
