//! The rules the driver applies to a request before it accepts it, and how
//! it divides a packet among reads. Pure functions, tested here without a
//! kernel; the lengths come from the I/O manager.

use crate::{MAX_READ, MAX_WRITE, MIN_READ, PacketHeader, Status, VersionInfo, WriteHeader, Written, ioctl, rate};

/// Why a request is refused
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    /// No such IOCTL
    Code,
    /// A length out of range
    Parameter,
    /// The output buffer cannot hold the answer
    BufferTooSmall,
}

/// Checks a request's lengths against its IOCTL
pub const fn request(code: u32, input: usize, output: usize) -> Result<(), Invalid> {
    // The shortest and the longest input, then the same of the output
    let (least, most, min, max) = match code {
        ioctl::GET_VERSION => (0, 0, VersionInfo::SIZE, usize::MAX),
        ioctl::READ => (0, 0, MIN_READ, MAX_READ),
        ioctl::GET_STATUS => (0, 0, Status::SIZE, usize::MAX),
        ioctl::SET_RATE => (size_of::<i32>(), size_of::<i32>(), 0, usize::MAX),
        ioctl::WRITE => (WriteHeader::SIZE, MAX_WRITE, Written::SIZE, usize::MAX),
        _ => return Err(Invalid::Code),
    };
    if output < min {
        Err(Invalid::BufferTooSmall)
    } else if input < least || input > most || output > max {
        Err(Invalid::Parameter)
    } else {
        Ok(())
    }
}

/// As [`request`], for the device that only tells the status
/// ([`STATUS_INTERFACE_GUID`](crate::STATUS_INTERFACE_GUID))
pub const fn status_request(code: u32, input: usize, output: usize) -> Result<(), Invalid> {
    match code {
        ioctl::GET_VERSION | ioctl::GET_STATUS => request(code, input, output),
        _ => Err(Invalid::Code),
    }
}

/// The correction in the input of [`ioctl::SET_RATE`], if it is in range
pub fn rate(input: [u8; 4]) -> Result<i32, Invalid> {
    let ppb = i32::from_le_bytes(input);
    if (-rate::MAX_PPB..=rate::MAX_PPB).contains(&ppb) { Ok(ppb) } else { Err(Invalid::Parameter) }
}

/// The header of a write and its audio, if they fit together
pub fn write(input: &[u8]) -> Result<(WriteHeader, &[u8]), Invalid> {
    let (head, audio) = input.split_first_chunk().ok_or(Invalid::Parameter)?;
    let header = WriteHeader::decode(head).ok_or(Invalid::Parameter)?;
    if audio.len().is_multiple_of(header.format.block()) { Ok((header, audio)) } else { Err(Invalid::Parameter) }
}

/// How many of `left` bytes of audio fit into a read with `output` bytes:
/// whole frames of `block` bytes. 0 if `block` is 0 or nothing fits.
pub const fn portion(output: usize, left: usize, block: usize) -> usize {
    let room = output.saturating_sub(PacketHeader::SIZE);
    let bytes = if left < room { left } else { room };
    match bytes.checked_rem(block) {
        Some(rest) => bytes - rest,
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Format;

    #[test]
    fn lengths() {
        assert_eq!(request(ioctl::GET_VERSION, 0, 24), Ok(()));
        assert_eq!(request(ioctl::GET_VERSION, 0, 23), Err(Invalid::BufferTooSmall));
        assert_eq!(request(ioctl::GET_VERSION, 1, 24), Err(Invalid::Parameter));
        assert_eq!(request(ioctl::READ, 0, MIN_READ), Ok(()));
        assert_eq!(request(ioctl::READ, 0, MAX_READ), Ok(()));
        assert_eq!(request(ioctl::READ, 0, MIN_READ - 1), Err(Invalid::BufferTooSmall));
        assert_eq!(request(ioctl::READ, 0, MAX_READ + 1), Err(Invalid::Parameter));
        assert_eq!(request(ioctl::READ, 4, MIN_READ), Err(Invalid::Parameter));
        assert_eq!(request(ioctl::GET_STATUS, 0, 96), Ok(()));
        assert_eq!(request(ioctl::GET_STATUS, 0, 95), Err(Invalid::BufferTooSmall));
        assert_eq!(request(ioctl::GET_STATUS, 1, 96), Err(Invalid::Parameter));
        assert_eq!(request(ioctl::SET_RATE, 4, 0), Ok(()));
        assert_eq!(request(ioctl::SET_RATE, 0, 0), Err(Invalid::Parameter));
        assert_eq!(request(ioctl::SET_RATE, 5, 0), Err(Invalid::Parameter));
        assert_eq!(request(ioctl::WRITE, WriteHeader::SIZE, Written::SIZE), Ok(()));
        assert_eq!(request(ioctl::WRITE, MAX_WRITE, Written::SIZE), Ok(()));
        assert_eq!(request(ioctl::WRITE, WriteHeader::SIZE - 1, Written::SIZE), Err(Invalid::Parameter));
        assert_eq!(request(ioctl::WRITE, MAX_WRITE + 1, Written::SIZE), Err(Invalid::Parameter));
        assert_eq!(request(ioctl::WRITE, MAX_WRITE, Written::SIZE - 1), Err(Invalid::BufferTooSmall));
        assert_eq!(request(ioctl::WRITE + 4, 0, MIN_READ), Err(Invalid::Code));
        assert_eq!(request(ioctl::GET_VERSION - 4, 0, MIN_READ), Err(Invalid::Code));
    }

    #[test]
    fn the_status_device_neither_reads_nor_changes_anything() {
        assert_eq!(status_request(ioctl::GET_VERSION, 0, 24), Ok(()));
        assert_eq!(status_request(ioctl::GET_STATUS, 0, 96), Ok(()));
        assert_eq!(status_request(ioctl::GET_STATUS, 0, 95), Err(Invalid::BufferTooSmall));
        assert_eq!(status_request(ioctl::READ, 0, MIN_READ), Err(Invalid::Code));
        assert_eq!(status_request(ioctl::SET_RATE, 4, 0), Err(Invalid::Code));
        assert_eq!(status_request(ioctl::WRITE, MAX_WRITE, Written::SIZE), Err(Invalid::Code));
    }

    #[test]
    fn a_write_has_whole_frames() {
        let format = Format { sample_rate: 48_000, channels: 2, container_bits: 32, valid_bits: 24 };
        let header = WriteHeader { format, target_us: 40_000 };
        let mut input = header.to_bytes().to_vec();
        assert_eq!(write(&input), Ok((header, &[][..])));
        input.extend([1; 8]);
        assert_eq!(write(&input), Ok((header, &[1; 8][..])));
        input.push(1);
        assert_eq!(write(&input), Err(Invalid::Parameter));
        assert_eq!(write(&input[..WriteHeader::SIZE - 1]), Err(Invalid::Parameter));
        assert_eq!(write(&[0; WriteHeader::SIZE]), Err(Invalid::Parameter));
    }

    #[test]
    fn a_rate_has_a_range() {
        for ppb in [0, 1, -1, rate::MAX_PPB, -rate::MAX_PPB] {
            assert_eq!(rate(ppb.to_le_bytes()), Ok(ppb));
        }
        for ppb in [rate::MAX_PPB + 1, -rate::MAX_PPB - 1, i32::MIN, i32::MAX] {
            assert_eq!(rate(ppb.to_le_bytes()), Err(Invalid::Parameter));
        }
    }

    #[test]
    fn a_packet_is_cut_at_whole_frames() {
        assert_eq!(portion(MIN_READ, 3840, 8), 3840);
        assert_eq!(portion(MIN_READ, 10_000, 8), 4096);
        // 24-bit samples without padding: 6 bytes per frame
        assert_eq!(portion(MIN_READ, 10_000, 6), 4092);
        assert_eq!(portion(MIN_READ, 100, 0), 0);
        assert_eq!(portion(10, 100, 8), 0);
        // Every accepted read takes at least one frame of any format
        assert!(portion(MIN_READ, usize::MAX, 8 * 4) > 0);
    }
}
