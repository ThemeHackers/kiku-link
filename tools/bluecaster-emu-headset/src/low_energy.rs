//! What the headphones offer over LE, at the address they have on BR/EDR:
//! GATT services and advertisements. There is no LE Audio stream: BlueCaster
//! only looks at the services.

use bluecaster_emu_host::data::{self, FLAGS, NAME};
use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::{Advertising, OwnAddress};

use crate::description::LowEnergy;

const BATTERY: u16 = 0x180F;
const BATTERY_LEVEL: u16 = 0x2A19;

/// Published Audio Capabilities (PACS 1.0)
const PUBLISHED_AUDIO_CAPABILITIES: u16 = 0x1850;
const SINK_CAPABILITIES: u16 = 0x2BC9;
const SINK_LOCATIONS: u16 = 0x2BCA;
const AVAILABLE_CONTEXTS: u16 = 0x2BCD;
const SUPPORTED_CONTEXTS: u16 = 0x2BCE;

/// Audio Stream Control (ASCS 1.0)
const AUDIO_STREAM_CONTROL: u16 = 0x184E;
const SINK_ENDPOINT: u16 = 0x2BC4;
const CONTROL_POINT: u16 = 0x2BC6;

const COMMON_AUDIO: u16 = 0x1853;

/// General discoverable, and dual mode is not denied
const DISCOVERABLE: u8 = 0x06;
const SERVICE_DATA: u8 = 0x16;
const MANUFACTURER: u8 = 0xFF;

/// One record: LC3 at 16, 24, 32 and 48 kHz (BAP 1.0, 4.3)
fn lc3() -> Vec<u8> {
    const LC3: [u8; 5] = [0x06, 0, 0, 0, 0];
    let capabilities = [
        &[3, 0x01, 0xB4, 0x00][..], // sample rates
        &[2, 0x02, 0x03],           // frames of 7.5 and 10 ms
        &[2, 0x03, 0x03],           // one or two channels
        &[5, 0x04, 26, 0, 155, 0],  // bytes per frame
        &[2, 0x05, 1],              // frames per packet
    ]
    .concat();
    let no_metadata = 0;
    [&[1][..], &LC3, &[capabilities.len() as u8], &capabilities, &[no_metadata]].concat()
}

pub fn services(kind: LowEnergy) -> Vec<Service> {
    if kind == LowEnergy::Announced {
        return Vec::new();
    }
    let told = |uuid, value: Vec<u8>| Characteristic {
        uuid,
        properties: property::READ | property::NOTIFY,
        protected: false,
        value,
        descriptors: Vec::new(),
    };
    if kind == LowEnergy::Battery {
        return vec![Service { uuid: BATTERY, characteristics: vec![told(BATTERY_LEVEL, vec![80])] }];
    }
    // Media, conversations, games and what has no kind; no microphone
    let contexts = vec![0x0F, 0, 0, 0];
    let front_left_and_right = vec![3, 0, 0, 0];
    let endpoint = |number| told(SINK_ENDPOINT, vec![number, 0]);
    let control_point = Characteristic {
        properties: property::WRITE | property::WRITE_WITHOUT_RESPONSE | property::NOTIFY,
        ..told(CONTROL_POINT, Vec::new())
    };
    vec![
        Service {
            uuid: PUBLISHED_AUDIO_CAPABILITIES,
            characteristics: vec![
                told(SINK_CAPABILITIES, lc3()),
                told(SINK_LOCATIONS, front_left_and_right),
                told(AVAILABLE_CONTEXTS, contexts.clone()),
                told(SUPPORTED_CONTEXTS, contexts),
            ],
        },
        Service { uuid: AUDIO_STREAM_CONTROL, characteristics: vec![endpoint(1), endpoint(2), control_point] },
        Service { uuid: COMMON_AUDIO, characteristics: Vec::new() },
    ]
}

/// As much of a name as fits beside `others`
fn with_name(others: &[u8], name: &str) -> Advertising {
    const MOST: usize = 31;
    let room = MOST - others.len() - 2;
    let name = &name.as_bytes()[..name.len().min(room)];
    let data = [others, &data::field(NAME, name)].concat();
    Advertising { own: OwnAddress::Public, data, scan_response: Vec::new() }
}

/// Without a word about LE Audio: only a maker's data
pub fn plain(name: &str) -> Advertising {
    const VIVO: [u8; 4] = [0x37, 0x08, 0x01, 0x02];
    with_name(&[data::field(FLAGS, &[DISCOVERABLE]), data::field(MANUFACTURER, &VIVO)].concat(), name)
}

/// With LE Audio: a general announcement (CAP 1.0, 8.1.1)
pub fn le_audio(name: &str) -> Advertising {
    let [low, high] = COMMON_AUDIO.to_le_bytes();
    let announcement = data::field(SERVICE_DATA, &[low, high, 0]);
    with_name(&[data::field(FLAGS, &[DISCOVERABLE]), announcement].concat(), name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advertisements_are_never_too_long() {
        let long = "a name that is longer than an advertisement";
        for advertising in [plain(long), le_audio(long)] {
            assert_eq!(advertising.data.len(), 31);
        }
        assert_eq!(data::name(&plain("vivo TWS").data).as_deref(), Some("vivo TWS"));
        assert_eq!(le_audio("a").data[..8], [2, 1, 6, 4, 0x16, 0x53, 0x18, 0]);
    }

    #[test]
    fn the_record_has_its_length() {
        let record = lc3();
        assert_eq!(usize::from(record[6]), record.len() - 8);
    }
}
