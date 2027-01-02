//! What the emulated devices are: their HID report descriptors, input
//! reports and service records.

use bluecaster_emu_host::sdp::{Element, Record, attribute, uuid};

/// Keyboard (ID 1: modifiers, a reserved byte, six keys; output: five lights
/// and three bits of padding), mouse (ID 2: five buttons, X and Y in 16 bits,
/// wheel) and media keys (ID 3: volume up, volume down, mute, play/pause)
#[rustfmt::skip]
pub const KEYBOARD_AND_MOUSE: &[u8] = &[
    0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x85, 0x01,
    0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02,
    0x95, 0x01, 0x75, 0x08, 0x81, 0x01,
    0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x05, 0x07, 0x19, 0x00, 0x2A, 0xFF, 0x00, 0x81, 0x00,
    0x05, 0x08, 0x19, 0x01, 0x29, 0x05, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x05, 0x91, 0x02,
    0x95, 0x01, 0x75, 0x03, 0x91, 0x01,
    0xC0,
    0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x85, 0x02, 0x09, 0x01, 0xA1, 0x00,
    0x05, 0x09, 0x19, 0x01, 0x29, 0x05, 0x15, 0x00, 0x25, 0x01, 0x95, 0x05, 0x75, 0x01, 0x81, 0x02,
    0x95, 0x01, 0x75, 0x03, 0x81, 0x01,
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x16, 0x01, 0x80, 0x26, 0xFF, 0x7F, 0x75, 0x10, 0x95, 0x02, 0x81, 0x06,
    0x09, 0x38, 0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06,
    0xC0, 0xC0,
    0x05, 0x0C, 0x09, 0x01, 0xA1, 0x01, 0x85, 0x03,
    0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x04, 0x09, 0xE9, 0x09, 0xEA, 0x09, 0xE2, 0x09, 0xCD, 0x81, 0x02,
    0x95, 0x01, 0x75, 0x04, 0x81, 0x01,
    0xC0,
];

/// Gamepad (ID 4): 16 buttons, a hat switch of eight directions (8: none)
/// and four bits of padding, two sticks and two triggers of 8 bits each. Its
/// maker's own: a feature of four bytes (ID 5) and an output of two (ID 6)
#[rustfmt::skip]
pub const GAMEPAD: &[u8] = &[
    0x05, 0x01, 0x09, 0x05, 0xA1, 0x01, 0x85, 0x04,
    0x05, 0x09, 0x19, 0x01, 0x29, 0x10, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x10, 0x81, 0x02,
    0x05, 0x01, 0x09, 0x39, 0x15, 0x00, 0x25, 0x07, 0x35, 0x00, 0x46, 0x3B, 0x01, 0x65, 0x14,
    0x75, 0x04, 0x95, 0x01, 0x81, 0x42,
    0x65, 0x00, 0x75, 0x04, 0x95, 0x01, 0x81, 0x01,
    0x09, 0x30, 0x09, 0x31, 0x09, 0x32, 0x09, 0x35, 0x15, 0x81, 0x25, 0x7F, 0x35, 0x00, 0x45, 0x00,
    0x75, 0x08, 0x95, 0x04, 0x81, 0x02,
    0x05, 0x02, 0x09, 0xC5, 0x09, 0xC4, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x75, 0x08, 0x95, 0x02, 0x81, 0x02,
    0x06, 0x00, 0xFF, 0x85, 0x05, 0x09, 0x01, 0x95, 0x04, 0xB1, 0x02,
    0x85, 0x06, 0x09, 0x02, 0x95, 0x02, 0x91, 0x02,
    0xC0,
];

/// The input reports over LE: ID and length without it
pub const LE_REPORTS: [(u8, usize); 3] = [(1, 8), (2, 6), (3, 1)];

/// The same of the gamepad, and its other reports
pub const LE_GAMEPAD_REPORTS: [(u8, usize); 1] = [(4, 9)];
pub const GAMEPAD_FEATURE: u8 = 5;
pub const GAMEPAD_FEATURE_DATA: [u8; 4] = [0x0A, 0x0B, 0x0C, 0x0D];
pub const GAMEPAD_OUTPUT: u8 = 6;
/// The gamepad's Device ID over LE: as in [`device_id_record`]
pub const PNP_ID: [u8; 7] = [2, 0x09, 0x12, 0x01, 0x00, 0x00, 0x01];

pub fn keyboard(modifiers: u8, keys: &[u8]) -> Vec<u8> {
    let mut report = [&[1, modifiers, 0], keys].concat();
    report.resize(9, 0);
    report
}

pub fn mouse(buttons: u8, dx: i16, dy: i16, wheel: i8) -> Vec<u8> {
    let ([a, b], [c, d]) = (dx.to_le_bytes(), dy.to_le_bytes());
    vec![2, buttons, a, b, c, d, wheel as u8]
}

pub fn media(keys: u8) -> Vec<u8> {
    vec![3, keys]
}

pub const CONTROL_PSM: u16 = 0x11;
pub const INTERRUPT_PSM: u16 = 0x13;

pub const HID_RECORD: u32 = 0x0001_0002;
pub const OBJECT_PUSH_RECORD: u32 = 0x0001_0003;
pub const DEVICE_ID_RECORD: u32 = 0x0001_0004;

fn sequence(elements: impl IntoIterator<Item = Element>) -> Element {
    Element::Sequence(elements.into_iter().collect())
}

fn uuids(uuids: &[u16]) -> Element {
    sequence(uuids.iter().map(|u| Element::Uuid(*u)))
}

/// The record of a HID device (HID profile 1.1, 5.3.4). `subclass`: from the
/// class of device.
pub fn hid_record(name: &str, subclass: u8, descriptor: &[u8]) -> Record {
    let protocols = |psm| sequence([sequence([Element::Uuid(uuid::L2CAP), Element::U16(psm)]), uuids(&[uuid::HIDP])]);
    let report_descriptor = sequence([Element::U8(0x22), Element::Text(descriptor.to_vec())]);
    let yes = Element::Bool(true);
    Record::from([
        (attribute::SERVICE_CLASSES, uuids(&[uuid::HUMAN_INTERFACE_DEVICE])),
        (attribute::PROTOCOLS, protocols(CONTROL_PSM)),
        (attribute::BROWSE_GROUPS, uuids(&[uuid::PUBLIC_BROWSE_ROOT])),
        // English, UTF-8, names from 0x0100 on
        (attribute::LANGUAGES, sequence([0x656E, 0x006A, 0x0100].map(Element::U16))),
        (
            attribute::PROFILES,
            sequence([sequence([Element::Uuid(uuid::HUMAN_INTERFACE_DEVICE), Element::U16(0x0101)])]),
        ),
        (attribute::MORE_PROTOCOLS, sequence([protocols(INTERRUPT_PSM)])),
        (attribute::NAME, Element::text(name)),
        (0x0201, Element::U16(0x0111)), // parser version
        (0x0202, Element::U8(subclass)),
        (0x0203, Element::U8(0)), // country
        (0x0204, yes.clone()),    // virtual cable
        (0x0205, yes.clone()),    // connects on its own
        (0x0206, sequence([report_descriptor])),
        (0x0207, sequence([sequence([0x0409, 0x0100].map(Element::U16))])),
        (0x020B, Element::U16(0x0100)), // profile version
        (0x020C, Element::U16(0x0C80)), // supervision timeout
        (0x020D, yes.clone()),          // normally connectable
        (0x020E, yes),                  // boot device
    ])
}

/// Device ID 1.3: a product of nobody's (0x1209 is pid.codes, 0x0001 its
/// number for tests)
pub fn device_id_record() -> Record {
    const PNP_INFORMATION: u16 = 0x1200;
    Record::from([
        (attribute::SERVICE_CLASSES, uuids(&[PNP_INFORMATION])),
        (attribute::BROWSE_GROUPS, uuids(&[uuid::PUBLIC_BROWSE_ROOT])),
        (0x0200, Element::U16(0x0103)), // version of the specification
        (0x0201, Element::U16(0x1209)),
        (0x0202, Element::U16(0x0001)),
        (0x0203, Element::U16(0x0100)), // version of the product
        (0x0204, Element::Bool(true)),  // the only record of its kind
        (0x0205, Element::U16(2)),      // the vendor is a USB one
    ])
}

/// The record of the receiving side of Object Push
pub fn object_push_record(channel: u8) -> Record {
    Record::from([
        (attribute::SERVICE_CLASSES, uuids(&[uuid::OBJECT_PUSH])),
        (
            attribute::PROTOCOLS,
            sequence([
                uuids(&[uuid::L2CAP]),
                sequence([Element::Uuid(uuid::RFCOMM), Element::U8(channel)]),
                uuids(&[uuid::OBEX]),
            ]),
        ),
        (attribute::BROWSE_GROUPS, uuids(&[uuid::PUBLIC_BROWSE_ROOT])),
        (attribute::PROFILES, sequence([sequence([Element::Uuid(uuid::OBJECT_PUSH), Element::U16(0x0100)])])),
        (attribute::NAME, Element::text("BlueCaster Debug Object Push")),
        // Any type of object
        (0x0303, sequence([Element::U8(0xFF)])),
    ])
}
