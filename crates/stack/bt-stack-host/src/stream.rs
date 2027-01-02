//! The role `A2dpSource`: the stream to the headphones

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use bt_api::{
    A2dpSource, BusyStart, ConfigureError, ConnectFailure, ReconnectError, Reconnected, RemoteSeps, SetConfiguration,
};
use bt_stack::{BdAddr, Error, StreamConfig};
use media_queue::MediaSink;
use media_queue::media::clamp_media_payload_limit;

use crate::StackHost;
use crate::afh::REALTEK;
use crate::state::{Addr, LastStream, lock};

impl StackHost {
    /// The device the stream goes to, while its connection is up
    fn connected_to(&self) -> Option<Addr> {
        self.shared.update(|s| s.target.filter(|_| s.connected))
    }

    pub(crate) fn stream_config(&self, addr: Addr, config: &SetConfiguration) -> Option<StreamConfig> {
        // The stack numbers the local endpoints in the order of the setup
        let index = self.a2dp.source.iter().position(|e| e.tag == config.tag)?;
        let delay_reporting = self.shared.update(|s| {
            let endpoints = s.link(addr).and_then(|l| l.endpoints.as_ref());
            endpoints.is_some_and(|e| e.iter().any(|e| e.seid == config.remote_seid && e.delay_reporting))
        });
        Some(StreamConfig {
            local_seid: u8::try_from(index + 1).ok()?,
            remote_seid: config.remote_seid,
            codec_type: config.codec_type,
            info: config.info.clone(),
            delay_reporting,
        })
    }

    /// Waits until the link hops over the channels as asked for, `timeout`
    /// at most: a busy stream leaves a Realtek controller no air time to
    /// assess the channels, and AFH may then never come on. The stream starts
    /// either way; false only when the connection ended or the wait was
    /// cancelled. Not waited for: other makers' controllers, which were not
    /// tried, and a link whose central is the device, which decides on the
    /// channels then.
    fn wait_for_afh(&self, addr: Addr, timeout: Duration) -> bool {
        let controller = self.stack.controller();
        if self.afh.is_none() || controller.manufacturer != REALTEK || !controller.commands.read_afh_channel_map() {
            return true;
        }
        let central = self.shared.update(|s| {
            s.afh_in_force = false;
            s.link(addr).is_none_or(|l| l.central)
        });
        if !central {
            tracing::info!("start stream: the device is the central of the link, not waiting for AFH");
            return true;
        }
        let started = Instant::now();
        loop {
            let left = timeout.saturating_sub(started.elapsed());
            let ms = started.elapsed().as_millis();
            if left.is_zero() {
                tracing::warn!("start stream: AFH not on after {ms} ms, starting without");
                return true;
            }
            self.stack.read_channels(BdAddr(addr));
            let over = self.shared.wait_for(left.min(AFH_ASKED_EVERY), |s| {
                if !s.connected {
                    Some(AfhWait::Ended)
                } else if s.streaming {
                    Some(AfhWait::Streaming)
                } else {
                    s.afh_in_force.then_some(AfhWait::InForce)
                }
            });
            let ms = started.elapsed().as_millis();
            match over {
                _ if self.canceller.is_cancelled() => return false,
                Some(AfhWait::Ended) => return false,
                Some(AfhWait::Streaming) => {
                    tracing::info!("start stream: the device started it after {ms} ms");
                    return true;
                }
                Some(AfhWait::InForce) => {
                    tracing::info!("start stream: AFH on after {ms} ms");
                    return true;
                }
                None => {}
            }
        }
    }
}

/// An environment variable set to 0 turns a tuning off
pub(crate) fn not_turned_off(variable: &str) -> bool {
    std::env::var(variable).map_or(true, |v| v.trim() != "0")
}

/// While a start waits for AFH
const AFH_ASKED_EVERY: Duration = Duration::from_millis(250);

/// Why the wait for AFH before a stream's first start is over
enum AfhWait {
    /// The connection is gone
    Ended,
    /// The device started the stream itself
    Streaming,
    /// The link hops over the channels as asked for
    InForce,
}

impl A2dpSource for StackHost {
    fn connect(&self, addr: [u8; 6]) -> Result<RemoteSeps, ConnectFailure> {
        self.connect_once(addr)
    }

    fn connect_retrying(
        &self,
        addr: [u8; 6],
        cancelled: &dyn Fn() -> bool,
        on_retry: &mut dyn FnMut(u32, u32),
    ) -> Result<RemoteSeps, ConnectFailure> {
        self.connect_with_retries(addr, cancelled, on_retry)
    }

    fn last_connect_failure(&self) -> Option<ConnectFailure> {
        self.shared.update(|s| s.last_failure)
    }

    fn configure(&self, config: &SetConfiguration) -> Result<u16, ConfigureError> {
        let Some(addr) = self.connected_to() else {
            tracing::debug!("configure: not connected");
            return Err(ConfigureError::NotConnected);
        };
        tracing::debug!("configure: {config:?}");
        let Some(stream) = self.stream_config(addr, config) else {
            tracing::warn!("set configuration failed (no local endpoint for {})", config.label);
            return Err(ConfigureError::Refused);
        };
        // Headphones that connect by themselves often set up what they
        // played last: the stack takes that stream over if it is this one
        if let Some(theirs) = self.shared.update(|s| s.link(addr).and_then(|l| l.device_stream.clone())) {
            let same = |a: &StreamConfig, b: &StreamConfig| {
                (a.local_seid, a.remote_seid, &a.info) == (b.local_seid, b.remote_seid, &b.info)
            };
            if same(&theirs, &stream) {
                tracing::info!("the device opened the stream itself, starting {} on it", config.label);
            } else {
                tracing::info!(
                    "the device configured the stream itself (local SEID {}, {:02X?}), not as {} would be: replacing it",
                    theirs.local_seid,
                    theirs.info,
                    config.label
                );
            }
        }
        match self.stack.configure(BdAddr(addr), stream) {
            Ok(payload) => {
                let limit = self.shared.payload_limit.load(Ordering::Acquire);
                let used = u16::try_from(payload).unwrap_or(u16::MAX).min(limit);
                tracing::debug!("configure: stream established, media payload {used}");
                self.first_start.store(true, Ordering::Release);
                *lock(&self.last) = Some(LastStream { addr, config: config.clone() });
                Ok(used)
            }
            Err(Error::Cancelled | Error::Timeout | Error::Stream(bt_stack::Failure::NoAnswer)) => {
                tracing::warn!("stream configuration timed out or cancelled");
                Err(ConfigureError::NoAnswer)
            }
            Err(e) => {
                tracing::warn!("set configuration failed ({e})");
                Err(ConfigureError::Refused)
            }
        }
    }

    fn set_busy_start(&self, busy: Option<BusyStart>) {
        *lock(&self.busy_start) = busy;
    }

    /// The first one of a busy stream waits for AFH before
    fn start_stream(&self) -> bool {
        let Some(addr) = self.connected_to() else {
            tracing::debug!("start stream: not connected");
            return false;
        };
        if self.first_start.swap(false, Ordering::AcqRel) {
            let busy = *lock(&self.busy_start);
            // Measured on Realtek's; not tried on other makers' controllers
            let quiet = busy.is_some() && self.stack.controller().manufacturer == REALTEK;
            self.stack.set_quiet_scan(quiet && not_turned_off("BLUECASTER_QUIET_SCAN"));
            // Developer mode's, until it has been tried on an adapter
            let leaves = self.rtl8761bu
                && bt_api::media_tuning::leave_bad_channels()
                && busy.is_some_and(|b| b.leave_bad_channels);
            self.stack.leave_bad_channels(leaves && not_turned_off("BLUECASTER_AFH_LEARN"));
            if busy.is_some_and(|b| !self.wait_for_afh(addr, b.afh_wait)) {
                tracing::debug!("start stream: connection lost or cancelled while waiting for AFH");
                return false;
            }
            if self.is_streaming() {
                return true;
            }
        }
        match self.stack.start_stream(BdAddr(addr)) {
            Ok(()) => true,
            Err(Error::Cancelled | Error::Timeout | Error::Stream(bt_stack::Failure::NoAnswer)) => {
                tracing::warn!("stream start timed out or cancelled");
                false
            }
            Err(e) => {
                tracing::warn!("start stream failed ({e})");
                false
            }
        }
    }

    fn restart_stream(&self) -> bool {
        if !self.is_streaming() {
            tracing::debug!("restart stream: not streaming");
            return false;
        }
        if !self.suspend_idle_stream() {
            tracing::warn!("restart stream: the suspend was not answered");
            return false;
        }
        self.start_stream()
    }

    fn suspend_idle_stream(&self) -> bool {
        // One the device refuses goes on: the stack sees to that
        self.connected_to().filter(|_| self.is_streaming()).is_some_and(|a| self.stack.suspend(BdAddr(a)).is_ok())
            && self.is_connected()
            && !self.is_streaming()
    }

    fn stop_stream(&self) {
        let Some(addr) = self.connected_to().filter(|_| self.is_streaming()) else { return };
        tracing::debug!("stop stream: suspending");
        if let Err(e) = self.stack.suspend(BdAddr(addr)) {
            tracing::debug!("stop stream: {e}");
        }
        self.shared.update(|s| s.streaming = false);
    }

    /// The link stays for a stream that starts again at once
    /// ([`bt_api::Links::drop_acl_link`] ends it)
    fn disconnect(&self) {
        let Some(addr) = self.shared.update(|s| {
            s.leaving = true;
            s.target
        }) else {
            return;
        };
        self.stack.set_quiet_scan(false);
        self.stack.leave_bad_channels(false);
        self.stop_stream();
        tracing::info!("disconnecting A2DP");
        if let Err(e) = self.stack.release(BdAddr(addr)) {
            tracing::debug!("disconnecting: {e}");
        }
        self.shared.update(|s| {
            s.end_stream();
            s.lost = false;
        });
    }

    fn is_connected(&self) -> bool {
        self.shared.update(|s| s.connected)
    }

    fn is_streaming(&self) -> bool {
        self.shared.update(|s| s.streaming)
    }

    fn check_disconnected(&self) -> bool {
        self.shared.update(|s| std::mem::take(&mut s.lost))
    }

    fn remote_caps(&self) -> RemoteSeps {
        self.shared.update(|s| s.caps.clone())
    }

    fn reconnect(
        &self,
        rebuild: &dyn Fn(&RemoteSeps) -> Option<SetConfiguration>,
    ) -> Result<Reconnected, ReconnectError> {
        self.connect_again(rebuild)
    }

    fn configure_and_start(
        &self,
        remote: RemoteSeps,
        before: &SetConfiguration,
        rebuild: &dyn Fn(&RemoteSeps) -> Option<SetConfiguration>,
    ) -> Result<Reconnected, ReconnectError> {
        let Some(config) = rebuild(&remote) else {
            tracing::warn!("reconnect: the device no longer offers {}", before.label);
            self.disconnect();
            return Err(ReconnectError::CodecGone);
        };
        if config != *before {
            tracing::info!("reconnect: the device's capabilities changed: {before:?} -> {config:?}");
        }
        let Ok(mtu) = self.configure(&config) else {
            tracing::warn!("reconnect: codec configuration failed");
            self.disconnect();
            return Err(ReconnectError::Failed);
        };
        if !self.start_stream() {
            tracing::warn!("reconnect: stream start failed");
            self.disconnect();
            return Err(ReconnectError::Failed);
        }
        tracing::info!("reconnected and streaming (mtu {mtu})");
        Ok(Reconnected { remote, config, mtu })
    }

    fn set_media_payload_limit(&self, limit: u16) {
        let clamped = clamp_media_payload_limit(limit.into());
        tracing::debug!("media payload limit: {limit} (clamped {clamped})");
        self.shared.payload_limit.store(clamped, Ordering::Release);
    }

    fn take_media_sink(&self) -> Option<MediaSink> {
        self.stack.take_media_sink()
    }

    fn return_media_sink(&self, sink: MediaSink) {
        self.stack.return_media_sink(sink);
    }
}
