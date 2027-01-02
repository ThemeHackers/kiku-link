//! A2DP stream endpoints as raw codec information: what the stack hands up
//! from a device's capability discovery, and what it takes from above to
//! register its own endpoints and to configure a stream.
//!
//! The stack knows no codec. The code above (the core, with the codec
//! crates) defines the local endpoints ([`EndpointDef`]), reads the
//! device's endpoints ([`RawSep`], [`RemoteSeps`]) and builds the
//! SET_CONFIGURATION ([`SetConfiguration`]). The bytes are the A2DP media
//! codec information elements (A2DP 4.x: SBC 4 bytes, AAC 6, vendor
//! codecs their vendor and codec ID first). A stack that parses some
//! codecs itself rebuilds these bytes before it hands them up.
//!
//! The stream itself is the role [`A2dpSource`]: the calls that connect,
//! configure and start it.
//!
//! [`CapsObserver`] is told of each endpoint as it is discovered, so the
//! log and early link requests keep their place in the discovery.

use media_queue::MediaSink;

/// A local stream endpoint to register: one per codec family (SBC XQ
/// streams on SBC's), in the order given
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointDef {
    /// The caller's own name for the endpoint, which [`SetConfiguration`]
    /// and a sink's configuration refer to
    pub tag: u16,
    /// What the endpoint is called in the log
    pub label: &'static str,
    /// AVDTP media codec type (0x00 SBC, 0x02 AAC, 0xFF vendor)
    pub codec_type: u8,
    /// The capabilities offered
    pub caps: Vec<u8>,
    /// The endpoint's initial configuration (the real one comes with
    /// SET_CONFIGURATION); empty for a sink endpoint, which takes the
    /// source's
    pub config: Vec<u8>,
}

/// One codec capability of a device's audio sink endpoint, as discovered
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSep {
    pub seid: u8,
    /// AVDTP media codec type
    pub codec_type: u8,
    /// The media codec information as the stack has it. A stack may cut
    /// it short: BTstack keeps at most 30 bytes.
    pub info: Vec<u8>,
}

/// What a device's capability discovery found
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteSeps {
    /// The codec capabilities, in the order they arrived
    pub seps: Vec<RawSep>,
    /// Audio sink endpoints found, and how many of them were in use (their
    /// codecs are missing from `seps`)
    pub audio_sinks: u8,
    pub audio_sinks_in_use: u8,
}

/// A SET_CONFIGURATION from one of the local endpoints
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetConfiguration {
    /// The local endpoint ([`EndpointDef::tag`])
    pub tag: u16,
    /// What the stream is called in the log (the codec's name)
    pub label: &'static str,
    pub remote_seid: u8,
    /// AVDTP media codec type
    pub codec_type: u8,
    /// The media codec information to configure
    pub info: Vec<u8>,
}

/// What the code above makes of one discovered endpoint
/// ([`CapsObserver::sep`])
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SepHint {
    /// The stream may need the piconet clock: read it before the stream is
    /// set up
    pub wants_link_clock: bool,
    /// An info line for the log, written where the endpoint arrived
    pub log: Option<String>,
}

/// Told of the stream's capability discovery while it runs. Called on the
/// stack's thread: keep it short, and never wait in it.
pub trait CapsObserver: Send + Sync {
    /// A device's endpoint just arrived
    fn sep(&self, sep: &RawSep) -> SepHint;
    /// The discovery is complete: what the log line lists of it
    fn summary(&self, seps: &RemoteSeps) -> String;
    /// A further headphone's discovery is complete: what its log line says
    fn output_summary(&self, seps: &RemoteSeps) -> String;
}

/// A [`CapsObserver`] that makes nothing of the endpoints
#[derive(Debug, Clone, Copy, Default)]
pub struct NoObserver;

impl CapsObserver for NoObserver {
    fn sep(&self, _sep: &RawSep) -> SepHint {
        SepHint::default()
    }

    fn summary(&self, _seps: &RemoteSeps) -> String {
        String::new()
    }

    fn output_summary(&self, _seps: &RemoteSeps) -> String {
        String::new()
    }
}

/// What the stack's A2DP side takes from above when it starts
#[derive(Clone)]
pub struct A2dpSetup {
    /// The source endpoints, in slot order (at most 12)
    pub source: Vec<EndpointDef>,
    /// The A2DP sink tool's endpoints (developer mode), in slot order
    pub sink: Vec<EndpointDef>,
    pub observer: std::sync::Arc<dyn CapsObserver>,
}

impl Default for A2dpSetup {
    /// No endpoints: the stack offers no A2DP stream
    fn default() -> A2dpSetup {
        A2dpSetup { source: Vec::new(), sink: Vec::new(), observer: std::sync::Arc::new(NoObserver) }
    }
}

impl std::fmt::Debug for A2dpSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("A2dpSetup").field("source", &self.source).field("sink", &self.sink).finish_non_exhaustive()
    }
}

/// How a connection attempt failed
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectFailure {
    /// Page timeout: the device did not answer
    NoAnswer,
    /// Link up, then no answer on it (L2CAP RTX / connection timeout)
    LinkLost,
    /// Link up, then ended by the device itself (turning off, not accepting)
    Refused,
    /// Authentication / security refused, e.g. a stale link key
    AuthFailed,
    /// The device was connecting to us at that moment: the controller
    /// refused our own page (ACL Connection Already Exists)
    Crossed,
    /// The adapter or the stack stopped working: only a new stack helps
    Stalled,
    /// Cancelled by the user
    Cancelled,
    /// Anything else, e.g. no A2DP service
    Other,
}

/// Why [`A2dpSource::configure`] failed
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigureError {
    NotConnected,
    /// The stack or the device refused the configuration
    Refused,
    /// No answer in time, or cancelled
    NoAnswer,
}

/// A stream set up again by [`A2dpSource::reconnect`]
#[derive(Debug, Clone)]
pub struct Reconnected {
    /// The device's capabilities as it lists them now
    pub remote: RemoteSeps,
    /// The configuration built from them
    pub config: SetConfiguration,
    /// Media payload size of the new stream (RTP header excluded)
    pub mtu: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconnectError {
    /// Not connected, configured or started (worth another attempt)
    Failed,
    /// The device no longer offers a stream like the one before
    CodecGone,
}

/// What a stream that takes much of the radio time wants of the link before
/// its first Start ([`A2dpSource::set_busy_start`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BusyStart {
    /// The longest wait for adaptive frequency hopping (AFH)
    pub afh_wait: std::time::Duration,
    /// Leave out channels that lose packets for as long as the stream has the
    /// link. So far only on an RTL8761BU, and with KikuLink's
    /// own stack only in developer mode.
    pub leave_bad_channels: bool,
}

/// The A2DP stream to the headphones: the connection and its capability
/// discovery, SET_CONFIGURATION, Start and Suspend, and the queue the encoded
/// media goes to. One stream at a time; [`crate::Outputs`] are the further
/// headphones. The calls block until the outcome or a timeout.
pub trait A2dpSource: Send + Sync {
    /// Connects A2DP signaling to `addr` and discovers its codecs
    fn connect(&self, addr: [u8; 6]) -> Result<RemoteSeps, ConnectFailure>;

    /// Background auto-connect page with a shorter timeout and cancellation hook.
    fn page_device(&self, addr: [u8; 6], _cancelled: &dyn Fn() -> bool) -> Result<RemoteSeps, ConnectFailure> {
        self.connect(addr)
    }

    /// [`A2dpSource::connect`], tried again after a transient failure (no
    /// answer, link lost) a few times: a link can fail right after it came up
    /// and work on the next attempt. After an authentication failure (a stale
    /// link key) the key is dropped and pairing tried once more; when that
    /// pairing fails too, the key is stored again. One that collided with the
    /// device's own is tried once more with the key kept. `on_retry` is told
    /// which attempt of how many starts.
    fn connect_retrying(
        &self,
        addr: [u8; 6],
        cancelled: &dyn Fn() -> bool,
        on_retry: &mut dyn FnMut(u32, u32),
    ) -> Result<RemoteSeps, ConnectFailure>;

    /// How the last connection attempt failed; None when it did not
    fn last_connect_failure(&self) -> Option<ConnectFailure>;

    /// SET_CONFIGURATION and wait for the stream. Returns the media payload
    /// size to encode for.
    fn configure(&self, config: &SetConfiguration) -> Result<u16, ConfigureError>;

    /// How the streams set up from now on start, reconnects included: with
    /// `busy`, the first Start after a SET_CONFIGURATION waits for what it
    /// asks for. None: at once. A stack that cannot tell starts at once.
    fn set_busy_start(&self, _busy: Option<BusyStart>) {}

    /// AVDTP Start; waits until it is acknowledged
    fn start_stream(&self) -> bool;

    /// AVDTP Suspend, then AVDTP Start once the Suspend is answered: the
    /// headphones start their buffer from scratch. False if either step
    /// failed.
    fn restart_stream(&self) -> bool;

    /// Suspends only a playing stream and waits for the answer; when the
    /// device refuses, media goes on being sent
    fn suspend_idle_stream(&self) -> bool;

    /// AVDTP Suspend
    fn stop_stream(&self);

    /// Suspends the stream and ends the A2DP connection, also one still being
    /// set up
    fn disconnect(&self);

    /// The A2DP connection is up
    fn is_connected(&self) -> bool;

    /// The stream is started
    fn is_streaming(&self) -> bool;

    /// True once per lost connection
    fn check_disconnected(&self) -> bool;

    /// What the last capability discovery found
    fn remote_caps(&self) -> RemoteSeps;

    /// Connects again to the last device and starts the stream. The
    /// configuration is built anew from the capabilities the device lists
    /// now by `rebuild` (its SEIDs or codec settings may have changed, as v1
    /// read them afresh); None from it: the device no longer offers the
    /// stream.
    fn reconnect(
        &self,
        rebuild: &dyn Fn(&RemoteSeps) -> Option<SetConfiguration>,
    ) -> Result<Reconnected, ReconnectError>;

    /// The stream of a connection just (re)established, with a configuration
    /// built from the capabilities it reported: what [`A2dpSource::reconnect`]
    /// does after connecting, for a caller that connected with
    /// [`A2dpSource::connect`] (a new stack)
    fn configure_and_start(
        &self,
        remote: RemoteSeps,
        before: &SetConfiguration,
        rebuild: &dyn Fn(&RemoteSeps) -> Option<SetConfiguration>,
    ) -> Result<Reconnected, ReconnectError>;

    /// Upper limit of the media payload (clamped to the valid range); applies
    /// to streams established afterwards
    fn set_media_payload_limit(&self, limit: u16);

    /// The media queue's producer end, for the encode thread; give it back
    /// with [`A2dpSource::return_media_sink`] when the stream ends
    fn take_media_sink(&self) -> Option<MediaSink>;

    /// Gives [`A2dpSource::take_media_sink`]'s end back for the next stream
    fn return_media_sink(&self, sink: MediaSink);
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A host with no stack behind it: headphones with one SBC endpoint
    /// that answer the second page
    struct Fake {
        attempts: Mutex<u32>,
        streaming: Mutex<bool>,
        failure: Mutex<Option<ConnectFailure>>,
        media: Mutex<Option<MediaSink>>,
    }

    impl A2dpSource for Fake {
        fn connect(&self, _: [u8; 6]) -> Result<RemoteSeps, ConnectFailure> {
            let mut attempts = self.attempts.lock().unwrap();
            *attempts += 1;
            let r = if *attempts < 2 { Err(ConnectFailure::NoAnswer) } else { Ok(self.remote_caps()) };
            *self.failure.lock().unwrap() = r.as_ref().err().copied();
            r
        }

        fn connect_retrying(
            &self,
            addr: [u8; 6],
            cancelled: &dyn Fn() -> bool,
            on_retry: &mut dyn FnMut(u32, u32),
        ) -> Result<RemoteSeps, ConnectFailure> {
            self.connect(addr).or_else(|_| {
                if cancelled() {
                    return Err(ConnectFailure::Cancelled);
                }
                on_retry(2, 2);
                self.connect(addr)
            })
        }

        fn last_connect_failure(&self) -> Option<ConnectFailure> {
            *self.failure.lock().unwrap()
        }

        fn configure(&self, config: &SetConfiguration) -> Result<u16, ConfigureError> {
            if config.remote_seid == 1 { Ok(660) } else { Err(ConfigureError::Refused) }
        }

        fn start_stream(&self) -> bool {
            *self.streaming.lock().unwrap() = true;
            true
        }

        fn restart_stream(&self) -> bool {
            self.suspend_idle_stream() && self.start_stream()
        }

        fn suspend_idle_stream(&self) -> bool {
            std::mem::take(&mut *self.streaming.lock().unwrap())
        }

        fn stop_stream(&self) {
            *self.streaming.lock().unwrap() = false;
        }

        fn disconnect(&self) {
            self.stop_stream();
        }

        fn is_connected(&self) -> bool {
            self.last_connect_failure().is_none()
        }

        fn is_streaming(&self) -> bool {
            *self.streaming.lock().unwrap()
        }

        fn check_disconnected(&self) -> bool {
            false
        }

        fn remote_caps(&self) -> RemoteSeps {
            let sbc = RawSep { seid: 1, codec_type: 0, info: vec![0xFF, 0xFF, 2, 53] };
            RemoteSeps { seps: vec![sbc], audio_sinks: 1, audio_sinks_in_use: 0 }
        }

        fn reconnect(
            &self,
            rebuild: &dyn Fn(&RemoteSeps) -> Option<SetConfiguration>,
        ) -> Result<Reconnected, ReconnectError> {
            let remote = self.connect([1; 6]).map_err(|_| ReconnectError::Failed)?;
            let config = rebuild(&remote).ok_or(ReconnectError::CodecGone)?;
            let mtu = self.configure(&config).map_err(|_| ReconnectError::Failed)?;
            self.start_stream();
            Ok(Reconnected { remote, config, mtu })
        }

        fn configure_and_start(
            &self,
            _: RemoteSeps,
            _: &SetConfiguration,
            rebuild: &dyn Fn(&RemoteSeps) -> Option<SetConfiguration>,
        ) -> Result<Reconnected, ReconnectError> {
            self.reconnect(rebuild)
        }

        fn set_media_payload_limit(&self, _: u16) {}

        fn take_media_sink(&self) -> Option<MediaSink> {
            self.media.lock().unwrap().take()
        }

        fn return_media_sink(&self, sink: MediaSink) {
            *self.media.lock().unwrap() = Some(sink);
        }
    }

    #[test]
    fn a_stream_runs_over_a_host_without_a_stack() {
        let (media, _packets, _) = media_queue::media::queue(Arc::default(), Arc::new(|| {}));
        let fake = Fake {
            attempts: Mutex::default(),
            streaming: Mutex::default(),
            failure: Mutex::default(),
            media: Mutex::new(Some(media)),
        };
        let host: &dyn A2dpSource = &fake;
        let mut retries = Vec::new();
        let caps = host.connect_retrying([1; 6], &|| false, &mut |n, of| retries.push((n, of))).unwrap();
        assert_eq!(retries, [(2, 2)]);
        let set = |caps: &RemoteSeps| {
            let sep = caps.seps.first()?;
            let info = vec![0x21, 0x15, 2, 53];
            Some(SetConfiguration { tag: 0, label: "SBC", remote_seid: sep.seid, codec_type: sep.codec_type, info })
        };
        assert_eq!(host.configure(&set(&caps).unwrap()), Ok(660));
        assert!(host.start_stream() && host.is_streaming());
        // One producer end: the encode thread's
        let sink = host.take_media_sink().unwrap();
        assert!(host.take_media_sink().is_none());
        host.return_media_sink(sink);
        assert_eq!(host.reconnect(&|_| None).unwrap_err(), ReconnectError::CodecGone);
        assert_eq!(host.reconnect(&set).unwrap().mtu, 660);
        host.disconnect();
        assert!(!host.is_streaming());
    }
}
