//! What a broadcaster says of itself: the announcements in its
//! advertisements (BAP 1.0.1, 3.7.2.1; PBP 1.0, 4) and the BASE in its
//! periodic advertising (BAP 3.7.2.2). Every length has to fit, to the last
//! byte.

use std::fmt;

pub mod uuid {
    pub const BASIC_AUDIO: u16 = 0x1851;
    pub const BROADCAST_AUDIO: u16 = 0x1852;
    pub const PUBLIC_BROADCAST: u16 = 0x1856;
}

const SERVICE_DATA: u8 = 0x16;
const BROADCAST_NAME: u8 = 0x30;
/// Of LC3 (Assigned Numbers, 2.11)
const LC3: u8 = 6;
/// PBP 1.0, 5.1: how long a name may be
const NAME_LENGTH: std::ops::RangeInclusive<usize> = 4..=128;
/// By their number in LC3's configuration (BAP 4.3.2, Assigned Numbers
/// 6.12.5.1)
const RATES: [u32; 13] =
    [8000, 11025, 16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000, 176_400, 192_000, 384_000];

/// What is wrong with it, in words
pub type Wrong = String;

fn take<'a>(data: &mut &'a [u8], length: usize, what: &str) -> Result<&'a [u8], Wrong> {
    let (taken, rest) =
        data.split_at_checked(length).ok_or_else(|| format!("{what}: {length} bytes, but {} are left", data.len()))?;
    *data = rest;
    Ok(taken)
}

fn byte(data: &mut &[u8], what: &str) -> Result<u8, Wrong> {
    take(data, 1, what).map(|b| b[0])
}

/// Bytes with their length in front
fn counted<'a>(data: &mut &'a [u8], what: &str) -> Result<&'a [u8], Wrong> {
    let length = byte(data, what)?;
    take(data, length.into(), what)
}

/// Type and value of each entry of a list with a length in front of each
fn entries<'a>(mut data: &'a [u8], what: &str) -> Result<Vec<(u8, &'a [u8])>, Wrong> {
    let mut entries = Vec::new();
    while !data.is_empty() {
        let entry = counted(&mut data, what)?;
        let (&kind, value) = entry.split_first().ok_or_else(|| format!("{what}: an entry without a type"))?;
        entries.push((kind, value));
    }
    Ok(entries)
}

fn number(value: &[u8], length: usize, what: &str) -> Result<u32, Wrong> {
    if value.len() != length {
        return Err(format!("{what} has {} bytes, not {length}", value.len()));
    }
    Ok(value.iter().rev().fold(0, |n, &b| n << 8 | u32::from(b)))
}

/// An advertisement of a broadcast
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    pub broadcast_id: u32,
    pub name: Option<String>,
    /// Bit 0: encrypted, 1: standard quality, 2: high quality
    pub features: Option<u8>,
    pub metadata: Metadata,
    /// It is a broadcast, but not as it should be
    pub wrong: Vec<Wrong>,
}

impl Announcement {
    /// None: no broadcast
    pub fn read(data: &[u8]) -> Result<Option<Announcement>, Wrong> {
        let fields = entries(data, "advertising data")?;
        let service = |uuid: u16| {
            let of = |(kind, value): &(u8, &[u8])| *kind == SERVICE_DATA && value.starts_with(&uuid.to_le_bytes());
            fields.iter().find(|f| of(f)).map(|(_, value)| value[2..].to_vec())
        };
        let Some(id) = service(uuid::BROADCAST_AUDIO) else { return Ok(None) };
        let mut wrong = Vec::new();
        let mut note = |what: Result<(), Wrong>| wrong.extend(what.err());
        let broadcast_id = number(&id, 3, "the Broadcast Audio Announcement");
        let name = fields.iter().find(|(kind, _)| *kind == BROADCAST_NAME).map(|(_, value)| *value);
        let text = name.and_then(|name| String::from_utf8(name.to_vec()).ok());
        note(match name {
            None => Err("no Broadcast Name".into()),
            Some(name) if text.is_none() => Err(format!("the Broadcast Name is not UTF-8: {name:02X?}")),
            Some(name) if !NAME_LENGTH.contains(&name.len()) => {
                Err(format!("the Broadcast Name has {} bytes, not 4 to 128", name.len()))
            }
            Some(_) => Ok(()),
        });
        let (mut features, mut metadata) = (None, Metadata::default());
        note(match service(uuid::PUBLIC_BROADCAST) {
            None => Err("no Public Broadcast Announcement".into()),
            Some(public) => (|| {
                let mut rest = public.as_slice();
                let what = "Public Broadcast Announcement";
                features = Some(byte(&mut rest, what)?);
                metadata = Metadata::read(counted(&mut rest, what)?, what)?;
                if rest.is_empty() { Ok(()) } else { Err(format!("{what}: {} bytes too many", rest.len())) }
            })(),
        });
        let broadcast_id = broadcast_id.unwrap_or_else(|e| {
            wrong.push(e);
            0
        });
        Ok(Some(Announcement { broadcast_id, name: text, features, metadata, wrong }))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata(Vec<(u8, Vec<u8>)>);

impl Metadata {
    fn read(data: &[u8], what: &str) -> Result<Metadata, Wrong> {
        let entries = entries(data, &format!("{what} metadata"))?;
        Ok(Metadata(entries.into_iter().map(|(kind, value)| (kind, value.to_vec())).collect()))
    }
}

impl fmt::Display for Metadata {
    /// As `streaming contexts 0x0004; program info "Front"`
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return f.write_str("none");
        }
        for (i, (kind, value)) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str("; ")?;
            }
            // Assigned Numbers, 6.12.6
            match (kind, value.as_slice(), std::str::from_utf8(value)) {
                (1, &[low, high], _) => write!(f, "preferred contexts 0x{:04X}", u16::from_le_bytes([low, high]))?,
                (2, &[low, high], _) => write!(f, "streaming contexts 0x{:04X}", u16::from_le_bytes([low, high]))?,
                (3, _, Ok(text)) => write!(f, "program info \"{text}\"")?,
                (4, _, Ok(text)) => write!(f, "language \"{text}\"")?,
                _ => write!(f, "type {kind}: {value:02X?}")?,
            }
        }
        Ok(())
    }
}

/// The configuration of LC3, as far as it is given at one level of a BASE
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Configuration {
    rate: Option<u32>,
    frame_us: Option<u32>,
    allocation: Option<u32>,
    octets: Option<u32>,
    blocks: Option<u32>,
}

impl Configuration {
    fn read(data: &[u8], what: &str) -> Result<Configuration, Wrong> {
        let mut c = Configuration::default();
        for (kind, value) in entries(data, what)? {
            match kind {
                1 => {
                    let index = number(value, 1, what)?;
                    let rate = index.checked_sub(1).and_then(|i| RATES.get(i as usize));
                    c.rate = Some(*rate.ok_or_else(|| format!("{what}: sampling frequency {index}"))?);
                }
                2 => {
                    c.frame_us = Some(match number(value, 1, what)? {
                        0 => 7500,
                        1 => 10_000,
                        other => return Err(format!("{what}: frame duration {other}")),
                    });
                }
                3 => c.allocation = Some(number(value, 4, what)?),
                4 => c.octets = Some(number(value, 2, what)?),
                5 => c.blocks = Some(number(value, 1, what)?),
                other => return Err(format!("{what}: an entry of the unknown type {other}")),
            }
        }
        Ok(c)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    pub index: u8,
    /// Its own one, or that of its subgroup
    pub allocation: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subgroup {
    codec: [u8; 5],
    configuration: Configuration,
    metadata: Metadata,
    pub streams: Vec<Stream>,
}

/// Broadcast Audio Source Endpoint: what the streams carry
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    pub presentation_delay_us: u32,
    pub subgroups: Vec<Subgroup>,
}

impl Base {
    /// The service data of the Basic Audio Announcement in the data of
    /// periodic advertising; None: there is none
    pub fn find(data: &[u8]) -> Result<Option<Vec<u8>>, Wrong> {
        let uuid = uuid::BASIC_AUDIO.to_le_bytes();
        let fields = entries(data, "periodic advertising data")?;
        let of = |(kind, value): &(u8, &[u8])| *kind == SERVICE_DATA && value.starts_with(&uuid);
        Ok(fields.into_iter().find(of).map(|(_, value)| value[2..].to_vec()))
    }

    pub fn read(mut data: &[u8]) -> Result<Base, Wrong> {
        let data = &mut data;
        let presentation_delay_us = number(take(data, 3, "BASE")?, 3, "presentation delay")?;
        let count = byte(data, "BASE")?;
        let mut subgroups = Vec::new();
        for i in 1..=count {
            let what = format!("BASE subgroup {i}");
            let streams = byte(data, &what)?;
            if streams == 0 {
                return Err(format!("{what} has no stream"));
            }
            let codec: [u8; 5] = take(data, 5, &what)?.try_into().expect("as long as asked for");
            let configuration = Configuration::read(counted(data, &what)?, &what)?;
            let metadata = Metadata::read(counted(data, &what)?, &what)?;
            let mut subgroup = Subgroup { codec, configuration, metadata, streams: Vec::new() };
            for _ in 0..streams {
                let index = byte(data, &what)?;
                let what = format!("{what} BIS {index}");
                if !(1..=31).contains(&index) {
                    return Err(format!("{what}: no number of a stream"));
                }
                let own = Configuration::read(counted(data, &what)?, &what)?;
                let allocation = own.allocation.or(configuration.allocation);
                subgroup.streams.push(Stream { index, allocation });
            }
            subgroups.push(subgroup);
        }
        if count == 0 {
            return Err("BASE without a subgroup".into());
        }
        if !data.is_empty() {
            return Err(format!("BASE has {} bytes after its last subgroup", data.len()));
        }
        Ok(Base { presentation_delay_us, subgroups })
    }

    /// One line for the BASE, for each subgroup and for each stream
    pub fn lines(&self) -> Vec<String> {
        let shown = |n: Option<u32>| n.map_or("?".to_string(), |n| n.to_string());
        let count = self.subgroups.len();
        let mut lines =
            vec![format!("BASE: presentation delay {} us, {count} subgroup(s)", self.presentation_delay_us)];
        for (i, s) in self.subgroups.iter().enumerate() {
            let codec = if s.codec == [LC3, 0, 0, 0, 0] { "LC3".into() } else { format!("codec {:02X?}", s.codec) };
            let c = s.configuration;
            lines.push(format!(
                "BASE subgroup {}: {codec}, {} Hz, {} us, {} octets, {} block(s) per SDU, metadata {}, {} BIS",
                i + 1,
                shown(c.rate),
                shown(c.frame_us),
                shown(c.octets),
                c.blocks.unwrap_or(1),
                s.metadata,
                s.streams.len()
            ));
            lines.extend(s.streams.iter().map(|stream| {
                let allocation = stream.allocation.map_or("none".into(), |a| format!("0x{a:x}"));
                format!("BASE BIS {}: allocation {allocation}", stream.index)
            }));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(kind: u8, value: &[u8]) -> Vec<u8> {
        [&[value.len() as u8 + 1, kind][..], value].concat()
    }

    fn service(uuid: u16, value: &[u8]) -> Vec<u8> {
        field(SERVICE_DATA, &[&uuid.to_le_bytes()[..], value].concat())
    }

    /// 48 kHz, 10 ms, 120 octets
    const LC3_48_2: [u8; 10] = [2, 1, 8, 2, 2, 1, 3, 4, 120, 0];

    fn base() -> Vec<u8> {
        let label = field(3, b"Front");
        let metadata = [&field(2, &[4, 0])[..], &label].concat();
        let mut base = vec![0x40, 0x9C, 0, 2];
        // Front left and right with a location each
        base.extend([&[2, 6, 0, 0, 0, 0, 10][..], &LC3_48_2, &[metadata.len() as u8], &metadata].concat());
        base.extend([1, 6, 5, 3, 1, 0, 0, 0, 2, 6, 5, 3, 2, 0, 0, 0]);
        // One without
        base.extend([&[1, 6, 0, 0, 0, 0, 10][..], &LC3_48_2, &[0, 3, 0]].concat());
        base
    }

    #[test]
    fn a_base_is_told_in_lines() {
        let data = service(uuid::BASIC_AUDIO, &base());
        let base = Base::read(&Base::find(&data).unwrap().unwrap()).unwrap();
        assert_eq!(
            base.lines(),
            [
                "BASE: presentation delay 40000 us, 2 subgroup(s)",
                "BASE subgroup 1: LC3, 48000 Hz, 10000 us, 120 octets, 1 block(s) per SDU, \
                 metadata streaming contexts 0x0004; program info \"Front\", 2 BIS",
                "BASE BIS 1: allocation 0x1",
                "BASE BIS 2: allocation 0x2",
                "BASE subgroup 2: LC3, 48000 Hz, 10000 us, 120 octets, 1 block(s) per SDU, metadata none, 1 BIS",
                "BASE BIS 3: allocation none",
            ]
        );
        assert_eq!(Base::find(&field(9, b"BC")), Ok(None));
    }

    #[test]
    fn a_base_has_to_fit() {
        let good = base();
        // Cut anywhere, or one byte too long
        assert!((0..good.len()).all(|n| Base::read(&good[..n]).is_err()));
        assert!(Base::read(&[&good[..], &[0]].concat()).unwrap_err().contains("1 bytes after"));
        assert!(Base::read(&[0, 0, 0, 0]).is_err(), "no subgroup");
        assert!(Base::read(&[0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]).is_err(), "no stream");
    }

    fn advertisement(name: &[u8], public: &[u8]) -> Vec<u8> {
        let id = service(uuid::BROADCAST_AUDIO, &[0x56, 0x34, 0x12]);
        [id, field(BROADCAST_NAME, name), service(uuid::PUBLIC_BROADCAST, public)].concat()
    }

    #[test]
    fn an_announcement_is_read() {
        let of = |data: &[u8]| Announcement::read(data).unwrap().unwrap();
        let good = of(&advertisement(b"BlueCaster", &[4, 0]));
        let expected = Announcement {
            broadcast_id: 0x12_3456,
            name: Some("BlueCaster".into()),
            features: Some(4),
            metadata: Metadata::default(),
            wrong: vec![],
        };
        assert_eq!(good, expected);
        assert_eq!(Announcement::read(&field(9, b"BC")), Ok(None));
        assert!(Announcement::read(&[9, 9, b'x']).is_err());
        for (name, public) in [
            (&b"BC"[..], &[4, 0][..]),
            (&[0xFF; 4], &[4, 0]),
            (b"BlueCaster", &[4]),
            (b"BlueCaster", &[4, 1]),
            (b"BlueCaster", &[4, 0, 0]),
        ] {
            assert_eq!(of(&advertisement(name, public)).wrong.len(), 1, "{name:?} {public:?}");
        }
        let short = of(&service(uuid::BROADCAST_AUDIO, &[1, 2]));
        assert_eq!(short.wrong.len(), 3, "{:?}", short.wrong);
    }
}
