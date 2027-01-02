//! The headphones the probe poses as. The records are those of real ones, as
//! BlueCaster's log of them has them: a source looks at every byte.

use bluecaster_emu_host::data::{self, APPEARANCE, FLAGS, NAME, SOME_16_BIT_SERVICES};
use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};

pub mod uuid {
    pub const GENERIC_ACCESS: u16 = 0x1800;
    pub const DEVICE_NAME: u16 = 0x2A00;
    pub const APPEARANCE: u16 = 0x2A01;
    pub const STREAM_CONTROL: u16 = 0x184E;
    pub const PUBLISHED_CAPABILITIES: u16 = 0x1850;
    pub const COMMON_AUDIO: u16 = 0x1853;
    pub const TELEPHONY_AND_MEDIA: u16 = 0x1855;
    pub const TELEPHONY_AND_MEDIA_ROLE: u16 = 0x2B51;
    pub const SINK_CAPABILITIES: u16 = 0x2BC9;
    pub const SINK_LOCATIONS: u16 = 0x2BCA;
    pub const SOURCE_CAPABILITIES: u16 = 0x2BCB;
    pub const SOURCE_LOCATIONS: u16 = 0x2BCC;
    pub const AVAILABLE_CONTEXTS: u16 = 0x2BCD;
    pub const SUPPORTED_CONTEXTS: u16 = 0x2BCE;
}

/// What one direction of the audio offers
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Side {
    /// Each is the value of a characteristic of its own (PACS 3.1, 3.3)
    pub capabilities: &'static [&'static [u8]],
    pub locations: u32,
    pub supported_contexts: u16,
    pub available_contexts: u16,
    pub endpoints: usize,
}

const NOTHING: Side =
    Side { capabilities: &[], locations: 0, supported_contexts: 0, available_contexts: 0, endpoints: 0 };

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: &'static str,
    pub appearance: u16,
    pub class_of_device: u32,
    pub telephony_and_media_role: u16,
    /// What it plays, and what its microphone sends
    pub sink: Side,
    pub source: Side,
}

pub const NAMES: &[&str] = &["earfun-air-pro-4"];

/// None: there is no such profile
pub fn named(name: &str) -> Option<Profile> {
    (name == NAMES[0]).then_some(EARFUN_AIR_PRO_4)
}

/// EarFun Air Pro 4+, two earbuds behind one LE link: LC3 and Qualcomm's
/// codecs (company 0x000A), aptX Lite for games (codec 0x0002) and aptX
/// Adaptive (codec 0x0001)
const EARFUN_AIR_PRO_4: Profile = Profile {
    name: "LEA Probe",
    appearance: 0x0941,
    // Audio, a headset one wears
    class_of_device: 0x24_4404,
    // Call terminal, media receiver, broadcast receiver
    telephony_and_media_role: 0x002A,
    sink: Side {
        capabilities: &[
            &[
                0x01, 0x06, 0x00, 0x00, 0x00, 0x00, 0x13, 0x03, 0x01, 0xB4, 0x00, 0x02, 0x02, 0x13, 0x02, 0x03, 0x01,
                0x05, 0x04, 0x4B, 0x00, 0xBE, 0x00, 0x02, 0x05, 0x02, 0x14, 0x03, 0x01, 0x08, 0x00, 0x0F, 0xFF, 0x0A,
                0x00, 0x0B, 0x10, 0x01, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ],
            &[
                0x02, 0x06, 0x00, 0x00, 0x00, 0x00, 0x13, 0x03, 0x01, 0xB4, 0x00, 0x02, 0x02, 0x23, 0x02, 0x03, 0x01,
                0x05, 0x04, 0x1E, 0x00, 0x50, 0x00, 0x02, 0x05, 0x02, 0x04, 0x03, 0x01, 0x42, 0x02, 0x06, 0x00, 0x00,
                0x00, 0x00, 0x13, 0x03, 0x01, 0xB4, 0x00, 0x02, 0x02, 0x23, 0x02, 0x03, 0x01, 0x05, 0x04, 0x1E, 0x00,
                0xBE, 0x00, 0x02, 0x05, 0x02, 0x04, 0x03, 0x01, 0x84, 0x0D,
            ],
            &[0x01, 0xFF, 0x0A, 0x00, 0xFF, 0xFF, 0x00, 0x00],
            &[
                0x02, 0xFF, 0x0A, 0x00, 0x02, 0x00, 0x0D, 0x03, 0x01, 0x80, 0x00, 0x02, 0x03, 0x01, 0x05, 0x04, 0x14,
                0x00, 0xF4, 0x01, 0x14, 0x03, 0x01, 0x08, 0x00, 0x0F, 0xFF, 0x0A, 0x00, 0x0B, 0x12, 0x00, 0x00, 0x01,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0x0A, 0x00, 0x01, 0x00, 0x0D, 0x03, 0x01, 0x80, 0x82,
                0x02, 0x03, 0x01, 0x05, 0x04, 0x5A, 0x00, 0xD0, 0x07, 0x14, 0x03, 0x01, 0x84, 0x0D, 0x0F, 0xFF, 0x0A,
                0x00, 0x0B, 0x11, 0x00, 0x02, 0x28, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ],
        ],
        locations: 3,
        supported_contexts: 0x0FFF,
        available_contexts: 0x0FCF,
        endpoints: 4,
    },
    source: Side {
        capabilities: &[
            &[
                0x01, 0x06, 0x00, 0x00, 0x00, 0x00, 0x13, 0x03, 0x01, 0x04, 0x00, 0x02, 0x02, 0x13, 0x02, 0x03, 0x01,
                0x05, 0x04, 0x1E, 0x00, 0x28, 0x00, 0x02, 0x05, 0x02, 0x14, 0x03, 0x01, 0x08, 0x00, 0x0F, 0xFF, 0x0A,
                0x00, 0x0B, 0x10, 0x01, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ],
            &[
                0x02, 0x06, 0x00, 0x00, 0x00, 0x00, 0x13, 0x03, 0x01, 0x80, 0x00, 0x02, 0x02, 0x23, 0x02, 0x03, 0x01,
                0x05, 0x04, 0x4B, 0x00, 0x9B, 0x00, 0x02, 0x05, 0x02, 0x04, 0x03, 0x01, 0x40, 0x00, 0x06, 0x00, 0x00,
                0x00, 0x00, 0x13, 0x03, 0x01, 0x34, 0x00, 0x02, 0x02, 0x23, 0x02, 0x03, 0x01, 0x05, 0x04, 0x1E, 0x00,
                0x50, 0x00, 0x02, 0x05, 0x02, 0x04, 0x03, 0x01, 0x42, 0x02,
            ],
            &[0x01, 0xFF, 0x0A, 0x00, 0xFF, 0xFF, 0x00, 0x00],
            &[
                0x01, 0xFF, 0x0A, 0x00, 0x02, 0x00, 0x0D, 0x03, 0x01, 0x04, 0x00, 0x02, 0x03, 0x01, 0x05, 0x04, 0x14,
                0x00, 0xF4, 0x01, 0x14, 0x03, 0x01, 0x08, 0x00, 0x0F, 0xFF, 0x0A, 0x00, 0x0B, 0x12, 0x00, 0x00, 0x01,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ],
        ],
        locations: 3,
        supported_contexts: 0x0FFF,
        available_contexts: 0x024B,
        endpoints: 2,
    },
};

pub fn value(uuid: u16, properties: u8, value: Vec<u8>) -> Characteristic {
    Characteristic { uuid, properties, protected: false, value, descriptors: Vec::new() }
}

impl Profile {
    /// It then has nothing a source would wait for
    pub fn without_microphone(self) -> Profile {
        Profile { source: NOTHING, ..self }
    }

    /// The services that are the same for every profile, so that those after
    /// them are the only ones to move
    pub fn first_services(&self, name: &str) -> [Service; 3] {
        let access = vec![
            value(uuid::DEVICE_NAME, property::READ, name.into()),
            value(uuid::APPEARANCE, property::READ, self.appearance.to_le_bytes().into()),
        ];
        let role =
            value(uuid::TELEPHONY_AND_MEDIA_ROLE, property::READ, self.telephony_and_media_role.to_le_bytes().into());
        [
            Service { uuid: uuid::GENERIC_ACCESS, characteristics: access },
            Service { uuid: uuid::COMMON_AUDIO, characteristics: Vec::new() },
            Service { uuid: uuid::TELEPHONY_AND_MEDIA, characteristics: vec![role] },
        ]
    }

    pub fn capabilities(&self) -> Service {
        let told = |uuid, bytes: &[u8]| Characteristic {
            protected: true,
            ..value(uuid, property::READ | property::NOTIFY, bytes.into())
        };
        let mut characteristics = Vec::new();
        for (side, capabilities, locations) in [
            (&self.sink, uuid::SINK_CAPABILITIES, uuid::SINK_LOCATIONS),
            (&self.source, uuid::SOURCE_CAPABILITIES, uuid::SOURCE_LOCATIONS),
        ] {
            characteristics.extend(side.capabilities.iter().map(|records| told(capabilities, records)));
            if !side.capabilities.is_empty() {
                characteristics.push(told(locations, &side.locations.to_le_bytes()));
            }
        }
        characteristics.push(told(uuid::AVAILABLE_CONTEXTS, &self.contexts(|side| side.available_contexts)));
        characteristics.push(told(uuid::SUPPORTED_CONTEXTS, &self.contexts(|side| side.supported_contexts)));
        Service { uuid: uuid::PUBLISHED_CAPABILITIES, characteristics }
    }

    fn contexts(&self, of: impl Fn(&Side) -> u16) -> Vec<u8> {
        [&self.sink, &self.source].map(|side| of(side).to_le_bytes()).concat()
    }

    /// `classic`: it can be reached over BR/EDR, too
    pub fn advertising(&self, classic: bool) -> Vec<u8> {
        const SERVICE_DATA: u8 = 0x16;
        // Always discoverable. Then: BR/EDR and LE at once, or no BR/EDR
        let flags = if classic { 0x1A } else { 0x06 };
        let listed = [uuid::STREAM_CONTROL, uuid::TELEPHONY_AND_MEDIA].map(u16::to_le_bytes).concat();
        // 0: it does not ask anybody in particular to connect. No metadata
        let announce =
            |uuid: u16, more: &[u8]| data::field(SERVICE_DATA, &[&uuid.to_le_bytes()[..], &[0], more].concat());
        let contexts = [self.contexts(|side| side.available_contexts), vec![0]].concat();
        [
            data::field(FLAGS, &[flags]),
            data::field(APPEARANCE, &self.appearance.to_le_bytes()),
            data::field(SOME_16_BIT_SERVICES, &listed),
            announce(uuid::STREAM_CONTROL, &contexts),
            announce(uuid::COMMON_AUDIO, &[]),
        ]
        .concat()
    }

    pub fn scan_response(name: &str) -> Vec<u8> {
        data::field(NAME, name.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many bytes a list of records takes; None if it is no such list
    fn records(list: &[u8]) -> Option<usize> {
        let mut at = 1;
        for _ in 0..*list.first()? {
            // The codec, its capabilities, its metadata
            at += 5;
            at += 1 + usize::from(*list.get(at)?);
            at += 1 + usize::from(*list.get(at)?);
        }
        Some(at)
    }

    #[test]
    fn the_records_are_whole() {
        for name in NAMES {
            let profile = named(name).unwrap();
            for list in [profile.sink, profile.source].iter().flat_map(|side| side.capabilities) {
                assert_eq!(records(list), Some(list.len()), "{list:02x?}");
            }
        }
        assert_eq!(named("x"), None);
    }

    #[test]
    fn it_advertises_its_streams() {
        let profile = named(NAMES[0]).unwrap();
        let shown = profile.advertising(true);
        assert!(shown.len() <= 31);
        assert_eq!(shown[..13], [2, 1, 0x1A, 3, 0x19, 0x41, 9, 5, 2, 0x4E, 0x18, 0x55, 0x18]);
        assert_eq!(shown[13..], [9, 0x16, 0x4E, 0x18, 0, 0xCF, 0x0F, 0x4B, 2, 0, 4, 0x16, 0x53, 0x18, 0]);
        let shown = profile.without_microphone().advertising(false);
        assert_eq!((shown[2], &shown[18..22]), (6, &[0xCF, 0x0F, 0, 0][..]));
    }

    #[test]
    fn the_microphone_can_be_left_out() {
        let count = |p: Profile| p.capabilities().characteristics.len();
        let profile = named(NAMES[0]).unwrap();
        assert_eq!(count(profile.clone()), 4 + 1 + 4 + 1 + 2);
        assert_eq!(count(profile.without_microphone()), 4 + 1 + 2);
    }
}
