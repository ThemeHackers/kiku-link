//! A hearing aid as "Audio Streaming for Hearing Aids" describes it
//! (<https://source.android.com/docs/core/connect/bluetooth/asha>): a GATT
//! service to start and stop the audio, which comes over an L2CAP channel
//! with credits. What happens is told in lines, which the tests look for.

use std::fs::File;
use std::io::Write;
use std::time::{Duration, Instant};

use bluecaster_emu_host::data::{self, FLAGS, NAME};
use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::runtime::Application;
use bluecaster_emu_host::{
    Address, Advertising, ChannelId, Config, Event, Host, Identity, IoCapability, LeChannelLimits, Link, OwnAddress,
    PairingRules, Uuid,
};

const SERVICE: u16 = 0xFDF0;
const READ_ONLY_PROPERTIES: u128 = 0x6333651E_C481_4A3E_9169_7C902AAD37BB;
const AUDIO_CONTROL_POINT: u128 = 0xF0D4DE7E_4A88_476C_9D9F_1937B0996CC0;
const AUDIO_STATUS: u128 = 0x38663F1A_E711_4CAC_B641_326B56404837;
const VOLUME: u128 = 0x00E4CA9E_AB14_41E4_8823_F9E70C7E91DF;
const LE_PSM_OUT: u128 = 0x2D410339_82B6_42AA_B34E_E2E01DF8CC1A;

const PROTOCOL_VERSION: u8 = 1;
/// The maker, then the set: the same on both sides
const HI_SYNC_ID: [u8; 8] = [0xA2, 0xD0, 0, 0, 0, 0, 0, 1];
/// The first four bytes of it are advertised
const TRUNCATED: usize = 4;
/// The bit of the codec G.722 at 16 kHz
const G722: u16 = 1 << 1;

const PSM: u16 = 0x0080;
/// A sequence counter and 20 ms of G.722
const SDU: usize = 161;
/// The least the description asks for: 167 bytes and 8 credits
const CHANNEL: LeChannelLimits = LeChannelLimits { mtu: 167, mps: 167, credits: 8 };
/// 20 ms, in 1.25 ms
const INTERVAL: u16 = 16;

const STATUS_OK: u8 = 0;
const DISCOVERABLE: u8 = 0x06;
const SERVICE_LIST: u8 = 0x03;
const SERVICE_DATA: u8 = 0x16;
const USER_ENDED: u8 = 0x13;

mod opcode {
    pub const START: u8 = 1;
    pub const STOP: u8 = 2;
    pub const STATUS: u8 = 3;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Description {
    pub side: Side,
    /// There is one for the other ear, too
    pub pair: bool,
    /// It advertises with private addresses, a new one each time
    pub privacy: bool,
    pub render_delay_ms: u16,
}

impl Description {
    /// Side and pair, as they are read and advertised
    fn capabilities(&self) -> u8 {
        u8::from(self.side == Side::Right) | u8::from(self.pair) << 1
    }

    fn properties(&self) -> Vec<u8> {
        const CHANNELS_WITH_CREDITS: u8 = 1;
        let [low, high] = self.render_delay_ms.to_le_bytes();
        let [codecs, more] = G722.to_le_bytes();
        let head = [PROTOCOL_VERSION, self.capabilities()];
        [&head[..], &HI_SYNC_ID, &[CHANNELS_WITH_CREDITS, low, high, 0, 0, codecs, more]].concat()
    }

    fn advertising(&self) -> Advertising {
        let [low, high] = SERVICE.to_le_bytes();
        let own = [low, high, PROTOCOL_VERSION, self.capabilities()];
        let name = format!("BC ASHA {}", if self.side == Side::Left { "L" } else { "R" });
        let data = [
            data::field(FLAGS, &[DISCOVERABLE]),
            data::field(SERVICE_DATA, &[&own, &HI_SYNC_ID[..TRUNCATED]].concat()),
            data::field(SERVICE_LIST, &[low, high]),
            data::field(NAME, name.as_bytes()),
        ]
        .concat();
        let own = if self.privacy { OwnAddress::Private } else { OwnAddress::Public };
        Advertising { own, data, scan_response: Vec::new() }
    }
}

pub fn config(description: &Description) -> Config {
    // Without private addresses there is no key to tell them by
    let key = if description.privacy { [0xA5 ^ description.capabilities(); 16] } else { [0; 16] };
    Config {
        name: "BC ASHA".into(),
        class_of_device: 0,
        pairing: PairingRules { io: IoCapability::NoInputNoOutput, protected: false, bonding: true },
        identity: Identity { address: None, key },
    }
}

/// The handles of the values that change or are written
#[derive(Default)]
struct Handles {
    control_point: u16,
    status: u16,
    volume: u16,
}

/// What came over the channel since the start
#[derive(Debug, Default, PartialEq, Eq)]
struct Counts {
    frames: u32,
    /// Gaps of the sequence counter
    lost: u32,
    /// SDUs of another size
    bad: u32,
    next: Option<u8>,
}

impl Counts {
    /// The G.722 of an SDU
    fn add<'a>(&mut self, sdu: &'a [u8]) -> Option<&'a [u8]> {
        let (&sequence, audio) = sdu.split_first().filter(|_| sdu.len() == SDU).or_else(|| {
            self.bad += 1;
            None
        })?;
        self.lost += u32::from(sequence.wrapping_sub(self.next.unwrap_or(sequence)));
        self.next = Some(sequence.wrapping_add(1));
        self.frames += 1;
        Some(audio)
    }
}

/// It goes away once while it plays, and comes back
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Leave {
    /// How long after its start
    pub after: Duration,
    /// How long it cannot be found then
    pub away: Duration,
}

pub struct Aid {
    description: Description,
    leave: Option<Leave>,
    /// It is turned off after it was stopped once
    off_after_stop: bool,
    off: bool,
    /// When it leaves
    leaves_at: Option<Instant>,
    /// When it can be found again
    back_at: Option<Instant>,
    handles: Handles,
    channel: Option<ChannelId>,
    counts: Counts,
    audio: Option<File>,
    /// The interval of the link when it came up
    interval: u16,
}

impl Aid {
    pub fn new(description: Description, audio: Option<File>, leave: Option<Leave>, off_after_stop: bool) -> Aid {
        let (handles, counts) = (Handles::default(), Counts::default());
        let (leaves_at, back_at, off) = (None, None, false);
        Aid {
            description,
            leave,
            off_after_stop,
            off,
            leaves_at,
            back_at,
            handles,
            channel: None,
            counts,
            audio,
            interval: 0,
        }
    }

    /// What is due by now, called again and again
    pub fn on_time(&mut self, host: &mut Host) {
        let due = |at: &mut Instant| *at <= Instant::now();
        if self.leaves_at.take_if(due).is_some()
            && let Some(leave) = self.leave.take()
        {
            self.say("leaves");
            self.back_at = Some(Instant::now() + leave.away);
            let links: Vec<Link> = host.links().copied().collect();
            for link in links {
                let ticket = host.disconnect(link.handle, USER_ENDED);
                host.forget(ticket);
            }
        }
        if self.back_at.take_if(due).is_some() {
            self.say("is back");
            self.appear(host);
        }
    }

    fn say(&self, text: &str) {
        println!("asha: {} {text}", self.description.side.name());
    }

    fn report(&self, what: &str) {
        let Counts { frames, lost, bad, .. } = self.counts;
        self.say(&format!("{what} frames={frames} lost={lost} bad={bad}"));
    }

    /// Offers the service
    pub fn turn_on(&mut self, host: &mut Host) {
        const WRITABLE: u8 = property::WRITE | property::WRITE_WITHOUT_RESPONSE;
        let value = |uuid: u128, properties, value: Vec<u8>| Characteristic::<Uuid> {
            uuid: uuid.into(),
            properties,
            protected: false,
            value,
            descriptors: Vec::new(),
        };
        let characteristics = vec![
            value(READ_ONLY_PROPERTIES, property::READ, self.description.properties()),
            value(AUDIO_CONTROL_POINT, WRITABLE, Vec::new()),
            value(AUDIO_STATUS, property::READ | property::NOTIFY, vec![STATUS_OK]),
            value(VOLUME, property::WRITE_WITHOUT_RESPONSE, Vec::new()),
            value(LE_PSM_OUT, property::READ, PSM.to_le_bytes().into()),
        ];
        let handles = host.add_long_service(Service { uuid: SERVICE.into(), characteristics });
        self.handles = Handles { control_point: handles[1], status: handles[2], volume: handles[3] };
        host.listen_le(PSM, CHANNEL);
    }

    /// Lets others find it. Returns the address they see
    pub fn appear(&mut self, host: &mut Host) -> Address {
        host.start_advertising(&self.description.advertising())
    }

    /// Goes on with another private address, unless it is connected
    pub fn take_new_address(&self, host: &mut Host) {
        if host.links().next().is_none() {
            host.stop_advertising();
            let address = host.start_advertising(&self.description.advertising());
            self.say(&format!("new address {address}"));
        }
    }

    /// The link is going down, as was asked for
    pub fn dropped(&self) {
        self.say(&format!("link dropped interval={}", self.interval));
    }

    fn connected(&mut self, host: &mut Host, link: Link) {
        self.interval = host.le_parameters(link.handle).map_or(0, |p| p.interval);
        if self.interval != INTERVAL {
            // Some hearing aids take no other, not even at first
            self.dropped();
            let ticket = host.disconnect(link.handle, USER_ENDED);
            host.forget(ticket);
        }
    }

    fn on_control_point(&mut self, host: &mut Host, link: Link, value: &[u8]) {
        match *value {
            [opcode::START, codec, kind, volume, other, ..] => {
                self.counts = Counts::default();
                let volume = volume as i8;
                self.say(&format!("start codec={codec} type={kind} volume={volume} other={other}"));
                self.leaves_at = self.leave.map(|leave| Instant::now() + leave.after);
            }
            [opcode::STOP, ..] => {
                self.report("stop");
                self.off = self.off_after_stop;
            }
            // The other side came (1) or went (0), or the connection has new
            // parameters (2, with the interval). It gets no answer
            [opcode::STATUS, ref status @ ..] => {
                let status: Vec<String> = status.iter().map(u8::to_string).collect();
                return self.say(&format!("status {}", status.join(" ")));
            }
            _ => return self.say(&format!("problem: {value:02x?} at the control point")),
        }
        host.notify(link.handle, self.handles.status, &[STATUS_OK]);
    }

    fn on_audio(&mut self, sdu: &[u8]) {
        if let (Some(audio), Some(file)) = (self.counts.add(sdu), &mut self.audio)
            && let Err(e) = file.write_all(audio)
        {
            self.audio = None;
            self.say(&format!("problem: the audio cannot be written: {e}"));
        }
    }
}

impl Application for Aid {
    fn on_event(&mut self, host: &mut Host, event: Event) {
        match event {
            Event::Connected(link) => self.connected(host, link),
            Event::Disconnected { .. } => {
                self.report("link down");
                self.leaves_at = None;
                if self.back_at.is_none() && !self.off {
                    self.appear(host);
                }
            }
            Event::Written { link, handle, value } if handle == self.handles.control_point => {
                self.on_control_point(host, link, &value);
            }
            Event::Written { handle, value, .. } if handle == self.handles.volume => {
                if let [volume] = value[..] {
                    self.say(&format!("volume {}", volume as i8));
                }
            }
            Event::ChannelOpened { channel, .. } => self.channel = Some(channel),
            Event::ChannelData { channel, data } if self.channel == Some(channel) => self.on_audio(&data),
            Event::ChannelClosed { channel } => _ = self.channel.take_if(|c| *c == channel),
            Event::PairingFailed { reason, .. } => self.say(&format!("pairing failed: {reason}")),
            Event::Problem(problem) => self.say(&format!("problem: {problem}")),
            _ => {}
        }
    }

    fn on_lost(&mut self, why: &str) {
        self.say(why);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RIGHT: Description = Description { side: Side::Right, pair: true, privacy: false, render_delay_ms: 160 };

    #[test]
    fn it_says_what_it_is() {
        let id = [0xA2, 0xD0, 0, 0, 0, 0, 0, 1];
        assert_eq!(RIGHT.properties(), [&[1, 3][..], &id, &[1, 160, 0, 0, 0, 2, 0]].concat());
        assert_eq!(Description { side: Side::Left, pair: false, ..RIGHT }.capabilities(), 0);
        let data = RIGHT.advertising().data;
        assert!(data.len() <= 31);
        assert_eq!(data[3..13], [9, 0x16, 0xF0, 0xFD, 1, 3, 0xA2, 0xD0, 0, 0]);
    }

    #[test]
    fn gaps_and_wrong_sizes_are_counted() {
        let mut counts = Counts::default();
        for sequence in [254, 255, 0, 3] {
            let mut sdu = [7; SDU];
            sdu[0] = sequence;
            assert_eq!(counts.add(&sdu), Some(&[7; 160][..]));
        }
        assert_eq!(counts.add(&[4; 160]), None);
        assert_eq!(counts.add(&[]), None);
        assert_eq!(counts, Counts { frames: 4, lost: 2, bad: 2, next: Some(4) });
    }
}
