//! The headphones' SDP records.

use bluecaster_emu_host::sdp::{Element, Record, attribute, uuid};

use crate::description::{DeviceId, VoiceCodec};

const AUDIO_SINK: u16 = 0x110B;
const ADVANCED_AUDIO: u16 = 0x110D;
const PNP_INFORMATION: u16 = 0x1200;
const SDP: u16 = 0x0001;
const AVDTP: u16 = 0x0019;
const AVCTP: u16 = 0x0017;
const REMOTE_CONTROL_TARGET: u16 = 0x110C;
const REMOTE_CONTROL: u16 = 0x110E;
const REMOTE_CONTROLLER: u16 = 0x110F;
const HANDS_FREE: u16 = 0x111E;
const GENERIC_AUDIO: u16 = 0x1203;
const SUPPORTED_FEATURES: u16 = 0x0311;

fn list<const N: usize>(elements: [Element; N]) -> Element {
    Element::Sequence(elements.into())
}

pub fn audio_sink() -> Record {
    let version = Element::U16(0x0103);
    let protocols =
        list([list([Element::Uuid(uuid::L2CAP), Element::U16(AVDTP)]), list([Element::Uuid(AVDTP), version.clone()])]);
    Record::from([
        (attribute::SERVICE_CLASSES, list([Element::Uuid(AUDIO_SINK)])),
        (attribute::PROTOCOLS, protocols),
        (attribute::BROWSE_GROUPS, list([Element::Uuid(uuid::PUBLIC_BROWSE_ROOT)])),
        (attribute::PROFILES, list([list([Element::Uuid(ADVANCED_AUDIO), version])])),
    ])
}

fn remote_control(classes: Element, features: u16) -> Record {
    let protocols = list([
        list([Element::Uuid(uuid::L2CAP), Element::U16(AVCTP)]),
        list([Element::Uuid(AVCTP), Element::U16(0x0104)]),
    ]);
    Record::from([
        (attribute::SERVICE_CLASSES, classes),
        (attribute::PROTOCOLS, protocols),
        (attribute::BROWSE_GROUPS, list([Element::Uuid(uuid::PUBLIC_BROWSE_ROOT)])),
        (attribute::PROFILES, list([list([Element::Uuid(REMOTE_CONTROL), Element::U16(0x0106)])])),
        (SUPPORTED_FEATURES, Element::U16(features)),
    ])
}

/// AVRCP 1.6: they have buttons (category 1)...
pub fn buttons() -> Record {
    remote_control(list([Element::Uuid(REMOTE_CONTROL), Element::Uuid(REMOTE_CONTROLLER)]), 0x0001)
}

/// ...and take commands themselves (categories 1 and 2, player settings)
pub fn commanded() -> Record {
    remote_control(list([Element::Uuid(REMOTE_CONTROL_TARGET)]), 0x0023)
}

/// HFP 1.8
pub fn hands_free(channel: u8, codec: VoiceCodec) -> Record {
    const VOLUME: u16 = 1 << 4;
    const WIDE_BAND: u16 = 1 << 5;
    let wide_band = if codec == VoiceCodec::Cvsd { 0 } else { WIDE_BAND };
    let mut record = serial(Element::Uuid(HANDS_FREE), channel);
    record.insert(attribute::SERVICE_CLASSES, list([Element::Uuid(HANDS_FREE), Element::Uuid(GENERIC_AUDIO)]));
    record.insert(attribute::PROFILES, list([list([Element::Uuid(HANDS_FREE), Element::U16(0x0108)])]));
    record.insert(SUPPORTED_FEATURES, Element::U16(VOLUME | wide_band));
    record
}

/// A maker's service on an RFCOMM channel
pub fn serial(service: Element, channel: u8) -> Record {
    let protocols =
        list([list([Element::Uuid(uuid::L2CAP)]), list([Element::Uuid(uuid::RFCOMM), Element::U8(channel)])]);
    Record::from([
        (attribute::SERVICE_CLASSES, list([service])),
        (attribute::PROTOCOLS, protocols),
        (attribute::BROWSE_GROUPS, list([Element::Uuid(uuid::PUBLIC_BROWSE_ROOT)])),
    ])
}

/// Device ID 1.3: who made the device. `protocols`: whether it names them
pub fn device_id(id: DeviceId, protocols: bool) -> Record {
    let mut record = Record::from([
        (attribute::SERVICE_CLASSES, list([Element::Uuid(PNP_INFORMATION)])),
        (0x0200, Element::U16(0x0103)), // version of the specification
        (0x0201, Element::U16(id.vendor)),
        (0x0202, Element::U16(id.product)),
        (0x0203, Element::U16(0x0100)), // version of the product
        (0x0204, Element::Bool(true)),  // the only record of its kind
        (0x0205, Element::U16(id.source)),
    ]);
    if protocols {
        let protocols = list([list([Element::Uuid(uuid::L2CAP), Element::U16(SDP)]), list([Element::Uuid(SDP)])]);
        record.insert(attribute::PROTOCOLS, protocols);
    }
    record
}
