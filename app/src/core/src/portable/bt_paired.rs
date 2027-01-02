//! The devices paired with BlueZ, Linux's own Bluetooth, for `-l` and for a
//! start without `-d`. What Windows keeps of an adapter it no longer has,
//! BlueZ does not tell.

use std::io;

use linux_sys::bluez;
use linux_sys::thread_priority::Refusal;

pub(crate) struct PairedDevice {
    /// In the order it is written
    pub address: [u8; 6],
    pub name: String,
    pub class_of_device: u32,
    pub connected: bool,
    pub remembered: bool,
    pub authenticated: bool,
    audio_sink: bool,
}

impl PairedDevice {
    pub(crate) fn is_a2dp_sink(&self) -> bool {
        self.audio_sink
    }

    pub(crate) fn address_string(&self) -> String {
        bt_api::addr_str(&self.address)
    }
}

/// None where BlueZ does not run
pub(crate) fn paired_devices() -> io::Result<Vec<PairedDevice>> {
    listed(bluez::paired_devices())
}

fn listed(devices: Result<Vec<bluez::PairedDevice>, Refusal>) -> io::Result<Vec<PairedDevice>> {
    let devices = match devices {
        Ok(devices) => devices,
        Err(Refusal::NoBus | Refusal::NotInstalled) => Vec::new(),
        Err(e) => return Err(io::Error::other(format!("BlueZ: {e}"))),
    };
    let device = |d: bluez::PairedDevice| PairedDevice {
        address: d.address,
        name: d.name,
        class_of_device: d.class_of_device,
        connected: d.connected,
        remembered: true,
        authenticated: true,
        audio_sink: d.audio_sink,
    };
    Ok(devices.into_iter().map(device).collect())
}

pub(crate) fn first_a2dp_sink(devices: &[PairedDevice]) -> Option<&PairedDevice> {
    devices.iter().find(|d| d.is_a2dp_sink())
}

pub(crate) fn paired_through(_instance_id: &str) -> Vec<PairedDevice> {
    Vec::new()
}

pub(crate) fn devices_through(_instance_id: &str) -> Vec<PairedDevice> {
    Vec::new()
}

pub(crate) fn le_of_classic_through(_instance_id: &str) -> Vec<([u8; 6], [u8; 6])> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(last: u8, audio_sink: bool) -> bluez::PairedDevice {
        let address = [0x00, 0xA2, 0xD0, 0, 0, last];
        bluez::PairedDevice { address, name: "x".into(), class_of_device: 0, connected: false, audio_sink }
    }

    #[test]
    fn the_first_audio_device_is_chosen() {
        let found = listed(Ok(vec![device(1, false), device(2, true), device(3, true)])).unwrap();
        assert_eq!(first_a2dp_sink(&found).unwrap().address_string(), "00:A2:D0:00:00:02");
        assert!(first_a2dp_sink(&found[..1]).is_none());
    }

    #[test]
    fn without_bluez_nothing_is_paired() {
        for absent in [Refusal::NoBus, Refusal::NotInstalled] {
            assert!(listed(Err(absent)).unwrap().is_empty());
        }
        assert_eq!(listed(Err(Refusal::NoAnswer)).err().unwrap().to_string(), "BlueZ: no answer");
    }
}
