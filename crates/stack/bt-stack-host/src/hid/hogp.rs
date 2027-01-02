//! Keyboards and mice over LE: HID over GATT. What is known of each link, by
//! the stack's thread (its values) and the thread that sets it up (`le.rs`).
//!
//! Per HID service (a device may have several) the Report Map gives the
//! decoder, the Report Reference descriptor of each Report characteristic
//! its report ID and type, and every input report is subscribed to. A
//! notification carries the report without its ID. The device stays in
//! report mode, its default; the boot protocol is not used.
//!
//! The report handles are kept per device beside its descriptors. A bonded
//! device keeps its notifications on across connections and may send input
//! as soon as the link is encrypted again: the kept input handles are
//! listened to from then on, and the services read afterwards correct them.
//!
//! The rules are those of bt-host's `le/modules/hogp.rs`. Input counts only
//! on an encrypted link: whoever answers at a listed address without the key
//! types nothing.

use std::collections::HashMap;

use bt_api::hid::Passkey;
use bt_api::{LeAddr, LeGattChar, LeGattService};
use bt_stack::{GattAnswer, LeEvent, Operation, Stack, property};
use bt_store::hid_files::KeptReport;
use hid_input::{Decoder, InputKind};
use hid_types::{DeviceId, ToDevice};

use super::State;
use super::engine::DeviceDecoder;
use crate::state::Addr;

const UUID_SERVICE_HID: u16 = 0x1812;
const UUID_DEVICE_INFORMATION: u16 = 0x180A;
const UUID_PNP_ID: u16 = 0x2A50;
const UUID_REPORT_MAP: u16 = 0x2A4B;
const UUID_REPORT: u16 = 0x2A4D;
/// Boot Keyboard Input Report, Boot Keyboard Output Report, Boot Mouse Input
/// Report: not used, kept out of HCI captures like the reports
const UUID_BOOT_REPORTS: [u16; 3] = [0x2A22, 0x2A32, 0x2A33];
/// Report types of the Report Reference: input, and output (the lights)
const INPUT: u8 = 1;
const OUTPUT: u8 = 2;
const FEATURE: u8 = 3;

/// One HID service of a device
#[derive(Default)]
struct Instance {
    decoder: DeviceDecoder,
    /// Input report value handle -> report ID
    inputs: HashMap<u16, u8>,
    /// Output report ID -> value handle and properties (writable ones only)
    outputs: HashMap<u8, (u16, u16)>,
    /// Feature report ID -> value handle
    features: HashMap<u8, u16>,
    leds_sent: Option<u8>,
    /// The Report characteristics this connection found (value handle, ID,
    /// type); None until their references are read
    found: Option<Vec<(u16, u8, u8)>>,
}

pub struct LeLink {
    /// No other link has it, unlike the handle
    pub id: u32,
    pub handle: u16,
    /// The address it is listed with
    pub listed: LeAddr,
    /// The address it was connected with
    pub peer: LeAddr,
    secured: bool,
    instances: Vec<Instance>,
    /// Listened to with the kept report handles before its services are read
    early: bool,
    /// The core was told that it is connected, and that it is ready
    told: bool,
    ready: bool,
}

/// What is asked of one HID service
pub struct ServiceWork {
    pub instance: usize,
    pub map: Option<u16>,
    pub start: u16,
    pub end: u16,
    pub reports: Vec<LeGattChar>,
}

impl LeLink {
    pub fn new(id: u32, handle: u16, listed: LeAddr, peer: LeAddr) -> LeLink {
        LeLink {
            id,
            handle,
            listed,
            peer,
            secured: false,
            instances: Vec::new(),
            early: false,
            told: false,
            ready: false,
        }
    }

    pub fn addrs(&self) -> [Addr; 2] {
        [self.listed.addr, self.peer.addr]
    }

    /// What its HID services' descriptors carry
    fn kind(&self) -> InputKind {
        let kinds = self.instances.iter().filter_map(|i| i.decoder.decoder.as_ref()).map(Decoder::kind);
        kinds.fold(InputKind::default(), std::ops::BitOr::bitor)
    }
}

/// The ID and type of each Report characteristic, from the Report Reference
/// descriptors found (handle, value): a descriptor belongs to the
/// characteristic whose handles hold it. A single Report characteristic
/// without one is the device's only report (ID 0), an input report when it
/// notifies.
fn report_ids(reports: &[LeGattChar], references: &[(u16, Vec<u8>)]) -> Vec<(LeGattChar, u8, u8)> {
    let id_of = |c: &LeGattChar| {
        let own = references.iter().find(|(h, v)| *h > c.value_handle && *h <= c.end_handle && v.len() >= 2);
        match own {
            Some((_, v)) => Some((v[0], v[1])),
            None => (reports.len() == 1 && c.properties & u16::from(property::NOTIFY) != 0).then_some((0, INPUT)),
        }
    };
    reports.iter().filter_map(|c| id_of(c).map(|(id, kind)| (c.clone(), id, kind))).collect()
}

/// What a keyboard or mouse sends stays out of HCI captures
pub fn private_values(services: &[LeGattService]) -> Vec<u16> {
    let hid = services.iter().filter(|s| s.uuid16 == UUID_SERVICE_HID).flat_map(|s| &s.chars);
    hid.filter(|c| c.uuid16 == UUID_REPORT || UUID_BOOT_REPORTS.contains(&c.uuid16)).map(|c| c.value_handle).collect()
}

impl State {
    pub fn le_link(&mut self, id: u32) -> Option<&mut LeLink> {
        self.le_links.iter_mut().find(|l| l.id == id)
    }

    /// On the stack's thread. Whether the event is of a keyboard or mouse
    /// and nobody else's.
    pub fn on_le(&mut self, event: &LeEvent) -> bool {
        match event {
            LeEvent::Connected { handle, .. } => {
                // One LE connect runs at a time (`Radio`): this one's
                let Some((listed, peer)) = self.connecting.take() else { return false };
                let n = self.le_links.len() + 1;
                if listed == peer {
                    tracing::info!("LE: a keyboard or mouse connected by itself ({n} connected)");
                } else {
                    tracing::info!("LE: a keyboard or mouse found by its private address connected ({n} connected)");
                }
                self.next_id += 1;
                self.le_links.push(LeLink::new(self.next_id, *handle, listed, peer));
                true
            }
            LeEvent::Encrypted { handle, result: Ok(()) } => {
                self.on_secured(*handle);
                false
            }
            LeEvent::Paired { handle, result: Ok(_), .. } => {
                if let Some(l) = self.le_links.iter_mut().find(|l| l.handle == *handle) {
                    l.secured = true;
                }
                false
            }
            LeEvent::Value { handle, value, data } => {
                let Some(l) = self.le_links.iter_mut().find(|l| l.handle == *handle) else { return false };
                if l.secured
                    && let Some((i, inst)) =
                        l.instances.iter_mut().enumerate().find(|(_, i)| i.inputs.contains_key(value))
                {
                    let id = inst.inputs[value];
                    let addr = l.listed.addr;
                    let taken = self.engine.bridge.is_some() && {
                        let whole = if id == 0 { data.clone() } else { [&[id], &data[..]].concat() };
                        self.engine.bridged(addr, i, inst.decoder.decoder.as_mut(), &whole)
                    };
                    if !taken {
                        self.engine.input(addr, inst.decoder.decoder.as_mut(), |d| d.decode_with_id(id, data));
                    }
                }
                true
            }
            LeEvent::Passkey { handle, passkey } => {
                let addrs = self.le_links.iter().find(|l| l.handle == *handle).map(LeLink::addrs).unwrap_or_default();
                if !self.engine.passkey_shown(&addrs, Passkey::new(passkey.0)) {
                    tracing::warn!(
                        "LE: a device wants a number shown, which BlueCaster only does for a keyboard being added"
                    );
                }
                true
            }
            LeEvent::Disconnected { handle, .. } => {
                let Some(i) = self.le_links.iter().position(|l| l.handle == *handle) else { return false };
                let mut link = self.le_links.remove(i);
                self.release_le(&mut link);
                if link.told {
                    self.engine.on_disconnected(link.listed.addr);
                    let left = self.le_links.iter().filter(|l| l.told).count();
                    tracing::info!("hid: an LE keyboard or mouse disconnected ({left} LE one(s) left)");
                }
                false
            }
            _ => false,
        }
    }

    pub fn release_le(&self, link: &mut LeLink) {
        for i in &mut link.instances {
            self.engine.release(i.decoder.decoder.as_mut());
        }
    }

    /// Before a stored key encrypts the link: the input reports kept from
    /// the last connection are ready to be listened to. Gives all the
    /// kept handles.
    pub fn prepare_kept(&mut self, id: u32) -> Vec<u16> {
        let Some(i) = self.le_links.iter().position(|l| l.id == id) else { return Vec::new() };
        let addr = self.le_links[i].listed.addr;
        let kept = self.engine.kept_reports(&addr);
        let inputs = || kept.iter().filter(|r| r.kind == INPUT);
        let count = inputs().map(|r| r.instance + 1).max().unwrap_or(0);
        let mut instances: Vec<Instance> =
            (0..count).map(|i| Instance { decoder: self.engine.stored(&addr, i), ..Instance::default() }).collect();
        for r in inputs() {
            instances[r.instance].inputs.insert(r.value_handle, r.id);
        }
        self.le_links[i].instances = instances;
        kept.iter().map(|r| r.value_handle).collect()
    }

    /// The stored key encrypted the link: with kept report handles its input
    /// is taken from now on
    fn on_secured(&mut self, handle: u16) {
        let Some(l) = self.le_links.iter_mut().find(|l| l.handle == handle) else { return };
        l.secured = true;
        let kept: usize = l.instances.iter().map(|i| i.inputs.len()).sum();
        if kept == 0 || l.told {
            return;
        }
        // Its notifications are still on from the last connection: ready
        (l.early, l.told, l.ready) = (true, true, true);
        tracing::info!(
            "hid: an LE keyboard or mouse is connected again, its {kept} kept input report(s) are listened to"
        );
        let (addr, kind) = (l.listed.addr, l.kind());
        self.engine.on_connected(addr);
        self.engine.on_ready(addr, kind);
    }

    /// The device took a new pairing: nothing kept of the old one counts
    pub fn forget_kept(&mut self, id: u32) {
        if let Some(l) = self.le_link(id) {
            l.instances.clear();
        }
    }

    /// It has this identity address. One listed with a private address is
    /// listed with its identity from now on.
    pub fn on_le_identity(&mut self, id: u32, identity: LeAddr) {
        let Some(i) = self.le_links.iter().position(|l| l.id == id) else { return };
        let listed = self.le_links[i].listed;
        self.engine.on_identity(listed, identity);
        if self.engine.le_listed(&identity.addr).is_some() {
            self.le_links[i].listed = identity;
            for a in self.blocked.iter_mut().filter(|a| **a == listed.addr) {
                *a = identity.addr;
            }
        }
    }

    /// Its services are listed: what is to be read of them. None: nothing.
    pub fn on_le_services(&mut self, id: u32, services: &[LeGattService]) -> Option<Vec<ServiceWork>> {
        let link = self.le_links.iter_mut().find(|l| l.id == id)?;
        let services: Vec<_> = services.iter().filter(|s| s.uuid16 == UUID_SERVICE_HID).collect();
        if services.is_empty() {
            tracing::warn!("hid: an LE keyboard or mouse has no HID service: its input cannot be read");
            return None;
        }
        let count = services.len();
        let addr = link.listed.addr;
        // Those listened to with the kept handles stay, the references
        // correct them
        if !link.early {
            link.instances.clear();
        }
        for gone in link.instances.iter_mut().skip(count) {
            self.engine.release(gone.decoder.decoder.as_mut());
        }
        link.instances.truncate(count);
        for i in link.instances.len()..count {
            link.instances.push(Instance { decoder: self.engine.stored(&addr, i), ..Instance::default() });
        }
        if link.told {
            tracing::info!("hid: the LE keyboard or mouse has {count} HID service(s), reading its reports");
        } else {
            link.told = true;
            tracing::info!("hid: an LE keyboard or mouse is connected ({count} HID service(s)), reading its reports");
            self.engine.on_connected(addr);
        }
        let work = |(instance, s): (usize, &&LeGattService)| {
            let map = s.chars.iter().find(|c| c.uuid16 == UUID_REPORT_MAP).map(|c| c.value_handle);
            if map.is_none() {
                tracing::warn!("hid: HID service {} has no Report Map", instance + 1);
            }
            let reports = s.chars.iter().filter(|c| c.uuid16 == UUID_REPORT).cloned().collect();
            ServiceWork { instance, map, start: s.start_handle, end: s.end_handle, reports }
        };
        Some(services.iter().enumerate().map(work).collect())
    }

    /// The PnP ID of a device whose Device ID the bridge wants: it is
    /// identified if it has none
    pub fn pnp_id(&mut self, id: u32, services: &[LeGattService]) -> Option<u16> {
        self.engine.bridge.as_ref()?;
        let chars = services.iter().filter(|s| s.uuid16 == UUID_DEVICE_INFORMATION).flat_map(|s| &s.chars);
        let found = chars.into_iter().find(|c| c.uuid16 == UUID_PNP_ID).map(|c| c.value_handle);
        if found.is_none() {
            self.on_pnp_id(id, None);
        }
        found
    }

    pub fn on_pnp_id(&mut self, id: u32, value: Option<&[u8]>) {
        if let Some(addr) = self.le_link(id).map(|l| l.listed.addr) {
            self.engine.identified(addr, value.and_then(DeviceId::from_pnp));
        }
    }

    pub fn on_report_map(&mut self, id: u32, instance: usize, result: Result<&[u8], u8>) {
        let Some(link) = self.le_links.iter_mut().find(|l| l.id == id) else { return };
        let addr = link.listed.addr;
        let Some(inst) = link.instances.get_mut(instance) else { return };
        match result {
            Ok(map) => {
                self.engine.learn(&addr, instance, &mut inst.decoder, map);
                let usable = inst.decoder.decoder.is_some();
                let use_ = if usable { "usable" } else { "not usable: input of this device is dropped" };
                tracing::info!("hid: Report Map of {} bytes, {use_}", map.len());
            }
            Err(status) => {
                let kept = inst.decoder.decoder.is_some();
                let use_ = if kept { "the kept one is used" } else { "input of this device is dropped" };
                tracing::warn!("hid: reading the Report Map failed (0x{status:02x}): {use_}");
            }
        }
    }

    /// The Report References of a service: the input reports to subscribe to
    pub fn on_references(&mut self, id: u32, work: &ServiceWork, references: &[(u16, Vec<u8>)]) -> Vec<LeGattChar> {
        let Some(link) = self.le_links.iter_mut().find(|l| l.id == id) else { return Vec::new() };
        let Some(inst) = link.instances.get_mut(work.instance) else { return Vec::new() };
        let has = |c: &LeGattChar, p: u8| c.properties & u16::from(p) != 0;
        let found = report_ids(&work.reports, references);
        inst.found = Some(found.iter().map(|(c, id, kind)| (c.value_handle, *id, *kind)).collect());
        inst.outputs = found
            .iter()
            .filter(|(c, _, kind)| {
                *kind == OUTPUT && (has(c, property::WRITE) || has(c, property::WRITE_WITHOUT_RESPONSE))
            })
            .map(|(c, id, _)| (*id, (c.value_handle, c.properties)))
            .collect();
        inst.features =
            found.iter().filter(|(.., kind)| *kind == FEATURE).map(|(c, id, _)| (*id, c.value_handle)).collect();
        inst.leds_sent = None;
        let inputs: Vec<_> =
            found.into_iter().filter(|(c, _, kind)| *kind == INPUT && has(c, property::NOTIFY)).collect();
        let handles = inputs.iter().map(|(c, id, _)| (c.value_handle, *id)).collect();
        let before = std::mem::replace(&mut inst.inputs, handles);
        if link.early && before != inst.inputs {
            tracing::info!(
                "hid: the kept input report handles of HID service {} changed: corrected",
                work.instance + 1
            );
        }
        tracing::info!(
            "hid: {} report(s) in HID service {}, subscribing to {} input report(s)",
            work.reports.len(),
            work.instance + 1,
            inputs.len()
        );
        // Every HID service read: kept for the next connection
        if link.instances.iter().all(|i| i.found.is_some()) {
            let all = link.instances.iter().enumerate().flat_map(|(instance, i)| {
                let kept = move |&(value_handle, id, kind)| KeptReport { instance, value_handle, id, kind };
                i.found.iter().flatten().map(kept)
            });
            self.engine.keep_reports(&link.listed.addr, &all.collect::<Vec<_>>());
        }
        inputs.into_iter().map(|(c, ..)| c).collect()
    }

    /// Ready for input once every HID service's reports are subscribed to:
    /// told once per connection
    pub fn on_le_subscribed(&mut self, id: u32) {
        let Some(l) = self.le_links.iter_mut().find(|l| l.id == id) else { return };
        if !l.ready && l.instances.iter().all(|i| i.found.is_some()) {
            l.ready = true;
            self.engine.on_ready(l.listed.addr, l.kind());
        }
    }

    /// Writes the keyboard lights to every LE keyboard that was not sent
    /// them yet (or other ones): without a response when it takes that
    pub fn sync_le_leds(&mut self, stack: &Stack) -> usize {
        let Some(mask) = self.engine.leds else { return 0 };
        let mut sent = 0;
        for link in self.le_links.iter_mut().filter(|l| l.secured) {
            for inst in link.instances.iter_mut().filter(|i| i.leds_sent != Some(mask)) {
                let Some(out) = inst.decoder.decoder.as_ref().and_then(Decoder::leds) else { continue };
                let Some(&(value, properties)) = inst.outputs.get(&out.report_id) else { continue };
                let operation = write(value, properties, out.report(mask));
                stack.le_gatt_then(link.handle, operation, |result| {
                    if let Err(status) = result {
                        tracing::debug!("hid: an LE keyboard refused its lights (0x{status:02x})");
                    }
                });
                inst.leds_sent = Some(mask);
                sent += 1;
            }
        }
        sent
    }

    /// A report Windows sent a device the bridge shows it
    pub fn to_le(&self, stack: &Stack, addr: Addr, service: u16, report: ToDevice) {
        let link = self.le_links.iter().find(|l| l.secured && l.listed.addr == addr);
        let inst = link.and_then(|l| l.instances.get(usize::from(service)));
        let bridge = self.engine.bridge.clone();
        let none = |id: u8| bridge.iter().for_each(|b| b.feature(addr, service, id, None));
        let operation = match (&report, inst) {
            (ToDevice::Output { id, data }, Some(i)) => {
                i.outputs.get(id).map(|&(value, properties)| write(value, properties, data.clone()))
            }
            (ToDevice::SetFeature { id, data }, Some(i)) => {
                i.features.get(id).map(|&value| Operation::Write { value, data: data.clone() })
            }
            (ToDevice::GetFeature { id }, Some(i)) => i.features.get(id).map(|&value| Operation::Read { value }),
            (_, None) => None,
        };
        match (link, operation, report) {
            (Some(link), Some(operation), ToDevice::GetFeature { id }) => {
                let bridge = bridge.clone();
                stack.le_gatt_then(link.handle, operation, move |result| {
                    let data = match &result {
                        Ok(GattAnswer::Value(v)) => Some(&v[..]),
                        _ => None,
                    };
                    bridge.iter().for_each(|b| b.feature(addr, service, id, data));
                });
            }
            (Some(link), Some(operation), _) => stack.le_gatt_then(link.handle, operation, |result| {
                if let Err(status) = result {
                    tracing::debug!("hid: an LE device refused a report (0x{status:02x})");
                }
            }),
            (.., ToDevice::GetFeature { id }) => none(id),
            _ => tracing::debug!("hid: Windows sent a report the device does not have"),
        }
    }
}

/// Without a response if the characteristic takes that
fn write(value: u16, properties: u16, data: Vec<u8>) -> Operation {
    if properties & u16::from(property::WRITE_WITHOUT_RESPONSE) != 0 {
        Operation::WriteCommand { value, data }
    } else {
        Operation::Write { value, data }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(value_handle: u16, end_handle: u16, properties: u16) -> LeGattChar {
        LeGattChar { uuid16: UUID_REPORT, value_handle, end_handle, properties, ..LeGattChar::default() }
    }

    #[test]
    fn report_references_are_matched_by_handle() {
        // Keyboard input (CCC + reference), output (reference only), mouse
        // input
        let reports = [report(0x12, 0x14, 0x12), report(0x16, 0x17, 0x0E), report(0x19, 0x1B, 0x12)];
        let references = vec![(0x14, vec![1, 1]), (0x17, vec![1, 2]), (0x1B, vec![2, 1]), (0x30, vec![9, 1])];
        let ids = |reports: &[LeGattChar], references: &[(u16, Vec<u8>)]| -> Vec<(u16, u8, u8)> {
            report_ids(reports, references).into_iter().map(|(c, id, kind)| (c.value_handle, id, kind)).collect()
        };
        assert_eq!(ids(&reports, &references), [(0x12, 1, 1), (0x16, 1, 2), (0x19, 2, 1)]);
        // One report and no reference: ID 0, input when it notifies
        assert_eq!(ids(&reports[..1], &[]), [(0x12, 0, 1)]);
        assert_eq!(ids(&reports[1..2], &[]), []);
        // Several without references: nothing can be told
        assert_eq!(ids(&reports, &[]), []);
        // A reference too short is no reference
        assert_eq!(ids(&reports[..2], &[(0x14, vec![1])]), []);
    }
}
