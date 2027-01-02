//! What the stack tells, on its own thread: written into the state, passed on
//! as `HostEvent`s, and logged. The diagnostics and the UI's flow view read
//! many of these lines by their first words (`diag.rs`, `flow.rs`): the
//! wording is bt-host's and must stay.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use bt_api::{CapsObserver, ConnectFailure, HostEvent, addr_str};
use bt_config::media_flush;
use bt_stack::{
    ConnectFailure as Failed, ControllerInfo, Event, Failure, LeEvent, Note, RemoteEndpoint, SessionEvent, Step, status,
};
use media_queue::media::RTP_HEADER_SIZE;
use media_queue::stats::{LinkDetails, LinkMode};

use crate::bonds::Bonds;
use crate::hid::HidWatcher;
use crate::keys::Keys;
use crate::le::Devices;
use crate::le_audio::LePoster;
use crate::state::{Addr, Link, Shared, remote_seps};

static LOSS_EXPECTED: AtomicBool = AtomicBool::new(false);

/// The adapter may go away now (the PC is going to sleep): the end of the
/// stack is then logged as information, not as an error. Stays set, also for
/// the stacks started after, until cleared.
pub fn expect_transport_loss(expected: bool) {
    LOSS_EXPECTED.store(expected, Ordering::Release);
}

pub struct Watcher {
    shared: Arc<Shared>,
    keys: Keys,
    bonds: Bonds,
    devices: Arc<Devices>,
    /// The LE Audio thread, if there is one
    profiles: Option<LePoster>,
    /// Keyboards and mice, if they may connect
    hid: Option<HidWatcher>,
    caps: Arc<dyn CapsObserver>,
    /// The flush time the log told last
    flush_told: Cell<Option<u16>>,
}

/// What becomes of audio the controller could not deliver
fn flush_line(ms: u16, has: bool, developer_off: bool) -> String {
    match ms {
        0 if !has => "the controller cannot drop audio it could not deliver".into(),
        0 if developer_off => "controller flush off (developer mode)".into(),
        0 => "controller flush off (BLUECASTER_MEDIA_FLUSH_MS=0)".into(),
        ms => format!("the controller drops audio it could not deliver within {ms} ms"),
    }
}

impl Watcher {
    pub fn new(
        shared: Arc<Shared>,
        keys: Keys,
        bonds: Bonds,
        devices: Arc<Devices>,
        profiles: Option<LePoster>,
        hid: Option<HidWatcher>,
        caps: Arc<dyn CapsObserver>,
    ) -> Watcher {
        Watcher { shared, keys, bonds, devices, profiles, hid, caps, flush_told: Cell::new(None) }
    }

    fn on_ready(&self, info: &ControllerInfo) {
        if let Some(local) = info.addr {
            self.keys.open_for_adapter(local.0);
            self.bonds.open_for_adapter(&local.0);
        }
        tracing::info!(
            "controller: company 0x{:04X} ({}), HCI version {}, LMP subversion 0x{:04X}",
            info.manufacturer,
            bt_chips::chips::company_name(info.manufacturer).unwrap_or("unknown"),
            info.hci_version,
            info.lmp_subversion
        );
        tracing::info!(
            "controller: LE Audio isochronous channels {}",
            if info.commands.isochronous_channels() { "supported" } else { "not supported" }
        );
        self.shared.update(|s| s.controller = info.clone());
    }

    /// A link takes the flush time as it comes up, on a controller that has
    /// it: the core's send queue goes by it
    fn note_media_flush(&self) {
        let has = self.shared.update(|s| s.controller.non_flushable_packets());
        let ms = if has { media_flush::configured_media_flush_ms() } else { 0 };
        media_flush::set_media_flush_applied(ms);
        let line = flush_line(ms, has, bt_api::media_tuning::media_flush_off());
        // Each link sets it; what changed is told
        if self.flush_told.replace(Some(ms)) != Some(ms) {
            tracing::info!("A2DP media: {line}");
        }
    }

    fn on_link_up(&self, addr: Addr, by_device: bool) {
        tracing::info!(
            "HCI ACL connection established to {} (opened by {})",
            addr_str(&addr),
            if by_device { "the device" } else { "this PC" }
        );
        self.note_media_flush();
        let link = Link {
            addr,
            since: Instant::now(),
            from_device: by_device,
            by_device,
            // Whoever pages is the central, until the roles are switched
            central: !by_device,
            role_changes: 0,
            key_size: None,
            encrypted: false,
            a2dp_by_device: false,
            endpoints: None,
            device_stream: None,
            wants_clock: false,
            details: LinkDetails { mode: Some(LinkMode::Active), ..LinkDetails::default() },
            contacts_read: None,
        };
        let output = self.shared.outputs.has(addr);
        let idle = self.shared.update(|s| {
            s.links.retain(|l| l.addr != addr);
            s.links.push(link);
            if !output {
                s.came_up = Some(addr);
            }
            if s.is_target(addr) {
                s.encrypted = false;
            }
            !s.connected && !s.streaming
        });
        self.shared.publish_link();
        if by_device && idle && !output {
            self.shared.send(HostEvent::DeviceConnected(addr));
        }
    }

    fn on_link_down(&self, addr: Addr, handle: u16, reason: u8, completed: u64) {
        tracing::info!(
            "HCI disconnection (handle 0x{handle:04x}, reason 0x{reason:02x}: {}), {completed} packet(s) completed by the controller",
            status::name(reason)
        );
        let lost = self.shared.update(|s| {
            s.links.retain(|l| l.addr != addr);
            if !s.is_target(addr) {
                return false;
            }
            self.shared.afh.on_link_down();
            let was_up = s.connected || s.streaming;
            s.end_stream();
            if was_up {
                s.lost_reason = reason;
            }
            let lost = was_up && !s.leaving;
            s.lost |= lost;
            // Of this link only; what is left to Wi-Fi stays
            self.shared.stats.with_radio(|r| (r.rssi, r.afh_in_use, r.afh_map) = (None, None, None));
            lost
        });
        self.shared.publish_link();
        if lost {
            tracing::warn!("connection lost");
            self.shared.send(HostEvent::ConnectionLost);
        }
    }

    /// The device set A2DP up itself on the link our connect had failed on
    /// (issue #671): told as the device connecting, so that the core
    /// connects again and streams over it
    fn on_signaling(&self, addr: Addr, handle: u16, cid: u16) {
        tracing::info!("signaling connection established (cid 0x{cid:04x}, handle 0x{handle:04x})");
        let after_failure = self.shared.update(|s| {
            let by_device = !s.connecting;
            if let Some(l) = s.link(addr) {
                l.a2dp_by_device = by_device;
            }
            by_device && !s.connected && !s.streaming && s.last_failure.is_some_and(|f| f != ConnectFailure::Cancelled)
        });
        if after_failure {
            tracing::info!("the device opened A2DP itself after the connect failed");
            self.shared.send(HostEvent::DeviceConnected(addr));
        }
    }

    fn on_connected(&self, addr: Addr, endpoints: &[RemoteEndpoint]) {
        // Listed before, when the device connected itself
        let known = self.shared.update(|s| s.link(addr).is_some_and(|l| l.endpoints.as_deref() == Some(endpoints)));
        let seps = remote_seps(endpoints);
        let mut wants_clock = false;
        if !known {
            for e in endpoints {
                let in_use = if e.in_use { ", IN USE (codec not queried)" } else { "" };
                tracing::info!("remote SEP {}: sink audio{in_use}", e.seid);
            }
            if seps.audio_sinks_in_use > 0 {
                tracing::info!(
                    "remote SEPs in use by another connection: {} of {} audio sink SEP(s); their codecs stay unavailable \
                     while the device streams to it (e.g. a phone on a dual connection)",
                    seps.audio_sinks_in_use,
                    seps.audio_sinks
                );
            }
            for e in endpoints.iter().filter(|e| e.delay_reporting) {
                tracing::debug!("remote SEID {} supports delay reporting", e.seid);
            }
            for sep in &seps.seps {
                let hint = self.caps.sep(sep);
                wants_clock |= hint.wants_link_clock;
                if let Some(line) = hint.log {
                    tracing::info!("{line}");
                }
            }
            tracing::info!("capability discovery complete ({})", self.caps.summary(&seps));
        }
        self.shared.update(|s| {
            if let Some(l) = s.link(addr) {
                l.endpoints = Some(endpoints.to_vec());
                l.wants_clock |= wants_clock;
            }
            if s.is_target(addr) && s.connecting {
                s.connected = true;
                s.caps = seps;
            }
        });
    }

    fn on_stream(&self, addr: Addr, event: &SessionEvent) {
        let ours = |f: fn(&mut crate::state::State)| {
            self.shared.update(|s| {
                if s.is_target(addr) {
                    f(s);
                }
            });
        };
        match event {
            // The second is a sink's only
            SessionEvent::Discovered(_) | SessionEvent::Configured(_) => {}
            SessionEvent::Opened { config, mtu, by_device } => {
                let (local, remote) = (config.local_seid, config.remote_seid);
                let discovering = self.shared.update(|s| {
                    s.link(addr).is_some_and(|l| {
                        l.device_stream = by_device.then(|| config.clone());
                        *by_device && l.endpoints.is_none()
                    })
                });
                if discovering {
                    tracing::info!(
                        "the device configured and opened the stream itself during the capability discovery"
                    );
                }
                let payload = usize::from(*mtu).saturating_sub(RTP_HEADER_SIZE);
                let limit = self.shared.payload_limit.load(Ordering::Acquire);
                tracing::info!("codec configured (local {local}, remote {remote})");
                tracing::info!(
                    "stream established (local {local}, remote {remote}, mtu {payload}, used {}, limit {limit})",
                    payload.min(limit.into())
                );
            }
            SessionEvent::Started { .. } => {
                tracing::info!("streaming started");
                ours(|s| s.streaming = s.connected);
                self.shared.stream_starts(addr);
            }
            SessionEvent::Suspended { .. } => {
                tracing::info!("stream suspended");
                ours(|s| s.streaming = false);
            }
            SessionEvent::Closed { .. } => {
                tracing::info!("stream released");
                self.shared.update(|s| s.link(addr).and_then(|l| l.device_stream.take()));
                ours(|s| s.streaming = false);
            }
            SessionEvent::Failed(step, failure) => {
                if *step == Step::Configure {
                    match failure {
                        Failure::Rejected(code) => tracing::warn!("stream establishment failed (0x{code:02x})"),
                        other => tracing::warn!("stream establishment failed ({other:?})"),
                    }
                } else {
                    tracing::debug!("{step:?} failed: {failure:?}");
                }
            }
            SessionEvent::Delay(delay) => {
                tracing::info!("device delay report: {:.1} ms", f64::from(*delay) / 10.0);
            }
            SessionEvent::Stray { signal, awaited } => {
                tracing::debug!("AVDTP: ignoring a response to signal {signal} while waiting for {awaited}");
            }
        }
    }

    /// The connection was given up, the link is still there
    fn on_released(&self, addr: Addr) {
        self.shared.update(|s| {
            if let Some(l) = s.link(addr) {
                (l.endpoints, l.device_stream, l.a2dp_by_device) = (None, None, false);
            }
            if s.is_target(addr) {
                s.end_stream();
            }
        });
    }

    fn on_note(&self, addr: Addr, note: Note) {
        let again = self.shared.update(|s| {
            match note {
                Note::DeviceDidNotSecure { encryption } if s.is_target(addr) => s.encryption_collided = encryption,
                Note::ConfigStalled { .. } if s.is_target(addr) => s.config_stalled = true,
                _ => {}
            }
            s.reconnecting
        });
        match note {
            Note::SecuresFirst => tracing::debug!("SDP channel to the device: authenticate first"),
            Note::Collision { encryption: true, status } if again => tracing::warn!(
                "the device's encryption collided with ours (0x{status:02X}): waiting for the device to encrypt the link"
            ),
            Note::Collision { encryption: true, status } => tracing::warn!(
                "encryption collided with the device's own (0x{status:02X}): waiting for the device to encrypt the link"
            ),
            Note::Collision { status, .. } => {
                tracing::debug!("both sides authenticate (0x{status:02X}): waiting for the device to encrypt the link");
            }
            Note::DeviceSecured if again => {
                tracing::info!("the device encrypted the link itself: reconnecting over it");
            }
            Note::DeviceSecured => tracing::info!("the device encrypted the link itself: connecting over it"),
            // What follows is the policy's to say
            Note::DeviceDidNotSecure { .. } => {}
            Note::CrossedPage => {
                tracing::warn!("signaling connection failed (0x{:02x})", status::CONNECTION_ALREADY_EXISTS);
            }
            Note::CrossedLink => {
                tracing::info!("the device was connecting at the same moment: connecting over its link");
            }
            Note::StreamCommandRefused(r) => tracing::warn!(
                "A2DP command rejected (signal 0x{:02x}, error 0x{:02x}{})",
                r.signal,
                r.code,
                if r.by_us { ", remote's" } else { "" }
            ),
            Note::PairingAnswer { io_capability, oob_present, auth_requirements } => tracing::info!(
                "pairing: the device answers IO capability {io_capability}, OOB {oob_present}, authentication requirements 0x{auth_requirements:02X}"
            ),
            Note::PinAsked => tracing::info!("pairing: the device asks for a PIN (legacy pairing)"),
            Note::Paired(status::SUCCESS) => tracing::info!("pairing complete"),
            Note::Paired(s) => tracing::warn!("pairing failed: 0x{s:02X} ({})", status::name(s)),
            Note::Authenticated(status::SUCCESS) => tracing::info!("authentication complete"),
            Note::Authenticated(s) => tracing::warn!("authentication failed: 0x{s:02X} ({})", status::name(s)),
            Note::Encryption { status: status::SUCCESS, on } => {
                tracing::info!("encryption {}", if on { "on" } else { "off" });
            }
            Note::Encryption { status: s, .. } => {
                tracing::warn!("encryption failed: 0x{s:02X} ({})", status::name(s));
            }
            Note::ChannelWaits => tracing::debug!("holding a channel request until its link is encrypted"),
            Note::ChannelsGoOn(n) => tracing::debug!("{n} held packet(s) delivered after encryption"),
            Note::ConfigStalled { cid, after } => tracing::warn!(
                "the device accepted channel 0x{cid:04x} but has not configured it after {} ms",
                after.as_millis()
            ),
            Note::QueryDropped => {
                tracing::debug!("the device opened AVDTP during the SDP query: the query ends, nothing sent again");
            }
            Note::Silent => {
                tracing::warn!("the device does not answer on its link: dropping it");
            }
        }
    }
}

fn log_failure(failure: Failed, config_stalled: bool) {
    let status = match failure {
        Failed::NoAnswer => status::PAGE_TIMEOUT,
        Failed::Crossed => status::CONNECTION_ALREADY_EXISTS,
        Failed::Security(s) | Failed::Link(s) => s,
        Failed::Refused => {
            return tracing::warn!("signaling connection failed (the device refused it)");
        }
        Failed::NotASink => {
            return tracing::warn!("signaling connection failed (the device lists no audio sink)");
        }
        // Told as it happened
        Failed::Stalled if config_stalled => {
            return tracing::debug!("dropping the link to start over");
        }
        Failed::Stalled => {
            return tracing::warn!(
                "connection timed out: the device accepted it and then said nothing more, dropping the link to start over"
            );
        }
        Failed::Cancelled => return tracing::warn!("connection cancelled"),
    };
    tracing::warn!("signaling connection failed (0x{status:02x})");
}

impl bt_stack::Observer for Watcher {
    fn event(&mut self, event: &Event) {
        if self.hid.as_ref().is_some_and(|h| h.on_event(event)) {
            return;
        }
        // Whatever the link is for
        match event {
            Event::Le(LeEvent::CrossKeys { addr, result, .. }) => self.bonds.on_cross_keys(addr.0, result),
            Event::Le(event) => {
                self.devices.on_event(event, &self.bonds, self.profiles.as_ref());
                if let Some(profiles) = &self.profiles {
                    profiles.tell_le(event);
                }
            }
            Event::Iso(event) => {
                if let Some(profiles) = &self.profiles {
                    profiles.tell_iso(event);
                }
            }
            Event::Encrypted { addr, aes_ccm: false, .. } => {
                self.bonds.on_encrypted(addr.0, false, false);
            }
            _ => {}
        }
        if self.shared.on_output(event) {
            return;
        }
        match event {
            Event::Ready(info) => self.on_ready(info),
            // Told by its end
            Event::Failed(fault) => tracing::debug!("controller fault: {fault:?}"),
            Event::Probed => tracing::debug!("controller probe: answered"),
            Event::LinkUp { addr, by_device, .. } => self.on_link_up(addr.0, *by_device),
            Event::PageFailed { addr, status: s } => {
                tracing::warn!("HCI connection to {} failed: 0x{s:02X} ({})", addr_str(&addr.0), status::name(*s));
            }
            Event::LinkDown { addr, handle, reason, completed } => {
                self.on_link_down(addr.0, *handle, *reason, *completed);
            }
            Event::Encrypted { addr, key_size, .. } => {
                tracing::debug!("link encrypted, key of {key_size:?} bytes");
                self.shared.update(|s| {
                    if let Some(l) = s.link(addr.0) {
                        l.key_size = *key_size;
                        l.encrypted = true;
                    }
                    s.encrypted |= s.is_target(addr.0);
                });
                self.shared.publish_link();
            }
            Event::RoleChanged { addr, role } => {
                let ours = if *role == bt_stack::Role::Central { "central" } else { "peripheral" };
                tracing::info!("role change: {ours}");
                self.shared.update(|s| {
                    if let Some(l) = s.link(addr.0) {
                        l.central = *role == bt_stack::Role::Central;
                        l.role_changes += 1;
                        // The other side's clock counts now
                        l.details.piconet_clock = None;
                    }
                });
                self.shared.publish_link();
            }
            Event::Signaling { addr, handle, cid } => self.on_signaling(addr.0, *handle, *cid),
            Event::Connected { addr, endpoints, .. } => self.on_connected(addr.0, endpoints),
            Event::ConnectFailed { failure, .. } => log_failure(*failure, self.shared.update(|s| s.config_stalled)),
            Event::Released { addr } => self.on_released(addr.0),
            Event::Note { addr, note } => self.on_note(addr.0, *note),
            Event::Stream { addr, event } => self.on_stream(addr.0, event),
            Event::Avrcp { addr, event } => self.shared.on_avrcp(addr.0, *event),
            Event::Hfp { event, .. } => self.shared.on_hfp(event),
            Event::DroppingLink { .. } => tracing::info!("dropping the ACL link"),
            Event::PageScan { on } => tracing::info!("page scan {}", if *on { "on again" } else { "off" }),
            Event::Inquiry(event) => self.shared.on_inquiry(event),
            Event::Sink(event) => self.shared.on_sink(event),
            Event::Detail { addr, detail } => {
                if !self.shared.sink.on_detail(addr.0, detail) {
                    self.shared.on_detail(addr.0, detail);
                }
            }
            Event::CommandMissing { opcode, status } => self.shared.on_command_missing(*opcode, *status),
            Event::ChannelsAnswered { status: status::SUCCESS } => {}
            Event::ChannelsAnswered { status } => {
                tracing::warn!("AFH host classification refused (0x{status:02x})");
            }
            Event::CommandAnswered { opcode, status: Some(status) } => {
                tracing::info!("command 0x{opcode:04X}: status 0x{status:02X}");
            }
            Event::CommandAnswered { opcode, status: None } => tracing::warn!("command 0x{opcode:04X}: no answer"),
            // The link's end was told, the others are not told here. Those of
            // keyboards and mice come only with a HID host, which took them.
            Event::Disconnected { .. }
            | Event::Hid { .. }
            | Event::Passkey { .. }
            | Event::DisplayEnded { .. }
            | Event::KeyNeeded { .. }
            | Event::KeyCreated { .. }
            | Event::Channel(_)
            | Event::Le(_)
            | Event::Iso(_)
            | Event::Records { .. } => {}
        }
    }

    fn asks_le_keys(&mut self, addr: bt_stack::BdAddr) -> bool {
        let central = self.shared.update(|s| s.link(addr.0).is_some_and(|l| l.central));
        self.bonds.on_encrypted(addr.0, true, central)
    }

    fn channels_known(&mut self, told: Option<[u8; 10]>, in_use: Option<[u8; 10]>) {
        self.shared.afh.on_channels_known(told, in_use);
    }

    fn ended(&mut self, why: &str, asked: bool) {
        if let Some(hid) = &self.hid {
            hid.ended();
        }
        let failed = self.shared.update(|s| {
            s.links.clear();
            s.end_stream();
            s.stalled = !asked;
            s.ready && !asked
        });
        self.shared.outputs.end();
        self.devices.end();
        self.shared.changed.notify_all();
        if failed {
            if LOSS_EXPECTED.load(Ordering::Acquire) {
                tracing::info!("Bluetooth stack stopped as expected: {why}");
            } else {
                tracing::error!("Bluetooth stack stalled: {why}");
            }
            self.shared.send(HostEvent::TransportFailed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::flush_line;

    #[test]
    fn the_flush_line_says_why_it_is_off() {
        assert_eq!(flush_line(100, true, false), "the controller drops audio it could not deliver within 100 ms");
        assert_eq!(flush_line(0, true, true), "controller flush off (developer mode)");
        assert_eq!(flush_line(0, true, false), "controller flush off (BLUECASTER_MEDIA_FLUSH_MS=0)");
        assert_eq!(flush_line(0, false, true), "the controller cannot drop audio it could not deliver");
    }
}
