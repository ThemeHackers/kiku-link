//! The Wi-Fi interfaces and the frequency each one is on, as NetworkManager
//! tells them on the system's D-Bus. It tells every user, and nothing is
//! scanned, connected or changed for it.
//!
//! Of an access point only the frequency is asked for, never its name or its
//! address.
//!
//! Tested with a stand-in for NetworkManager on a bus of its own. Not yet run
//! with a real one.

use std::time::Duration;

use zbus::connection::{Builder, Connection};
use zbus::{OwnedObjectPath, OwnedVariant};

use crate::realtime_kit::refusal;
use crate::thread_priority::Refusal;

const NAME: &str = "org.freedesktop.NetworkManager";
const PATH: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const ACCESS_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const DBUS: &str = "org.freedesktop.DBus";
/// For one question. What chooses the channels waits for all of them.
const ANSWER: Duration = Duration::from_millis(500);
/// NM_DEVICE_TYPE_WIFI
const TYPE_WIFI: u32 = 2;
/// NM_DEVICE_STATE_ACTIVATED
const STATE_ACTIVATED: u32 = 100;

/// A Wi-Fi interface
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    /// As the kernel names it ("wlan0")
    pub name: String,
    /// Connected, or sharing the computer's connection
    pub connected: bool,
    /// The center of the channel it is on; None without a connection
    pub mhz: Option<u32>,
}

/// Every Wi-Fi interface that NetworkManager knows.
/// Err([`Refusal::NotInstalled`]): it does not run.
pub fn interfaces() -> Result<Vec<Interface>, Refusal> {
    interfaces_on(Builder::system())
}

fn interfaces_on(bus: Builder<'static>) -> Result<Vec<Interface>, Refusal> {
    zbus::block_on(async {
        let bus = bus.method_timeout(ANSWER).build().await.map_err(|_| Refusal::NoBus)?;
        // A call to the name could start it; one to its owner does not
        let owner = bus.call_method(Some(DBUS), "/org/freedesktop/DBus", Some(DBUS), "GetNameOwner", &NAME).await;
        let owner: String = owner.and_then(|o| o.body().deserialize()).map_err(|e| refusal(&e))?;
        let manager = Manager { bus, owner };
        let devices = manager.bus.call_method(Some(manager.owner.as_str()), PATH, Some(NAME), "GetDevices", &()).await;
        let devices: Vec<OwnedObjectPath> = devices.and_then(|d| d.body().deserialize()).map_err(|e| refusal(&e))?;
        let mut found = Vec::new();
        for device in &devices {
            match manager.interface(device.as_str()).await {
                Ok(interface) => found.extend(interface),
                // Unplugged since the list was made
                Err(e) if refusal(&e) == Refusal::Refused => {}
                Err(e) => return Err(refusal(&e)),
            }
        }
        Ok(found)
    })
}

struct Manager {
    bus: Connection,
    owner: String,
}

impl Manager {
    async fn get(&self, object: &str, interface: &str, property: &str) -> zbus::Result<OwnedVariant> {
        let to = Some(self.owner.as_str());
        let asked = (interface, property);
        let answer = self.bus.call_method(to, object, Some("org.freedesktop.DBus.Properties"), "Get", &asked);
        answer.await?.body().deserialize()
    }

    async fn number(&self, object: &str, interface: &str, property: &str) -> zbus::Result<u32> {
        self.get(object, interface, property).await?.try_into()
    }

    /// None for a device that is no Wi-Fi interface
    async fn interface(&self, device: &str) -> zbus::Result<Option<Interface>> {
        if self.number(device, DEVICE, "DeviceType").await? != TYPE_WIFI {
            return Ok(None);
        }
        let name = String::try_from(self.get(device, DEVICE, "Interface").await?)?;
        let connected = self.number(device, DEVICE, "State").await? == STATE_ACTIVATED;
        let mhz = if connected { self.frequency(device).await? } else { None };
        Ok(Some(Interface { name, connected, mhz }))
    }

    async fn frequency(&self, device: &str) -> zbus::Result<Option<u32>> {
        let access_point = OwnedObjectPath::try_from(self.get(device, WIRELESS, "ActiveAccessPoint").await?)?;
        // "/": none
        if access_point.as_str() == "/" {
            return Ok(None);
        }
        match self.number(access_point.as_str(), ACCESS_POINT, "Frequency").await {
            Ok(mhz) => Ok(Some(mhz).filter(|&f| f != 0)),
            // It roamed since: which channel it is on is not known now
            Err(e) if refusal(&e) == Refusal::Refused => Ok(None),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use zbus::{Message, ObjectPath, Variant};

    use super::*;
    use crate::test_bus::{Bus, answer, member, service, unknown};

    fn path(text: &str) -> ObjectPath<'_> {
        ObjectPath::try_from(text).unwrap()
    }

    /// A computer with a network card, four Wi-Fi interfaces and one that is
    /// unplugged after the list was made. No other question is answered.
    fn network_manager(call: &Message) -> Message {
        if member(call) == "GetDevices" {
            let devices = ["/eth", "/w24", "/w5", "/off", "/roaming", "/gone"].map(path);
            return answer(call, &devices.as_slice());
        }
        assert_eq!(member(call), "Get", "only read");
        let object = call.header().path().unwrap().to_string();
        let body = call.body();
        let (_, property) = body.deserialize::<(&str, &str)>().unwrap();
        let value: Variant<'_> = match (object.as_str(), property) {
            ("/gone", _) | ("/ap/old", _) => return unknown(call),
            ("/eth", "DeviceType") => 1u32.into(),
            (_, "DeviceType") => TYPE_WIFI.into(),
            (_, "Interface") => object[1..].into(),
            ("/off", "State") => 30u32.into(),
            (_, "State") => STATE_ACTIVATED.into(),
            ("/w24", "ActiveAccessPoint") => path("/ap/24").into(),
            ("/w5", "ActiveAccessPoint") => path("/ap/5").into(),
            ("/roaming", "ActiveAccessPoint") => path("/ap/old").into(),
            ("/ap/24", "Frequency") => 2437u32.into(),
            ("/ap/5", "Frequency") => 5180u32.into(),
            other => panic!("asked for {other:?}"),
        };
        answer(call, &value)
    }

    #[test]
    fn each_wifi_interface_tells_its_frequency() {
        let Some(bus) = Bus::start() else { return };
        assert_eq!(interfaces_on(bus.builder()), Err(Refusal::NotInstalled));
        let _manager = service(&bus, NAME, |call| Some(network_manager(call)));
        let interface = |name: &str, connected, mhz| Interface { name: name.into(), connected, mhz };
        let expected = [
            interface("w24", true, Some(2437)),
            interface("w5", true, Some(5180)),
            interface("off", false, None),
            interface("roaming", true, None),
        ];
        assert_eq!(interfaces_on(bus.builder()).unwrap(), expected);
    }

    #[test]
    fn no_answer_is_not_a_computer_without_wifi() {
        let nowhere = Builder::address("unix:path=/nonexistent/bluecaster-test");
        assert_eq!(interfaces_on(nowhere), Err(Refusal::NoBus));
        let Some(bus) = Bus::start() else { return };
        let _hangs = service(&bus, NAME, |_| None);
        let asked = Instant::now();
        assert_eq!(interfaces_on(bus.builder()), Err(Refusal::NoAnswer));
        assert!(asked.elapsed() < Duration::from_secs(5));
    }
}
