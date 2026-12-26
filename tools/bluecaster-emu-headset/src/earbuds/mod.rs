//! The services of the makers' apps, with which a setting of the earbuds can
//! be read and written. No Bluetooth here: bytes in, lines and [`Act`]s out.
//!
//! They answer as `tools/emu/emu_sink.py` does, and nothing more.

mod airpods;
mod earfun;
mod huawei;
mod nothing;
mod oppo;
mod sony;
mod soundcore;
mod vivo;

use std::time::Duration;

use bluecaster_emu_host::sdp::Element;

use crate::codecs::Codec;
use crate::description::Maker;

/// What the earbuds do, in this order
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Send(Vec<u8>),
    /// With a line for the log once it is sent
    SendThenSay(Vec<u8>, &'static str),
    After(Duration, Box<Act>),
    /// [`Earbuds::woken`] says what is done now
    Wake,
    /// The link ends
    Disconnect,
    /// The control channel closes
    Close,
    /// The link ends, and pages get no answer until they have started again
    RestartAfter(Duration),
    /// They advertise LE Audio from now on
    AdvertiseLeAudio,
}

/// Lines for the log, and what is done
#[derive(Debug, Default)]
pub struct Out {
    pub lines: Vec<String>,
    pub acts: Vec<Act>,
}

impl Out {
    fn say(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    fn send(&mut self, bytes: Vec<u8>) {
        self.acts.push(Act::Send(bytes));
    }

    fn later(&mut self, after: Duration, act: Act) {
        self.acts.push(Act::After(after, Box::new(act)));
    }
}

/// Where the service is
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// An RFCOMM channel, listed under this UUID
    Serial { service: Element, handle: u32 },
    /// An RFCOMM channel that SDP does not list
    Unlisted(u8),
    /// An L2CAP channel
    Channel(u16),
    /// The earbuds open an L2CAP channel to this PSM themselves
    OwnChannel(u16),
}

/// The earbuds' side of a maker's protocol
pub trait Earbuds: Send {
    /// The name in the log
    fn name(&self) -> &'static str;

    fn place(&self) -> Place;

    /// Whether a setting puts this codec on the list, or takes it off. None:
    /// no setting is about it
    fn lists(&self, _codec: Codec) -> Option<bool> {
        None
    }

    /// Whether LHDC V5 has its limit of 400 kbps
    fn limits_lhdc(&self) -> bool {
        false
    }

    /// A classic link came up
    fn linked(&mut self) {}

    /// The classic link ended
    fn unlinked(&mut self, _out: &mut Out) {}

    /// The control channel opened
    fn opened(&mut self, out: &mut Out) {
        out.say(format!("{} control channel open", self.name()));
    }

    fn closed(&mut self, _out: &mut Out) {}

    /// The time of an [`Act::Wake`] has come
    fn woken(&mut self, _out: &mut Out) {}

    fn data(&mut self, bytes: &[u8], out: &mut Out);
}

pub fn earbuds(maker: &Maker) -> Box<dyn Earbuds> {
    match maker {
        Maker::Huawei(rules) => Box::new(huawei::Huawei::new(rules.clone())),
        Maker::Oppo(rules) => Box::new(oppo::Oppo::new(rules.clone())),
        Maker::Vivo(rules) => Box::new(vivo::Vivo::new(rules.clone())),
        Maker::Sony(rules) => Box::new(sony::Sony::new(rules.clone())),
        Maker::Nothing(rules) => Box::new(nothing::Nothing::new(rules.clone())),
        Maker::Soundcore(rules) => Box::new(soundcore::Soundcore::new(rules.clone())),
        Maker::Earfun(rules) => Box::new(earfun::Earfun::new(rules.clone())),
        Maker::Airpods(rules) => Box::new(airpods::Airpods::new(rules.clone())),
    }
}

/// How long some earbuds go on after a write before the link or channel ends
const BEFORE_THE_END: Duration = Duration::from_millis(200);

/// The serial port service
const SERIAL_PORT: Element = Element::Uuid(0x1101);

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, b| sum.wrapping_add(*b))
}

/// A long UUID, as it is written
fn long_uuid(text: &str) -> Element {
    let digits: String = text.split('-').collect();
    let number = u128::from_str_radix(&digits, 16).expect("a UUID of this program");
    Element::LongUuid(number.to_be_bytes())
}

/// A packet of the chip maker's protocol which vivo's and EarFun's earbuds
/// speak: version, length, vendor and command
fn chip_packet(version: u8, vendor: u16, command: u16, payload: &[u8]) -> Vec<u8> {
    let (vendor, command) = (vendor.to_be_bytes(), command.to_be_bytes());
    [&[0xFF, version, 0, payload.len() as u8][..], &vendor, &command, payload].concat()
}

/// Takes the next such packet from what arrived: vendor, command, payload
fn take_chip_packet(buffer: &mut Vec<u8>) -> Option<(u16, u16, Vec<u8>)> {
    const HEADER: usize = 8;
    let &[_, _, _, length, a, b, c, d, ..] = buffer.as_slice() else { return None };
    let end = HEADER + usize::from(length);
    if buffer.len() < end {
        return None;
    }
    let packet: Vec<u8> = buffer.drain(..end).collect();
    Some((u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]), packet[HEADER..].to_vec()))
}

/// What the earbuds do when these bytes arrive
#[cfg(test)]
fn tell(earbuds: &mut dyn Earbuds, bytes: &[u8]) -> Out {
    let mut out = Out::default();
    earbuds.data(bytes, &mut out);
    out
}
