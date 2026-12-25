//! win-sys' `usb_isoch` types without Windows, as far as the transport uses
//! them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// An error code. The name and the numbers are Windows': [`NOT_SUPPORTED`],
/// [`DEVICE_GONE`] and what [`os_code`] gives.
pub type Win32Error = u32;

/// The link has no such transfer on this OS (the number of Windows'
/// ERROR_NOT_SUPPORTED)
pub const NOT_SUPPORTED: Win32Error = 50;

/// The device is gone (Windows' ERROR_DEVICE_NOT_CONNECTED)
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub const DEVICE_GONE: Win32Error = 1167;

/// Any other errno: 10000 more, to be no Windows code by accident (EINVAL is
/// 22, which there says that the device is gone)
#[cfg(target_os = "linux")]
pub fn os_code(errno: u32) -> Win32Error {
    errno + 10_000
}

/// Any other IOReturn as it is: they are far above Windows' codes
#[cfg(target_os = "macos")]
pub fn os_code(io_return: u32) -> Win32Error {
    io_return
}

/// A pipe of an alternate setting (win-sys' PipeInfo)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PipeInfo {
    /// Endpoint address (bit 7: IN)
    pub id: u8,
    pub isochronous: bool,
    pub max_packet_size: u16,
    /// The polling interval (frames on full speed, microframes on high
    /// speed)
    pub interval: u8,
    /// The size of one isochronous packet
    pub max_bytes_per_interval: u32,
}

/// Every event wakes every waiter, which looks at its own events again: one
/// lock for all is what lets a thread wait for several at once
static CHANGED: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

/// An event (manual or auto reset)
#[derive(Debug)]
pub struct Event {
    signalled: AtomicBool,
    manual_reset: bool,
}

impl Event {
    /// An unsignalled event; `manual_reset` false: a wait resets it
    pub fn new(manual_reset: bool) -> Result<Event, Win32Error> {
        Ok(Event { signalled: AtomicBool::new(false), manual_reset })
    }

    pub fn set(&self) {
        // Under the lock: a waiter is either before its look at the events
        // or already waiting, so the wake is not lost
        let _guard = CHANGED.0.lock().unwrap_or_else(|e| e.into_inner());
        self.signalled.store(true, Ordering::Release);
        CHANGED.1.notify_all();
    }

    /// For [`wait_any`]
    pub fn wait_handle(&self) -> WaitHandle<'_> {
        WaitHandle(self)
    }

    /// Whether it is signalled; resets an auto reset event
    fn take(&self) -> bool {
        if self.manual_reset {
            self.signalled.load(Ordering::Acquire)
        } else {
            self.signalled.swap(false, Ordering::AcqRel)
        }
    }
}

/// Something to wait for, borrowed from its owner
#[derive(Debug, Clone, Copy)]
pub struct WaitHandle<'a>(&'a Event);

/// Waits until one of `handles` is signalled: the index of the first one
/// that is, or None on timeout
pub fn wait_any(handles: &[WaitHandle<'_>], timeout: Duration) -> Option<usize> {
    let deadline = Instant::now() + timeout;
    let mut guard = CHANGED.0.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if let Some(i) = handles.iter().position(|h| h.0.take()) {
            return Some(i);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        guard = CHANGED.1.wait_timeout(guard, left).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// Isochronous packets for `ms` milliseconds of stream on an endpoint, as
/// win-sys counts them: one per 1 ms frame on full speed; on high speed one
/// per 2^(bInterval-1) microframes, in whole 1 ms frames
pub fn packets_for(high_speed: bool, interval: u8, ms: u32) -> usize {
    let ms = ms.max(1) as usize;
    if !high_speed {
        return ms;
    }
    let period = 1usize << (interval.clamp(1, 16) - 1);
    let packets = (ms * 8).div_ceil(period).max(1);
    let per_frame = (8 / period).max(1);
    packets.div_ceil(per_frame) * per_frame
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(10);
    const LONG: Duration = Duration::from_secs(10);

    #[test]
    fn a_wait_resets_only_an_auto_reset_event() {
        let (auto, manual) = (Event::new(false).unwrap(), Event::new(true).unwrap());
        let both = [auto.wait_handle(), manual.wait_handle()];
        assert_eq!(wait_any(&both, SHORT), None);
        auto.set();
        manual.set();
        // The first in the list, as WaitForMultipleObjects
        assert_eq!(wait_any(&both, SHORT), Some(0));
        assert_eq!(wait_any(&both, SHORT), Some(1));
        assert_eq!(wait_any(&both, SHORT), Some(1));
        assert_eq!(wait_any(&[], SHORT), None);
    }

    #[test]
    fn an_event_set_on_another_thread_ends_the_wait() {
        let (never, event) = (Event::new(false).unwrap(), Event::new(false).unwrap());
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(SHORT);
                event.set();
            });
            assert_eq!(wait_any(&[never.wait_handle(), event.wait_handle()], LONG), Some(1));
        });
    }

    #[cfg(windows)]
    #[test]
    fn packets_are_counted_as_win_sys_does() {
        for high_speed in [false, true] {
            for interval in 0..=20 {
                for ms in 0..=10 {
                    assert_eq!(
                        packets_for(high_speed, interval, ms),
                        win_sys::usb_isoch::packets_for(high_speed, interval, ms),
                        "high speed {high_speed}, interval {interval}, {ms} ms"
                    );
                }
            }
        }
    }
}
