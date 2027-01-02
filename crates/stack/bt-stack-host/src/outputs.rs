//! The role `Outputs`: more headphones beside the stream's, each with a
//! slot, a media queue and statistics of its own. What the stack tells of
//! them ends here, and never reaches the stream's state.
//!
//! No tries of its own: whether to connect again is the core's to say.
//! AVRCP only where the core asks for control.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bt_api::outputs::MAX_OUTPUTS;
use bt_api::{ConfigureError, ConnectFailure, OutputLink, OutputStream, Outputs, SetConfiguration};
use bt_stack::{AvrcpEvent, BdAddr, Error, Event, SessionEvent};
use media_queue::LinkStats;

use crate::StackHost;
use crate::policy::connect_error;
use crate::state::{Addr, Shared, lock, remote_seps};

/// From the request to the list of what the headphones play, as with
/// BTstack. Shorter than the engine's own limit: the core tries again, and
/// the other headphones share the adapter with every try.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(25);

#[derive(Default)]
struct Slot {
    addr: Addr,
    link: OutputLink,
}

/// The further headphones, by slot
#[derive(Default)]
pub struct Slots(Mutex<[Slot; MAX_OUTPUTS]>);

impl Slots {
    fn take(&self, addr: Addr) -> Option<usize> {
        let mut slots = lock(&self.0);
        // One device has one connection
        if slots.iter().any(|s| s.link.used && s.addr == addr) {
            return None;
        }
        let i = slots.iter().position(|s| !s.link.used)?;
        slots[i] = Slot { addr, link: OutputLink { used: true, ..OutputLink::default() } };
        Some(i)
    }

    fn get(&self, i: usize) -> OutputLink {
        lock(&self.0).get(i).map(|s| s.link.clone()).unwrap_or_default()
    }

    /// The device in a slot that is in use
    fn addr(&self, i: usize) -> Option<Addr> {
        lock(&self.0).get(i).filter(|s| s.link.used).map(|s| s.addr)
    }

    fn update(&self, i: usize, f: impl FnOnce(&mut OutputLink)) {
        if let Some(s) = lock(&self.0).get_mut(i) {
            f(&mut s.link);
        }
    }

    pub fn has(&self, addr: Addr) -> bool {
        self.by_addr(addr).is_some()
    }

    fn by_addr(&self, addr: Addr) -> Option<usize> {
        lock(&self.0).iter().position(|s| s.link.used && s.addr == addr)
    }

    /// The stack has ended
    pub fn end(&self) {
        lock(&self.0).iter_mut().filter(|s| s.link.used).for_each(|s| close(&mut s.link));
    }
}

fn close(l: &mut OutputLink) {
    l.connect_done.get_or_insert(Err(ConnectFailure::LinkLost));
    l.stream_done.get_or_insert(false);
    l.start_done.get_or_insert(false);
    (l.connected, l.streaming, l.avrcp) = (false, false, false);
    l.closed = true;
}

/// On the stack's thread
impl Shared {
    /// What was told of a further headphone. False: the event is not one of
    /// those, or the stream's handling is due as well.
    pub(crate) fn on_output(&self, event: &Event) -> bool {
        let of = |addr: &BdAddr| self.outputs.by_addr(addr.0);
        match event {
            Event::Stream { addr, event } => {
                let Some(i) = of(addr) else { return false };
                self.on_output_stream(i, event);
                true
            }
            Event::Avrcp { addr, event } => {
                let Some(i) = of(addr) else { return false };
                self.on_output_avrcp(addr.0, i, *event);
                true
            }
            Event::Signaling { addr, .. } => {
                let Some(i) = of(addr) else { return false };
                tracing::info!("more headphones: output {} signaling connection established", i + 1);
                true
            }
            Event::Connected { addr, endpoints, .. } => {
                let Some(i) = of(addr) else { return false };
                let caps = remote_seps(endpoints);
                self.update(|s| s.link(addr.0).map(|l| l.endpoints = Some(endpoints.clone())));
                self.outputs.update(i, |l| {
                    l.caps = caps;
                    l.connected = true;
                    l.connect_done = Some(Ok(()));
                });
                true
            }
            Event::ConnectFailed { addr, failure } => {
                let Some(i) = of(addr) else { return false };
                tracing::warn!("more headphones: output {} signaling connection failed ({failure:?})", i + 1);
                true
            }
            Event::Released { addr } | Event::Disconnected { addr, .. } => {
                let Some(i) = of(addr) else { return false };
                self.outputs.update(i, close);
                true
            }
            // The link itself is one of the links
            Event::LinkDown { addr, .. } => {
                if let Some(i) = of(addr) {
                    self.outputs.update(i, close);
                }
                false
            }
            _ => false,
        }
    }

    fn on_output_stream(&self, i: usize, event: &SessionEvent) {
        let n = i + 1;
        match event {
            SessionEvent::Opened { .. } => tracing::info!("more headphones: output {n} stream established"),
            SessionEvent::Started { .. } => {
                tracing::info!("more headphones: output {n} streaming started");
                self.outputs.update(i, |l| (l.streaming, l.start_done) = (true, Some(true)));
            }
            SessionEvent::Suspended { .. } | SessionEvent::Closed { .. } => {
                tracing::info!("more headphones: output {n} stream suspended or released");
                self.outputs.update(i, |l| l.streaming = false);
            }
            SessionEvent::Failed(step, failure) => {
                tracing::warn!("more headphones: output {n} {step:?} failed: {failure:?}");
            }
            SessionEvent::Delay(delay) => {
                tracing::info!("more headphones: output {n} device delay report: {:.1} ms", f64::from(*delay) / 10.0);
            }
            SessionEvent::Discovered(_) | SessionEvent::Configured(_) | SessionEvent::Stray { .. } => {}
        }
    }

    fn on_output_avrcp(&self, addr: Addr, i: usize, event: AvrcpEvent) {
        let n = i + 1;
        let volume = |v: Option<u8>| self.outputs.update(i, |l| l.volume = v);
        match event {
            AvrcpEvent::Connected { .. } => {
                tracing::info!("more headphones: output {n} AVRCP connected: volume and buttons");
                self.outputs.update(i, |l| l.avrcp = true);
            }
            AvrcpEvent::Disconnected { .. } => self.outputs.update(i, |l| l.avrcp = false),
            AvrcpEvent::Failed(why) => {
                tracing::warn!("more headphones: output {n} AVRCP connection failed ({why:?})");
            }
            AvrcpEvent::VolumeSent { volume: v, .. } => {
                tracing::debug!("more headphones: output {n} absolute volume {v} sent");
                volume(Some(v));
            }
            AvrcpEvent::VolumeConfirmed(v) => {
                tracing::debug!("more headphones: output {n} absolute volume confirmed: {v}");
                volume(Some(v));
            }
            AvrcpEvent::VolumeRefused(last) => volume(last),
            AvrcpEvent::Volume(v) => {
                tracing::info!("more headphones: output {n} volume changed to {v} ({}%)", u32::from(v) * 100 / 127);
                volume(Some(v));
            }
            // As the stream's headphones' buttons
            AvrcpEvent::Button { operation, pressed } => self.on_button(addr, operation, pressed),
        }
    }
}

impl StackHost {
    /// Nothing of the slot is left
    fn free_output(&self, slot: usize, addr: Addr) {
        self.stack.remove_output(BdAddr(addr));
        self.shared.outputs.update(slot, |l| {
            close(l);
            l.used = false;
        });
    }

    /// [`Outputs::output_connect`], given up after `within`
    pub(crate) fn output_connect_within(
        &self,
        addr: Addr,
        control: bool,
        within: Duration,
    ) -> Result<OutputStream, ConnectFailure> {
        if self.shared.update(|s| s.stalled || s.is_target(addr) && s.link(addr).is_some()) {
            return Err(ConnectFailure::Other);
        }
        let Some(slot) = self.shared.outputs.take(addr) else { return Err(ConnectFailure::Other) };
        tracing::info!("more headphones: output {} connecting", slot + 1);
        let stats = Arc::new(LinkStats::default());
        let media = self.stack.add_output(BdAddr(addr), control, stats.clone());
        match self.stack.connect_within(BdAddr(addr), within) {
            Ok(endpoints) => {
                let caps = remote_seps(&endpoints);
                tracing::info!(
                    "more headphones: output {} capability discovery complete ({})",
                    slot + 1,
                    self.a2dp.observer.output_summary(&caps)
                );
                Ok(OutputStream { slot, caps, media, stats })
            }
            Err(e) => {
                let failure = match e {
                    Error::Timeout => ConnectFailure::NoAnswer,
                    e => self.shared.update(|s| connect_error(e, s.stalled)),
                };
                tracing::warn!("more headphones: output {} not connected ({failure:?})", slot + 1);
                self.free_output(slot, addr);
                Err(failure)
            }
        }
    }
}

impl Outputs for StackHost {
    fn output_connect(&self, addr: [u8; 6], control: bool) -> Result<OutputStream, ConnectFailure> {
        self.output_connect_within(addr, control, CONNECT_TIMEOUT)
    }

    fn output_configure(&self, slot: usize, config: &SetConfiguration) -> Result<u16, ConfigureError> {
        let addr = self.shared.outputs.addr(slot).filter(|_| self.output_link(slot).connected);
        let Some(addr) = addr else { return Err(ConfigureError::NotConnected) };
        let Some(stream) = self.stream_config(addr, config) else { return Err(ConfigureError::Refused) };
        self.shared.outputs.update(slot, |l| l.stream_done = None);
        let result = self.stack.configure(BdAddr(addr), stream);
        self.shared.outputs.update(slot, |l| l.stream_done = Some(result.is_ok()));
        match result {
            Ok(payload) => {
                let limit = self.shared.payload_limit.load(Ordering::Acquire);
                let mtu = u16::try_from(payload).unwrap_or(u16::MAX).min(limit);
                self.shared.outputs.update(slot, |l| l.mtu = mtu);
                Ok(mtu)
            }
            Err(Error::Cancelled | Error::Timeout | Error::Stream(bt_stack::Failure::NoAnswer)) => {
                Err(ConfigureError::NoAnswer)
            }
            Err(e) => {
                tracing::warn!("more headphones: output {} set configuration failed ({e})", slot + 1);
                Err(ConfigureError::Refused)
            }
        }
    }

    fn output_start(&self, slot: usize) -> bool {
        let Some(addr) = self.shared.outputs.addr(slot) else { return false };
        self.shared.outputs.update(slot, |l| l.start_done = None);
        let started = self.stack.start_stream(BdAddr(addr)).is_ok();
        self.shared.outputs.update(slot, |l| l.start_done = Some(started));
        started
    }

    fn output_set_volume(&self, slot: usize, volume: u8) {
        if let Some(addr) = self.shared.outputs.addr(slot).filter(|_| self.output_link(slot).avrcp) {
            self.stack.set_volume(BdAddr(addr), volume);
        }
    }

    fn output_link(&self, slot: usize) -> OutputLink {
        self.shared.outputs.get(slot)
    }

    fn output_close(&self, slot: usize) {
        let Some(addr) = self.shared.outputs.addr(slot) else { return };
        tracing::info!("more headphones: closing output {}", slot + 1);
        if let Err(e) = self.stack.disconnect(BdAddr(addr)) {
            tracing::debug!("more headphones: output {}: {e}", slot + 1);
        }
        self.free_output(slot, addr);
    }
}
