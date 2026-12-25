//! A pair of LE Read ISO TX Sync commands for the two CIS of a CIG.
//! Read only in an alignment window, after the audio has had the buffer.

use super::{HCI_EVENT_COMMAND_COMPLETE, HCI_EVENT_COMMAND_STATUS, IsoOut};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sample {
    handle: u16,
    seq: u16,
    stamp: u32,
    offset: u32,
}

/// Core Vol 4 Part E, LE Read ISO TX Sync (0x2061). A refusal may
/// carry only a status, without any of the other return parameters.
pub(super) fn parse(packet: &[u8]) -> Option<Result<Sample, u8>> {
    match packet {
        [HCI_EVENT_COMMAND_STATUS, 4, status, _, 0x61, 0x20] if *status != 0 => Some(Err(*status)),
        [HCI_EVENT_COMMAND_COMPLETE, len, _, 0x61, 0x20, status, rest @ ..] if usize::from(*len) == rest.len() + 4 => {
            if *status != 0 {
                return Some(Err(*status));
            }
            let &[h0, h1, s0, s1, t0, t1, t2, t3, o0, o1, o2] = rest else { return None };
            Some(Ok(Sample {
                handle: u16::from_le_bytes([h0, h1]),
                seq: u16::from_le_bytes([s0, s1]),
                stamp: u32::from_le_bytes([t0, t1, t2, t3]),
                offset: u32::from_le_bytes([o0, o1, o2, 0]),
            }))
        }
        _ => None,
    }
}

/// Signed lower bound in microseconds, positive if the first CIS trails.
/// Compare the same audio interval on the controller's wrapping clock.
/// Unframed SDUs in one event share a CIG reference point. Their positions
/// within that event can account for up to one event less one frame.
fn estimate(a: Sample, b: Sample, frame_us: u32, event_us: u32) -> Option<i32> {
    if a.offset != 0 || b.offset != 0 || frame_us == 0 || event_us == 0 || !event_us.is_multiple_of(frame_us) {
        return None;
    }
    let frames = a.seq.wrapping_sub(b.seq) as i16;
    let delta = i64::from(a.stamp.wrapping_sub(b.stamp) as i32) - i64::from(frames) * i64::from(frame_us);
    if frames.unsigned_abs() > 64 || delta.abs() > 500_000 {
        return None;
    }
    let uncertainty = i64::from(event_us - frame_us);
    Some((delta - delta.clamp(-uncertainty, uncertainty)) as i32)
}

const READ_AFTER_MS: u32 = 200;
const PAIR_TIMEOUT_MS: u32 = 150;

#[derive(Default)]
pub(super) struct Reader {
    handles: [u16; 2],
    event_us: u32,
    window: Option<(u32, u16)>,
    started: Option<u32>,
    /// The CIS of the read not answered yet; no other read goes out before
    pending: Option<u16>,
    /// The window of that read is over: its reply is dropped
    stale: bool,
    late_logged: bool,
    first: Option<Sample>,
    last_stamps: Option<[u32; 2]>,
    result: Option<i32>,
    same_group: bool,
}

impl Reader {
    pub(super) fn active(&self) -> bool {
        self.window.is_some() || self.pending.is_some()
    }

    /// Both reads identified the same SDU interval in a multi-SDU event.
    /// This says nothing about its exact position within the event.
    pub(super) fn same_group(&self) -> bool {
        self.same_group
    }

    pub(super) fn new(handles: [u16; 2], event_us: u32) -> Self {
        Self { handles, event_us, ..Self::default() }
    }

    pub(super) fn begin(&mut self, now: u32, produced: u16) {
        if self.event_us != 0 && self.window.is_none() {
            self.window = Some((now, produced));
        }
    }

    pub(super) fn poll(&mut self, out: &dyn IsoOut, now: u32) {
        let Some((start, _)) = self.window else { return };
        if self.expired(now) || self.pending.is_some() || now.wrapping_sub(start) < READ_AFTER_MS {
            return;
        }
        // Leave time for both replies even in the shortest window. If the
        // buffer stays busy, skip this pair without disabling future reads.
        if self.started.is_none() && now.wrapping_sub(start) >= super::FAST_ALIGN_WINDOW_MS - PAIR_TIMEOUT_MS {
            self.take();
            return;
        }
        if !out.can_send_command() {
            return;
        }
        let handle = self.handles[usize::from(self.first.is_some())];
        let status = out.read_iso_tx_sync(handle);
        if status != 0 {
            self.disable(status);
            return;
        }
        self.started.get_or_insert(now);
        self.pending = Some(handle);
    }

    fn disable(&mut self, status: u8) {
        tracing::info!("LE Audio: ISO TX Sync unavailable (status 0x{status:02X})");
        *self = Self::default();
    }

    fn expired(&mut self, now: u32) -> bool {
        if self.started.is_some_and(|t| now.wrapping_sub(t) > PAIR_TIMEOUT_MS) {
            self.take();
            return true;
        }
        false
    }

    pub(super) fn reply(&mut self, reply: Result<Sample, u8>, now: u32, produced: u16, frame_us: u32) {
        let Some(handle) = self.pending else { return };
        let sample = match reply {
            Err(status) => return self.disable(status),
            Ok(s) if s.handle == handle => s,
            _ => return,
        };
        // Answered, however late: the next read may go out
        self.pending = None;
        if std::mem::take(&mut self.stale) || self.expired(now) {
            return;
        }
        let Some((_, start_seq)) = self.window else { return };
        if sample.seq.wrapping_sub(start_seq) >= produced.wrapping_sub(start_seq)
            || produced.wrapping_sub(sample.seq) > 64
        {
            self.take();
            return;
        }
        let Some(first) = self.first.replace(sample) else { return };
        // Even a controller returning current sequence numbers may leave
        // a time stamp at zero or repeat a cached value. Separate windows
        // must have distinct CIG reference points on both sides.
        let previous = self.last_stamps.replace([first.stamp, sample.stamp]);
        if (first.stamp == 0 && sample.stamp == 0)
            || previous.is_some_and(|[a, b]| a == first.stamp || b == sample.stamp)
        {
            self.take();
            return;
        }
        let lag = estimate(first, sample, frame_us, self.event_us);
        // Some controllers report the individual CIS anchor times. Allow
        // sub-frame spacing between them, but never a different event.
        let same_group = self.event_us > frame_us
            && lag == Some(0)
            && first.seq == sample.seq
            && (first.stamp.wrapping_sub(sample.stamp) as i32).unsigned_abs() < frame_us / 2;
        tracing::debug!(
            "LE Audio: ISO TX Sync: CIS 0x{:04X} seq {} at {} us, 0x{:04X} seq {} at {} us, event {} us, \
             signed minimum lag {lag:?} us, same sequence in grouped event {same_group}",
            first.handle,
            first.seq,
            first.stamp,
            sample.handle,
            sample.seq,
            sample.stamp,
            self.event_us
        );
        self.take();
        self.same_group = same_group;
        self.result = if self.event_us == frame_us {
            // Individual CIS anchors can differ slightly even when the
            // SDUs belong to the same interval. Use the same half-frame
            // tolerance as the completion check.
            lag.map(|us| if us.unsigned_abs() < frame_us / 2 { 0 } else { us })
        } else {
            lag.filter(|&us| us != 0)
        };
    }

    /// Never carry a reading across a window or correction. A response has
    /// no transaction ID, so do not issue a competing read: one still
    /// outstanding stays pending, and its reply is dropped when it comes.
    pub(super) fn take(&mut self) -> Option<i32> {
        if self.pending.is_some() {
            self.stale = true;
            if !std::mem::replace(&mut self.late_logged, true) {
                tracing::info!("LE Audio: ISO TX Sync reply outstanding, no further reads until it arrives");
            }
        }
        self.window = None;
        self.started = None;
        self.first = None;
        self.same_group = false;
        self.result.take()
    }
}
