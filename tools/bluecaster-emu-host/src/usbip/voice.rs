//! The isochronous interface, as an operating system uses it: its alternate
//! setting follows the voice links, reads are kept queued while one is up,
//! and voice packets fill 3 frames of 1 ms each (Core Vol 4 Part B, 2.1.1).

use std::io;

use super::{CONTROL, IN, OUT, Pending, Requests, VOICE, set_interface};
use crate::hci::{event, h4};
use crate::wire::Reader;

/// Bytes a frame of each alternate setting that is used here, and the voice
/// data of 3 frames
const CVSD: Format = Format { alternate: 2, frame: 17, data: 48 };
const TRANSPARENT: Format = Format { alternate: 1, frame: 9, data: 24 };
/// Air mode in Synchronous Connection Complete
const AIR_MODE_TRANSPARENT: u8 = 3;
/// Reads kept queued, and the frames of each
const READS: usize = 2;
const READ_FRAMES: usize = 10;
/// The most frames of a write
const WRITE_FRAMES: usize = 3;
/// USB/IP: the place, length, moved bytes and status of a packet
pub(super) const DESCRIPTOR: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Format {
    alternate: u8,
    frame: u32,
    data: usize,
}

/// The voice link that is up. One at a time is enough for the tests
struct Link {
    handle: u16,
    format: Format,
    /// The start of a packet to the controller
    partial: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Voice {
    link: Option<Link>,
}

/// The answer to an isochronous request, after its header: `moved` is the
/// sum in the header
pub(super) fn check_packets(request: &[u32], descriptors: &[u8], moved: usize) -> io::Result<()> {
    let mut r = Reader(descriptors);
    let (mut place, mut sum) = (0, 0);
    for &length in request {
        let mut next = || r.u32_be().unwrap_or(u32::MAX);
        let (offset, asked, actual, status) = (next(), next(), next(), next());
        if (offset, asked) != (place, length) || actual > length || status != 0 {
            return Err(io::Error::other(format!(
                "a wrong isochronous packet: {offset} {asked} {actual}, status {}",
                status as i32
            )));
        }
        place += length;
        sum += actual as usize;
    }
    if sum != moved {
        return Err(io::Error::other(format!("isochronous packets of {sum} bytes, but {moved} in all")));
    }
    Ok(())
}

impl Requests {
    /// Follows the voice links, before the host hears of the event
    pub(super) fn on_event(&mut self, packet: &[u8]) -> io::Result<()> {
        let Some((&[kind, code, _, status], body)) = packet.split_first_chunk() else { return Ok(()) };
        let mut r = Reader(body);
        if kind != h4::EVENT || status != 0 {
            return Ok(());
        }
        let Some(handle) = r.handle() else { return Ok(()) };
        match code {
            event::SYNCHRONOUS_CONNECTION_COMPLETE if self.voice.link.is_none() => {
                let format = if packet.get(19) == Some(&AIR_MODE_TRANSPARENT) { TRANSPARENT } else { CVSD };
                self.voice.link = Some(Link { handle, format, partial: Vec::new() });
                self.set_interface(format.alternate)?;
                (0..READS).try_for_each(|_| self.read_voice())
            }
            event::DISCONNECTION_COMPLETE if self.voice.link.as_ref().is_some_and(|l| l.handle == handle) => {
                self.voice.link = None;
                let queued: Vec<u32> =
                    self.pending.iter().filter(|(_, p)| p.endpoint == VOICE).map(|(sequence, _)| *sequence).collect();
                queued.into_iter().try_for_each(|sequence| self.unlink(sequence))?;
                self.set_interface(0)
            }
            _ => Ok(()),
        }
    }

    fn set_interface(&mut self, alternate: u8) -> io::Result<()> {
        let sequence = self.submit(OUT, CONTROL, 0, set_interface(alternate), &[], &[])?;
        self.pending.insert(sequence, Pending { endpoint: CONTROL, direction: OUT, packets: Vec::new() });
        Ok(())
    }

    /// Queues a read, if the voice link is still up
    pub(super) fn read_voice(&mut self) -> io::Result<()> {
        let Some(frame) = self.voice.link.as_ref().map(|l| l.format.frame) else { return Ok(()) };
        self.isochronous(IN, vec![frame; READ_FRAMES], &[])
    }

    /// Voice data of the host, in packets of any length
    pub(super) fn write_voice(&mut self, body: &[u8]) -> io::Result<()> {
        let mut r = Reader(body);
        let (Some(handle), Some(link)) = (r.handle(), self.voice.link.as_mut()) else { return Ok(()) };
        if link.handle != handle {
            return Ok(());
        }
        link.partial.extend_from_slice(body.get(3..).unwrap_or_default());
        let Format { frame, data, .. } = link.format;
        while let Some(link) = self.voice.link.as_mut().filter(|l| l.partial.len() >= data) {
            let rest = link.partial.split_off(data);
            let voice = std::mem::replace(&mut link.partial, rest);
            let packet = [&handle.to_le_bytes()[..], &[data as u8], &voice].concat();
            self.isochronous(OUT, vec![frame; WRITE_FRAMES], &packet)?;
        }
        Ok(())
    }

    fn isochronous(&mut self, direction: u32, packets: Vec<u32>, data: &[u8]) -> io::Result<()> {
        let sequence = self.submit(direction, VOICE, packets.iter().sum(), [0; 8], &packets, data)?;
        self.pending.insert(sequence, Pending { endpoint: VOICE, direction, packets });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
