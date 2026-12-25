//! The rules the driver applies to a request before it accepts it, and how
//! it divides a packet among reads. Pure functions, tested here without a
//! kernel; the lengths come from the I/O manager.

use crate::{MAX_READ, MIN_READ, PacketHeader, Status, VersionInfo, ioctl};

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
    let (min, max) = match code {
        ioctl::GET_VERSION => (VersionInfo::SIZE, usize::MAX),
        ioctl::READ => (MIN_READ, MAX_READ),
        ioctl::GET_STATUS => (Status::SIZE, usize::MAX),
        _ => return Err(Invalid::Code),
    };
    if output < min {
        Err(Invalid::BufferTooSmall)
    } else if input != 0 || output > max {
        Err(Invalid::Parameter)
    } else {
        Ok(())
    }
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
        assert_eq!(request(ioctl::GET_STATUS, 0, 48), Ok(()));
        assert_eq!(request(ioctl::GET_STATUS, 0, 47), Err(Invalid::BufferTooSmall));
        assert_eq!(request(ioctl::GET_STATUS, 1, 48), Err(Invalid::Parameter));
        assert_eq!(request(ioctl::GET_STATUS + 4, 0, MIN_READ), Err(Invalid::Code));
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
