//! The PC's side of a keyboard or mouse, LE or classic: what an operating
//! system does with one. Finds the device, connects, pairs, opens its HID
//! service or channels, and records every report that arrives.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bluecaster_emu_host::client::{Gatt, GattError};
use bluecaster_emu_host::{Address, ChannelId, Failure, Link, Reply, data};
use serde_json::{Value, json};

use crate::arguments::{Arguments, parse_hex};
use crate::commands::{Commands, Outcome};
use crate::peer::hex;
use crate::record::{Direction, Record};
use crate::reports::{CONTROL_PSM, INTERRUPT_PSM};

const HID_SERVICE: u16 = 0x1812;
const REPORT_MAP: u16 = 0x2A4B;
const REPORT: u16 = 0x2A4D;
const REPORT_REFERENCE: u16 = 0x2908;
/// Bits of the output report, from the lowest
const LIGHTS: [&str; 5] = ["num_lock", "caps_lock", "scroll_lock", "compose", "kana"];

#[derive(Default)]
pub struct Central {
    /// Devices seen, while a command looks for them
    found: Option<BTreeMap<String, Value>>,
    keyboard: Option<ClassicKeyboard>,
    /// Classic keyboards may connect by themselves: from the first one on that
    /// was paired
    pub takes_keyboards: bool,
    /// Link and value handle of the reports that were turned on, with the
    /// device's address and the report's ID
    reports: BTreeMap<(u16, u16), (String, u8)>,
    /// Link and value handle of the lights
    lights: BTreeMap<u16, u16>,
}

struct ClassicKeyboard {
    address: String,
    link: u16,
    interrupt: Option<ChannelId>,
}

fn input_report(record: &mut Record, address: &str, report: &[u8]) {
    record.event(Direction::Received, "input_report", json!({"address": address, "hex": hex(report)}));
}

impl Central {
    pub fn on_inquiry_result(&mut self, address: Address, class: u32, rssi: Option<i8>, data: &[u8]) {
        if let Some(found) = &mut self.found {
            let class = format!("0x{class:06x}");
            let services: Vec<String> = data::services(data).iter().map(|uuid| format!("0x{uuid:04x}")).collect();
            let device = json!({
                "address": address.to_string(), "class_of_device": class, "rssi": rssi, "name": data::name(data),
                "services": services,
            });
            found.insert(address.to_string(), device);
        }
    }

    pub fn on_advertisement(&mut self, address: Address, connectable: bool, rssi: i8, data: &[u8]) {
        let Some(found) = &mut self.found else { return };
        let device = found.entry(address.to_string()).or_insert_with(|| json!({"address": address.to_string()}));
        device["rssi"] = rssi.into();
        device["address_type"] = if address.random { "random" } else { "public" }.into();
        // An answer to the scan says nothing about it, the advertisement does
        device["connectable"] = (connectable || device["connectable"] == true).into();
        if let (Some(name), None) = (data::name(data), device.get("name")) {
            device["name"] = name.into();
        }
    }

    pub fn on_notification(&mut self, record: &mut Record, link: u16, handle: u16, value: &[u8]) {
        if let Some((address, id)) = self.reports.get(&(link, handle)) {
            input_report(record, address, &[&[*id], value].concat());
        }
    }

    /// A keyboard connected by itself. It opens the channel for its reports
    /// last
    pub fn on_channel_opened(&mut self, link: &Link, channel: ChannelId, psm: u16) {
        if psm == INTERRUPT_PSM {
            let address = link.address.to_string();
            self.keyboard = Some(ClassicKeyboard { address, link: link.handle, interrupt: Some(channel) });
        }
    }

    /// Whether the channel is one to a keyboard
    pub fn on_channel_data(&mut self, record: &mut Record, channel: ChannelId, data: &[u8]) -> bool {
        let Some(keyboard) = self.keyboard.as_ref().filter(|k| k.interrupt == Some(channel)) else { return false };
        // DATA | Input
        if let [0xA1, report @ ..] = data {
            input_report(record, &keyboard.address, report);
        }
        true
    }

    pub fn link_down(&mut self, link: u16) {
        self.reports.retain(|(l, _), _| *l != link);
        self.lights.remove(&link);
        self.keyboard.take_if(|k| k.link == link);
    }
}

const TEN_SECONDS: Duration = Duration::from_secs(10);

impl Commands {
    /// The handle of the LE link to a device, by the address it had or the
    /// one pairing told
    fn le_link(&self, address: &str) -> Result<u16, String> {
        let found = self.runtime.with(|_, host| {
            let links: Vec<_> = host.links().filter(|l| l.le).copied().collect();
            links.into_iter().find(|l| {
                let identity = host.identity_of(l.handle).map(|a| a.to_string());
                l.address.to_string() == address || identity.as_deref() == Some(address)
            })
        });
        found.map(|l| l.handle).ok_or_else(|| format!("no LE link to {address}"))
    }

    fn found(&self) -> Value {
        let found = self.runtime.with(|peer, _| peer.central.found.take()).unwrap_or_default();
        json!({"devices": found.into_values().collect::<Vec<Value>>()})
    }

    fn start_looking(&self) -> Result<(), String> {
        self.runtime.with(|peer, _| {
            if peer.central.found.is_some() {
                return Err("another search is under way".into());
            }
            peer.central.found = Some(BTreeMap::new());
            Ok(())
        })
    }

    pub fn scan(&self, mut a: Arguments) -> Outcome {
        let seconds = a.seconds("seconds")?.unwrap_or(Duration::from_secs(3));
        let legacy = a.flag("legacy")?.unwrap_or(false);
        a.end()?;
        self.start_looking()?;
        let on = self.runtime.ask(TEN_SECONDS, |host| host.set_scanning(true, legacy));
        if on.is_ok() {
            std::thread::sleep(seconds);
        }
        let result = on.and_then(|_| self.runtime.ask(TEN_SECONDS, |host| host.set_scanning(false, legacy)));
        let found = self.found();
        result.map(|_| found).map_err(|e| format!("scanning failed ({e})"))
    }

    pub fn set_resolving(&self, mut a: Arguments) -> Outcome {
        let on = Arguments::required(a.flag("on"), "on")?;
        a.end()?;
        let result = self.runtime.ask(TEN_SECONDS, |host| host.set_resolving(on));
        result.map_err(|e| format!("the controller refused it ({e})"))?;
        Ok(json!({"on": on}))
    }

    pub fn inquire(&self, mut a: Arguments) -> Outcome {
        let seconds = a.seconds("seconds")?.unwrap_or(Duration::from_secs(5)).min(Duration::from_secs(60));
        a.end()?;
        self.start_looking()?;
        // A little longer than needed, so that there is one to stop
        let length = (seconds.as_secs_f64() / 1.28) as u8 + 2;
        self.runtime.with(|_, host| host.inquire(length.min(0x30)));
        std::thread::sleep(seconds);
        // It may have ended just now
        let _ = self.runtime.ask(TEN_SECONDS, |host| host.stop_inquiry());
        Ok(self.found())
    }

    pub fn open_classic_hid(&self, mut a: Arguments) -> Outcome {
        let address = Arguments::required(a.text("address"), "address")?;
        let timeout = a.seconds("connect_timeout")?.unwrap_or(Duration::from_secs(20));
        a.end()?;
        let (link, _) = self.connect_classic(Some(&address), timeout)?;
        self.secure(link).map_err(|e| format!("pairing failed ({e})"))?;
        let peer: Address = address.parse()?;
        let name = match self.runtime.ask(TEN_SECONDS, |host| host.remote_name(peer)) {
            Ok(Reply::Bytes(name)) => String::from_utf8_lossy(&name).into_owned(),
            Ok(_) => String::new(),
            Err(e) => return Err(format!("the name was not read ({e})")),
        };
        let keyboard = ClassicKeyboard { address, link, interrupt: None };
        self.runtime.with(|peer, host| {
            peer.central.keyboard = Some(keyboard);
            peer.central.takes_keyboards = true;
            host.listen(CONTROL_PSM);
            host.listen(INTERRUPT_PSM);
        });
        self.open_channel(link, CONTROL_PSM, "control")?;
        self.open_channel_and(link, INTERRUPT_PSM, "interrupt", |peer, channel| {
            if let Some(keyboard) = &mut peer.central.keyboard {
                keyboard.interrupt = Some(channel);
            }
        })?;
        Ok(json!({"encrypted": self.is_encrypted(link), "name": name}))
    }

    pub fn le_connect(&self, mut a: Arguments) -> Outcome {
        let address = Arguments::required(a.text("address"), "address")?;
        let accept_list = a.flag("accept_list")?.unwrap_or(false);
        let random = match a.text("address_type")?.as_deref() {
            None | Some("public") => false,
            Some("random") => true,
            Some(_) => return Err("address_type must be public or random".into()),
        };
        let timeout = a.seconds("connect_timeout")?.unwrap_or(Duration::from_secs(20));
        a.end()?;
        let target = Address { random, ..address.parse()? };
        match self.runtime.ask(timeout, |host| host.connect_le(target, accept_list)) {
            Ok(Reply::Link(handle)) => Ok(json!({"address": address, "handle": handle})),
            Ok(_) => Err("no link came".into()),
            Err(Failure::TimedOut) => {
                self.runtime.with(|_, host| host.cancel_connect_le());
                let seconds = timeout.as_secs_f64();
                Err(if accept_list {
                    format!("{address} did not come back in {seconds} s")
                } else {
                    format!("no connection to {address} in {seconds} s")
                })
            }
            Err(e) => Err(format!("no connection to {address} ({e})")),
        }
    }

    pub fn pair(&self, mut a: Arguments) -> Outcome {
        let address = Arguments::required(a.text("address"), "address")?;
        let timeout = a.seconds("pair_timeout")?.unwrap_or(Duration::from_secs(30));
        a.end()?;
        let link = self.le_link(&address)?;
        self.runtime.ask(timeout, |host| host.pair_le(link)).map_err(|e| format!("pairing failed ({e})"))?;
        Ok(json!({"encrypted": self.is_encrypted(link)}))
    }

    pub fn encrypt(&self, mut a: Arguments) -> Outcome {
        let address = Arguments::required(a.text("address"), "address")?;
        a.end()?;
        let link = self.le_link(&address)?;
        let result = self.runtime.ask(Duration::from_secs(20), |host| host.encrypt(link));
        result.map_err(|e| format!("encryption failed ({e})"))?;
        Ok(json!({"encrypted": self.is_encrypted(link)}))
    }

    pub fn open_hid(&self, mut a: Arguments) -> Outcome {
        let address = Arguments::required(a.text("address"), "address")?;
        a.end()?;
        let link = self.le_link(&address)?;
        let gatt = self.gatt(link);
        match self.read_hid_service(&gatt, &address) {
            Err(GattError::Failed(Failure::TimedOut)) => Err("reading the HID service took over 30 s".into()),
            Err(e) => Err(e.to_string()),
            Ok(None) => Err("the device has no HID service".into()),
            Ok(Some(result)) => Ok(result),
        }
    }

    pub fn gatt(&self, link: u16) -> Gatt<'_, crate::peer::Peer> {
        Gatt { runtime: &self.runtime, link, deadline: Instant::now() + Duration::from_secs(30) }
    }

    /// None: there is no such service
    fn read_hid_service(&self, gatt: &Gatt<'_, crate::peer::Peer>, address: &str) -> Result<Option<Value>, GattError> {
        gatt.exchange_mtu()?;
        let Some(service) = gatt.find_service(HID_SERVICE)? else { return Ok(None) };
        let (mut report_map, mut ids) = (Vec::new(), Vec::new());
        for characteristic in gatt.characteristics(service)? {
            if characteristic.uuid == Some(REPORT_MAP) {
                report_map = gatt.read(characteristic.handle)?;
            }
            let reference = characteristic.descriptors.iter().find(|(_, uuid)| *uuid == REPORT_REFERENCE);
            let (Some(REPORT), Some((reference, _))) = (characteristic.uuid, reference) else { continue };
            let place = (gatt.link, characteristic.handle);
            match gatt.read(*reference)?.as_slice() {
                // Input
                &[id, 1] => {
                    // Before they are turned on: the first may come at once
                    self.runtime.with(|peer, _| peer.central.reports.insert(place, (address.into(), id)));
                    gatt.subscribe(&characteristic)?;
                    ids.push(id);
                }
                // Output
                [_, 2] => _ = self.runtime.with(|peer, _| peer.central.lights.insert(place.0, place.1)),
                _ => {}
            }
        }
        Ok(Some(json!({"report_map": hex(&report_map), "reports": ids})))
    }

    pub fn set_lights(&self, mut a: Arguments) -> Outcome {
        let address = Arguments::required(a.text("address"), "address")?;
        let lights = Arguments::required(a.list("lights"), "lights")?;
        a.end()?;
        let link = self.le_link(&address)?;
        let handle = self.runtime.with(|peer, _| peer.central.lights.get(&link).copied());
        let handle = handle.ok_or("open_hid first (or the device has no lights)")?;
        let mut value = 0;
        for light in &lights {
            let bit = LIGHTS.iter().position(|name| light == name).ok_or_else(|| format!("no light {light}"))?;
            value |= 1 << bit;
        }
        self.gatt(link).write(handle, &[value]).map_err(|e| e.to_string())?;
        Ok(json!({"hex": hex(&[1, value])}))
    }

    /// The services of the other side's own GATT server
    pub fn services(&self, mut a: Arguments) -> Outcome {
        let address = Arguments::required(a.text("address"), "address")?;
        a.end()?;
        let link = self.le_link(&address)?;
        let services = self.gatt(link).services().map_err(|e| e.to_string())?;
        Ok(json!({"services": services}))
    }

    pub fn hci(&self, mut a: Arguments) -> Outcome {
        let command = Arguments::required(a.text("hex"), "hex")?;
        let timeout = a.seconds("answer_timeout")?.unwrap_or(Duration::from_secs(2));
        a.end()?;
        if !self.stand_in {
            return Err("only for the stand-in for the operating system (--transport usbip:...)".into());
        }
        let command = parse_hex(&command)?;
        match self.runtime.ask(timeout, |host| host.raw_command(&command)) {
            Ok(Reply::Bytes(event)) => {
                let code = event.first().copied().unwrap_or_default();
                Ok(json!({"event": format!("0x{code:02x}"), "hex": hex(&event)}))
            }
            Ok(_) => Err("no event came".into()),
            Err(Failure::TimedOut) => Err(format!("no answer in {} s", timeout.as_secs_f64())),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn broker_wait(&self, mut a: Arguments) -> Outcome {
        let mut fields = Vec::new();
        for name in ["to", "event", "opcode", "status"] {
            fields.extend(a.text(name)?.map(|value| (name, value)));
        }
        let count = a.count("count")?.unwrap_or(1);
        let seconds = a.seconds("seconds")?.unwrap_or(TEN_SECONDS);
        a.end()?;
        let trace = self.trace.as_ref().ok_or("start the peer with --broker-trace")?;
        let until = Instant::now() + seconds;
        loop {
            let told = crate::broker::told(&crate::broker::read(trace, 0)?, &fields);
            if told >= count {
                return Ok(json!({"told": told}));
            }
            if Instant::now() >= until {
                return Err(format!("{told} of {count} such packets went out"));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn broker(&self, mut a: Arguments) -> Outcome {
        let since = a.count("since")?.unwrap_or(0) as u64;
        let (source, opcode) = (a.text("source")?, a.text("opcode")?);
        let limit = a.count("limit")?.unwrap_or(0);
        let count_only = a.flag("count_only")?.unwrap_or(false);
        a.end()?;
        let trace = self.trace.as_ref().ok_or("start the peer with --broker-trace")?;
        let mut entries = crate::broker::read(trace, since)?;
        let last = entries.last().map_or(json!(since), |e| e["seq"].clone());
        entries.retain(|e| crate::broker::matches(e, source.as_deref(), opcode.as_deref()));
        let mut result = crate::broker::summary(&entries);
        result["last_seq"] = last;
        if !count_only {
            let skip = if limit == 0 { 0 } else { entries.len().saturating_sub(limit) };
            result["entries"] = entries.split_off(skip).into();
        }
        Ok(result)
    }
}
