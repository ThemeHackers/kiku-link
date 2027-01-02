//! The adapters of BlueZ, the system's own Bluetooth, and the devices paired
//! with it, as it tells of them on the system's D-Bus.
//!
//! Only read: nothing is searched for, connected or changed, and no key is
//! asked for. BlueZ is not started for it either, as it would take the
//! adapter.
//!
//! Tested with a stand-in for BlueZ on a bus of its own. Not yet run with a
//! real one.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use zbus::connection::Builder;
use zbus::{OwnedObjectPath, OwnedVariant, Variant};

use crate::realtime_kit::refusal;
use crate::thread_priority::Refusal;

const NAME: &str = "org.bluez";
const DEVICE: &str = "org.bluez.Device1";
const ADAPTER: &str = "org.bluez.Adapter1";
const OBJECTS: &str = "org.freedesktop.DBus.ObjectManager";
const DBUS: &str = "org.freedesktop.DBus";
/// For one question
const ANSWER: Duration = Duration::from_secs(3);
/// The Bluetooth service that headphones and loudspeakers offer: A2DP's
/// Audio Sink
const AUDIO_SINK: &str = "0000110b-0000-1000-8000-00805f9b34fb";
/// Major device class Audio/Video (bits 12-8 of the class of device)
const AUDIO_VIDEO: u32 = 0x04;

/// A paired device. Without Debug: its address and name are not for the log.
#[derive(Clone, PartialEq, Eq)]
pub struct PairedDevice {
    /// In the order it is written
    pub address: [u8; 6],
    /// Empty if BlueZ knows none
    pub name: String,
    /// 0 if BlueZ knows none (an LE device)
    pub class_of_device: u32,
    pub connected: bool,
    /// It plays sound: by its services, or by its class where BlueZ knows no
    /// service of it
    pub audio_sink: bool,
}

/// An adapter BlueZ runs. Without Debug: its address is not for the log.
#[derive(Clone, PartialEq, Eq)]
pub struct Adapter {
    /// The kernel's name for its controller, "hci0"
    pub controller: String,
    /// The one its maker gave it, in the order it is written
    pub address: [u8; 6],
}

type Properties = HashMap<String, OwnedVariant>;
/// Each object with its interfaces
type Objects = HashMap<OwnedObjectPath, HashMap<String, Properties>>;

/// The paired devices of all adapters, in the order of their names; each one
/// once. Err([`Refusal::NotInstalled`]): BlueZ does not run.
pub fn paired_devices() -> Result<Vec<PairedDevice>, Refusal> {
    paired_on(Builder::system())
}

fn paired_on(bus: Builder<'static>) -> Result<Vec<PairedDevice>, Refusal> {
    objects_on(bus).map(|objects| paired(&objects))
}

/// The adapters BlueZ has now, also those it has switched off, in no order.
/// An adapter that a program has taken from it is not among them.
/// Err([`Refusal::NotInstalled`]): BlueZ does not run.
pub fn adapters() -> Result<Vec<Adapter>, Refusal> {
    adapters_on(Builder::system())
}

fn adapters_on(bus: Builder<'static>) -> Result<Vec<Adapter>, Refusal> {
    let objects = objects_on(bus)?;
    Ok(objects.iter().filter_map(|(path, interfaces)| adapter(path.as_str(), interfaces.get(ADAPTER)?)).collect())
}

/// None for one without an address of its own: a random one is made anew
fn adapter(path: &str, properties: &Properties) -> Option<Adapter> {
    if text(properties, "AddressType").is_some_and(|kind| kind != "public") {
        return None;
    }
    let address = address(text(properties, "Address")?).filter(|a| *a != [0; 6])?;
    Some(Adapter { controller: path.rsplit('/').next()?.to_owned(), address })
}

fn objects_on(bus: Builder<'static>) -> Result<Objects, Refusal> {
    zbus::block_on(async {
        let bus = bus.method_timeout(ANSWER).build().await.map_err(|_| Refusal::NoBus)?;
        // A call to the name would start BlueZ; one to its owner does not
        let owner = bus.call_method(Some(DBUS), "/org/freedesktop/DBus", Some(DBUS), "GetNameOwner", &NAME).await;
        let owner: String = owner.and_then(|o| o.body().deserialize()).map_err(|e| refusal(&e))?;
        let objects = bus.call_method(Some(owner.as_str()), "/", Some(OBJECTS), "GetManagedObjects", &()).await;
        objects.and_then(|o| o.body().deserialize()).map_err(|e| refusal(&e))
    })
}

fn paired(objects: &Objects) -> Vec<PairedDevice> {
    let mut found = BTreeMap::<[u8; 6], PairedDevice>::new();
    for d in objects.values().filter_map(|interfaces| device(interfaces.get(DEVICE)?)) {
        // Paired through two adapters
        let connected = d.connected || found.get(&d.address).is_some_and(|other| other.connected);
        found.insert(d.address, PairedDevice { connected, ..d });
    }
    let mut found: Vec<PairedDevice> = found.into_values().collect();
    found.sort_by_cached_key(|d| d.name.to_lowercase());
    found
}

fn text<'a>(properties: &'a Properties, name: &str) -> Option<&'a str> {
    match properties.get(name).map(|v| &**v) {
        Some(Variant::Str(s)) => Some(s.as_str()),
        _ => None,
    }
}

/// None for one that is not paired
fn device(properties: &Properties) -> Option<PairedDevice> {
    let get = |name: &str| properties.get(name).map(|v| &**v);
    let flag = |name: &str| matches!(get(name), Some(Variant::Bool(true)));
    let text = |name: &str| text(properties, name);
    if !flag("Paired") {
        return None;
    }
    let class_of_device = match get("Class") {
        Some(Variant::U32(class)) => *class,
        _ => 0,
    };
    let services = match get("UUIDs") {
        Some(Variant::Array(list)) => list.iter().filter_map(|u| String::try_from(u).ok()).collect(),
        _ => Vec::new(),
    };
    Some(PairedDevice {
        address: address(text("Address")?)?,
        // The alias is the name the user gave it, or else its own, or else
        // its address with dashes: no name
        name: match (text("Name"), text("Alias")) {
            (None, Some(alias)) if address(&alias.replace('-', ":")).is_some() => String::new(),
            (name, alias) => alias.or(name).unwrap_or_default().to_owned(),
        },
        class_of_device,
        connected: flag("Connected"),
        audio_sink: if services.is_empty() {
            (class_of_device >> 8) & 0x1F == AUDIO_VIDEO
        } else {
            services.iter().any(|s| s.eq_ignore_ascii_case(AUDIO_SINK))
        },
    })
}

/// "XX:XX:XX:XX:XX:XX"
fn address(text: &str) -> Option<[u8; 6]> {
    let mut parts = text.split(':');
    let mut address = [0; 6];
    for byte in &mut address {
        let part = parts.next().filter(|p| p.len() == 2)?;
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    parts.next().is_none().then_some(address)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_bus::{Bus, answer, member, service, unknown};

    const PHONE: &str = "0000110a-0000-1000-8000-00805f9b34fb";

    fn object<const N: usize>(path: &str, interface: &str, properties: [(&str, Variant<'_>); N]) -> Objects {
        let properties = properties.map(|(k, v)| (k.to_owned(), v.try_to_owned().unwrap())).into();
        let path = zbus::ObjectPath::try_from(path.to_owned()).unwrap();
        [(path.into(), [(interface.to_owned(), properties)].into())].into()
    }

    fn objects() -> Objects {
        let mut all = object("/org/bluez/hci0", "org.bluez.Adapter1", [("Address", "00:00:00:00:00:01".into())]);
        let mut device = |path: &str, address: &str, name: &str, class: u32, uuids: Vec<&str>, connected: bool| {
            all.extend(object(
                path,
                DEVICE,
                [
                    ("Address", address.into()),
                    ("Name", name.into()),
                    ("Alias", name.into()),
                    ("Class", class.into()),
                    ("UUIDs", uuids.into()),
                    ("Paired", true.into()),
                    ("Connected", connected.into()),
                ],
            ));
        };
        let (headphones, unknown_services) = (vec!["0000110B-0000-1000-8000-00805F9B34FB", PHONE], Vec::new());
        device("/org/bluez/hci0/dev_a", "00:A2:D0:00:00:0A", "Zed", 0x240404, headphones.clone(), true);
        device("/org/bluez/hci1/dev_a", "00:A2:D0:00:00:0A", "Zed", 0x240404, headphones, false);
        device("/org/bluez/hci0/dev_b", "00:A2:D0:00:00:0B", "phone", 0x5A020C, vec![PHONE], false);
        device("/org/bluez/hci0/dev_c", "00:A2:D0:00:00:0C", "Amp", 0x240414, unknown_services, false);
        // Found nearby only
        let nearby = [("Address", "00:A2:D0:00:00:0D".into()), ("Paired", false.into())];
        all.extend(object("/org/bluez/hci0/dev_d", DEVICE, nearby));
        // LE without a name
        let le =
            [("Address", "00:A2:D0:00:00:0E".into()), ("Alias", "00-A2-D0-00-00-0E".into()), ("Paired", true.into())];
        all.extend(object("/org/bluez/hci0/dev_e", DEVICE, le));
        all
    }

    fn shown(devices: &[PairedDevice]) -> Vec<(&str, u8, bool, bool)> {
        devices.iter().map(|d| (d.name.as_str(), d.address[5], d.connected, d.audio_sink)).collect()
    }

    const EXPECTED: [(&str, u8, bool, bool); 4] = [
        ("", 0x0E, false, false),
        ("Amp", 0x0C, false, true),
        ("phone", 0x0B, false, false),
        ("Zed", 0x0A, true, true),
    ];

    #[test]
    fn paired_devices_are_listed_once_by_name() {
        let found = paired(&objects());
        assert_eq!(shown(&found), EXPECTED);
        assert_eq!((found[3].address, found[3].class_of_device), ([0x00, 0xA2, 0xD0, 0, 0, 0x0A], 0x240404));
        assert!(paired(&Objects::new()).is_empty());
    }

    #[test]
    fn addresses() {
        assert_eq!(address("c0:E3:50:2E:00:09"), Some([0xC0, 0xE3, 0x50, 0x2E, 0, 9]));
        for wrong in ["", "C0:E3:50:2E:00", "C0:E3:50:2E:00:09:01", "C0:E3:50:2E:00:9", "C0:E3:50:2E:00:0G"] {
            assert_eq!(address(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn bluez_is_asked_for_its_list_alone() {
        let Some(bus) = Bus::start() else { return };
        assert_eq!(paired_on(bus.builder()).err(), Some(Refusal::NotInstalled));
        let _bluez = service(&bus, NAME, |call| {
            assert_eq!(member(call), "GetManagedObjects");
            Some(answer(call, &objects()))
        });
        assert_eq!(shown(&paired_on(bus.builder()).unwrap_or_default()), EXPECTED);
        let nowhere = Builder::address("unix:path=/nonexistent/bluecaster-test");
        assert_eq!(paired_on(nowhere).err(), Some(Refusal::NoBus));
    }

    fn addresses_of(found: Vec<Adapter>) -> Vec<(String, [u8; 6])> {
        let mut found: Vec<_> = found.into_iter().map(|a| (a.controller, a.address)).collect();
        found.sort();
        found
    }

    #[test]
    fn adapters_tell_their_own_address() {
        let Some(bus) = Bus::start() else { return };
        assert_eq!(adapters_on(bus.builder()).err(), Some(Refusal::NotInstalled));
        let _bluez = service(&bus, NAME, |call| {
            assert_eq!(member(call), "GetManagedObjects");
            let mut all = objects();
            let mut adapter = |path: &str, address: &str, kind: &str| {
                all.extend(object(path, ADAPTER, [("Address", address.into()), ("AddressType", kind.into())]));
            };
            adapter("/org/bluez/hci1", "00:A2:D0:00:00:01", "public");
            adapter("/org/bluez/hci2", "C0:A2:D0:00:00:02", "random");
            adapter("/org/bluez/hci3", "00:00:00:00:00:00", "public");
            Some(answer(call, &all))
        });
        let found = addresses_of(adapters_on(bus.builder()).unwrap_or_default());
        // hci0: an older BlueZ, which names no kind of address
        let expected = [("hci0", [0, 0, 0, 0, 0, 1]), ("hci1", [0x00, 0xA2, 0xD0, 0, 0, 1])];
        assert_eq!(found, expected.map(|(name, address)| (name.to_owned(), address)));
    }

    #[test]
    fn a_refusal_is_no_empty_list() {
        let Some(bus) = Bus::start() else { return };
        let _bluez = service(&bus, NAME, |call| Some(unknown(call)));
        assert_eq!(paired_on(bus.builder()).err(), Some(Refusal::Refused));
        assert_eq!(adapters_on(bus.builder()).err(), Some(Refusal::Refused));
    }
}
