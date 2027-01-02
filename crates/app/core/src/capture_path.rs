//! What the sessions add to [`audio_capture::path`]: the test signal and
//! the developer overrides ([`Overrides`]), and the encode threads as its
//! far end ([`encode`]).

use audio_capture::path::{Encode, PathHost};
use audio_capture::{CaptureOptions, Format, Sink, Source};
use pipeline::CaptureInput;
use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::stream::SourceRequest;

pub(crate) use audio_capture::path::CapturePath;

/// A service's change of source that its session has not taken yet. A session
/// that reconnects takes one only once it streams again, and has opened its
/// source by then: [`PendingSource::current`] gives it the new one.
#[derive(Default)]
pub(crate) struct PendingSource(Mutex<Option<Change>>);

struct Change {
    /// The source the session holds
    held: SourceRequest,
    /// The one to capture instead
    to: SourceRequest,
    /// The one a capture opened in place of `held` meanwhile
    opened: Option<SourceRequest>,
}

impl PendingSource {
    fn lock(&self) -> MutexGuard<'_, Option<Change>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The session is to capture `to` in place of `from`. After an earlier
    /// change that it has not taken either, it still holds that one's `from`.
    pub(crate) fn change(&self, from: SourceRequest, to: SourceRequest) {
        let mut pending = self.lock();
        let (held, opened) = pending.take().map_or((from, None), |c| (c.held, c.opened));
        *pending = Some(Change { held, to, opened });
    }

    /// What a session that holds `source` is to open now
    pub(crate) fn current(&self, source: &SourceRequest) -> SourceRequest {
        match &mut *self.lock() {
            Some(c) if c.held == *source => {
                if c.to != *source {
                    tracing::info!("audio source: {source} -> {} (changed before the capture started)", c.to);
                }
                c.opened = Some(c.to.clone());
                c.to.clone()
            }
            _ => source.clone(),
        }
    }

    /// The session takes the change. When it went there and back, and a
    /// capture was opened in between, that one comes first and the way back
    /// with the next call: the session would take "back to what I hold" for no
    /// change and stay on the other one.
    pub(crate) fn take(&self) -> Option<SourceRequest> {
        let mut pending = self.lock();
        let c = pending.take()?;
        match c.opened {
            Some(opened) if c.to == c.held && opened != c.to => {
                *pending = Some(Change { held: opened.clone(), to: c.to, opened: None });
                Some(opened)
            }
            _ => Some(c.to),
        }
    }

    /// `source` could not be opened: a change to it is not tried again, one to
    /// another source that came since stays
    pub(crate) fn failed(&self, source: &SourceRequest) {
        let mut pending = self.lock();
        match pending.as_mut() {
            Some(c) if c.to == *source => *pending = None,
            Some(c) => c.opened = None,
            None => {}
        }
    }

    /// Nothing is pending any more: another session starts
    pub(crate) fn clear(&self) {
        *self.lock() = None;
    }
}

thread_local! {
    /// The pending change of the service whose session runs on this thread:
    /// [`CapturePath::start`] is called without the service
    static SESSION: RefCell<Option<Arc<PendingSource>>> = const { RefCell::new(None) };
}

/// This thread runs a session of the service with this pending change
pub(crate) fn session_thread(pending: Arc<PendingSource>) {
    SESSION.with(|s| *s.borrow_mut() = Some(pending));
}

/// The chosen test signal and the developer overrides in force
pub(crate) struct Overrides;

impl PathHost for Overrides {
    fn tone(&self) -> Source {
        crate::measure::tone_source()
    }

    fn current(&self, source: &SourceRequest) -> SourceRequest {
        SESSION.with(|s| s.borrow().as_ref().map_or_else(|| source.clone(), |p| p.current(source)))
    }

    fn options(&self, rate: u32, fill_silence: bool) -> CaptureOptions {
        CaptureOptions {
            preferred_rate: Some(rate),
            fill_silence,
            raw: false,
            silence_behind: codec::dev::overrides().silence_behind,
            low_latency: codec::dev::overrides().low_latency_capture,
        }
    }
}

/// The capture's end of the encode thread's ring
struct InputSink(CaptureInput);

impl Sink for InputSink {
    fn audio(&mut self, data: &[u8], _frames: usize, _format: Format) {
        self.0.push(data);
    }

    fn silence(&mut self, frames: usize, _format: Format) {
        self.0.push_silence(frames);
    }

    fn discontinuity(&mut self, lost_frames: Option<u64>) {
        self.0.discontinuity(lost_frames);
    }
}

/// An encode thread, its input and how it ends, for [`CapturePath::start`]
pub(crate) fn encode<P>((thread, input): (P, CaptureInput), stop: fn(P)) -> Encode<P> {
    Encode { thread, input: Box::new(InputSink(input)), stop }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str) -> SourceRequest {
        SourceRequest::OutputDevice { id: id.into(), name: "Cable".into(), auto_switch: false }
    }

    #[test]
    fn a_capture_opens_the_source_changed_to_until_the_session_takes_it() {
        let pending = Arc::new(PendingSource::default());
        pending.change(device("{old}"), device("{new}"));
        assert_eq!(Overrides.current(&device("{old}")), device("{old}"), "no session on this thread");
        session_thread(pending.clone());
        assert_eq!(Overrides.current(&device("{old}")), device("{new}"));
        assert_eq!(Overrides.current(&SourceRequest::SystemLoopback), SourceRequest::SystemLoopback);
        // Changed again before the session took it: it still holds the first
        pending.change(device("{new}"), device("{third}"));
        assert_eq!(Overrides.current(&device("{old}")), device("{third}"));
        assert_eq!(pending.take(), Some(device("{third}")));
        assert_eq!(pending.take(), None);
        assert_eq!(Overrides.current(&device("{old}")), device("{old}"));
    }

    #[test]
    fn a_source_that_fails_leaves_a_later_change() {
        let pending = PendingSource::default();
        pending.change(device("{old}"), device("{new}"));
        let opened = pending.current(&device("{old}"));
        pending.change(device("{new}"), device("{third}"));
        pending.failed(&opened);
        assert_eq!(pending.take(), Some(device("{third}")));
        pending.change(device("{old}"), device("{new}"));
        let opened = pending.current(&device("{old}"));
        pending.failed(&opened);
        assert_eq!(pending.take(), None);
    }

    /// The masker takes what stands in [`crate::diag::quoted`]'s quotes for
    /// a name; audio-capture writes them itself
    #[test]
    fn a_sources_device_name_is_quoted_as_the_masker_expects() {
        let device = SourceRequest::OutputDevice { id: "{x}".into(), name: "Desk".into(), auto_switch: false };
        assert_eq!(device.to_string(), format!("output device {}", crate::diag::quoted("Desk")));
    }
}
