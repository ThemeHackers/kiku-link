//! Reading the endpoints of one alternate setting out of a configuration
//! descriptor, for QUERY_PIPES (any setting) and the pipe table of the
//! current setting. Pure, bounds-checked: the descriptor comes from the
//! device, which the driver does not trust either.

use driver_proto::{MAX_PIPES, PIPE_BULK, PIPE_CONTROL, PipeEntry, Speed};

const INTERFACE: u8 = 4;
const ENDPOINT: u8 = 5;
const SS_ENDPOINT_COMPANION: u8 = 0x30;
const SSP_ISOCH_ENDPOINT_COMPANION: u8 = 0x31;

/// The endpoints of setting `alt` of interface `interface`, in descriptor
/// order, written into `out`. None: no such setting, a malformed
/// descriptor or more than [`MAX_PIPES`] endpoints.
pub fn pipes_of(
    config: &[u8],
    interface: u8,
    alt: u8,
    speed: Speed,
    out: &mut [PipeEntry; MAX_PIPES],
) -> Option<usize> {
    if config.len() < 9 {
        return None;
    }
    let total = (u16::from_le_bytes([config[2], config[3]]) as usize).min(config.len());
    let config = &config[..total];
    let mut found = false;
    let mut inside = false;
    let mut count = 0usize;
    let mut at = 0usize;
    while at + 2 <= config.len() {
        let len = config[at] as usize;
        if len < 2 || at + len > config.len() {
            // Malformed: stop at what was read; a setting already found
            // keeps the endpoints before the fault only if none was cut
            return if found && !inside { Some(count) } else { None };
        }
        let d = &config[at..at + len];
        match d[1] {
            INTERFACE if len >= 9 => {
                if inside {
                    // The setting ended
                    return Some(count);
                }
                inside = d[2] == interface && d[3] == alt;
                found |= inside;
            }
            ENDPOINT if inside && len >= 7 => {
                if count == MAX_PIPES {
                    return None;
                }
                let raw = u16::from_le_bytes([d[4], d[5]]);
                let kind = d[3] & 3;
                let companion = companion_bytes(config, at + len);
                out[count] = PipeEntry {
                    address: d[2],
                    kind,
                    interval: d[6],
                    reserved: 0,
                    max_packet_size: raw & 0x7FF,
                    reserved2: 0,
                    max_bytes_per_interval: bytes_per_interval(raw, kind, speed, companion),
                };
                count += 1;
            }
            _ => {}
        }
        at += len;
    }
    found.then_some(count)
}

/// wBytesPerInterval of a SuperSpeed endpoint companion right after an
/// endpoint descriptor (dwBytesPerInterval of a SuperSpeedPlus isochronous
/// companion when one follows)
fn companion_bytes(config: &[u8], at: usize) -> Option<u32> {
    let c = config.get(at..)?;
    if c.len() < 6 || c[0] < 6 || c[1] != SS_ENDPOINT_COMPANION || c[0] as usize > c.len() {
        return None;
    }
    let ss = u16::from_le_bytes([c[4], c[5]]) as u32;
    let next = &c[c[0] as usize..];
    if next.len() >= 8 && next[0] >= 8 && next[1] == SSP_ISOCH_ENDPOINT_COMPANION && next[0] as usize <= next.len() {
        return Some(u32::from_le_bytes([next[4], next[5], next[6], next[7]]));
    }
    Some(ss)
}

/// Bytes per service interval, as WINUSB_PIPE_INFORMATION_EX gives them
fn bytes_per_interval(raw_max_packet: u16, kind: u8, speed: Speed, companion: Option<u32>) -> u32 {
    let size = (raw_max_packet & 0x7FF) as u32;
    if kind == PIPE_CONTROL || kind == PIPE_BULK {
        return size;
    }
    match speed {
        Speed::Super | Speed::SuperPlus => companion.unwrap_or(size),
        Speed::High => size * (1 + ((raw_max_packet >> 11) & 3) as u32),
        _ => size,
    }
}

/// Whether the configuration has setting `alt` of interface `interface`
pub fn has_setting(config: &[u8], interface: u8, alt: u8) -> bool {
    let mut scratch = [PipeEntry::default(); MAX_PIPES];
    pipes_of(config, interface, alt, Speed::Full, &mut scratch).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Bluetooth adapter's configuration: interface 0 (interrupt IN,
    /// bulk IN / OUT), interface 1 alt 0 and alt 1 (isochronous IN / OUT)
    fn config() -> [u8; 9 + 9 + 7 * 3 + 9 + 7 * 2 + 9 + 7 * 2] {
        let mut c = [0u8; 9 + 9 + 7 * 3 + 9 + 7 * 2 + 9 + 7 * 2];
        let parts: [&[u8]; 11] = [
            &[9, 2, 0, 0, 2, 1, 0, 0xE0, 50],
            &[9, 4, 0, 0, 3, 0xE0, 1, 1, 0],
            &[7, 5, 0x81, 3, 16, 0, 1],
            &[7, 5, 0x82, 2, 0, 2, 0],
            &[7, 5, 0x02, 2, 0, 2, 0],
            &[9, 4, 1, 0, 2, 0xE0, 1, 1, 0],
            &[7, 5, 0x83, 1, 0, 0, 1],
            &[7, 5, 0x03, 1, 0, 0, 1],
            &[9, 4, 1, 1, 2, 0xE0, 1, 1, 0],
            &[7, 5, 0x83, 1, 9, 0, 1],
            &[7, 5, 0x03, 1, 9, 0, 1],
        ];
        let mut at = 0;
        for p in parts {
            c[at..at + p.len()].copy_from_slice(p);
            at += p.len();
        }
        let total = (c.len() as u16).to_le_bytes();
        c[2] = total[0];
        c[3] = total[1];
        c
    }

    #[test]
    fn finds_each_setting() {
        let c = config();
        let mut out = [PipeEntry::default(); MAX_PIPES];
        assert_eq!(pipes_of(&c, 0, 0, Speed::Full, &mut out), Some(3));
        assert_eq!(out[1].address, 0x82);
        assert_eq!(out[1].max_packet_size, 512);
        assert_eq!(pipes_of(&c, 1, 1, Speed::High, &mut out), Some(2));
        assert_eq!(out[0].max_bytes_per_interval, 9);
        assert_eq!(out[0].kind, driver_proto::PIPE_ISOCHRONOUS);
        assert_eq!(pipes_of(&c, 1, 2, Speed::Full, &mut out), None);
        assert!(has_setting(&c, 1, 0));
    }

    #[test]
    fn malformed_descriptors_do_not_panic() {
        let mut c = config();
        c[9 + 9] = 0; // an endpoint of length 0
        let mut out = [PipeEntry::default(); MAX_PIPES];
        assert_eq!(pipes_of(&c, 0, 0, Speed::Full, &mut out), None);
        assert_eq!(pipes_of(&c[..5], 0, 0, Speed::Full, &mut out), None);
    }
}
