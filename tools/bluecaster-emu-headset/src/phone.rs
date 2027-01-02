//! An emulated phone: an A2DP source that looks for BlueCaster, pairs, opens
//! a stream to one of its sinks and sends media.
//!
//! It encodes nothing. It sends a [`Replay`] again: the packets of a stream
//! that BlueCaster sent to the emulated headphones before, with the same
//! times between them.

use std::collections::BTreeMap;
use std::thread::sleep;
use std::time::{Duration, Instant};

use bluecaster_emu_host::runtime::{Application, Runtime};
use bluecaster_emu_host::{
    Address, ChannelId, Config, Event, Host, Identity, IoCapability, PairingRules, Reply, Ticket,
};
use serde::{Deserialize, Serialize};

use crate::avdtp::{self, Answer, Session, Step, signal};
use crate::buttons::{self, Told};
use crate::headset::{AVDTP, say};

pub const NAME: &str = "BlueCaster Test Phone";
/// A smartphone
const PHONE: u32 = 0x5A_020C;
/// For what the other side answers at once
const ANSWER: Duration = Duration::from_secs(10);
const PAGE: Duration = Duration::from_secs(20);
/// BlueCaster may have to start first
const FOUND: Duration = Duration::from_secs(60);
/// In units of 1.28 s: longer than [`FOUND`]
const INQUIRY_LENGTH: u8 = 0x30;
const RTP_HEADER: usize = 12;

/// A stream to send again
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Replay {
    /// The media codec of its configuration: media type, codec, settings
    pub codec: Vec<u8>,
    /// Seconds from the first one, and the packet
    pub packets: Vec<(f64, Vec<u8>)>,
}

impl Replay {
    /// When its last packet is due
    pub fn seconds(&self) -> f64 {
        self.packets.last().map_or(0.0, |(time, _)| *time)
    }
}

/// What the phone does besides sending
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// BlueCaster
    pub target: Address,
    /// Before it looks for BlueCaster
    pub delay: Duration,
    /// In the order it prefers them: the first one BlueCaster has a sink for
    pub replays: Vec<Replay>,
    /// When it sets the volume, from the start of the stream, and to what
    pub volume: Option<(Duration, u8)>,
    /// A zero byte before the frames of each packet, as a USB adapter for
    /// aptX HD sends it
    pub lead_byte: bool,
    /// How much faster than real time its clock is
    pub clock_ppm: f64,
}

/// The phone's side of its connections
#[derive(Default)]
pub struct Phone {
    found: BTreeMap<Address, u32>,
    signalling: Option<(ChannelId, Session)>,
    answers: BTreeMap<u8, Answer>,
    remote_control: Option<ChannelId>,
    told: BTreeMap<u8, Told>,
}

pub fn config() -> Config {
    Config {
        name: NAME.into(),
        class_of_device: PHONE,
        pairing: PairingRules { io: IoCapability::NoInputNoOutput, protected: false, bonding: true },
        identity: Identity { address: None, key: [0; 16] },
    }
}

impl Application for Phone {
    fn on_event(&mut self, host: &mut Host, event: Event) {
        match event {
            Event::InquiryResult { address, class_of_device, .. } => {
                self.found.insert(address, class_of_device);
            }
            Event::ChannelData { channel, data } if self.remote_control == Some(channel) => {
                match buttons::read(&data) {
                    buttons::Message::Told(label, told) => _ = self.told.insert(label, told),
                    buttons::Message::Command(answer) => host.send(channel, &answer),
                    buttons::Message::Answer(..) | buttons::Message::Other => {}
                }
            }
            Event::ChannelData { channel, data } => {
                let Some((_, session)) = self.signalling.as_mut().filter(|(own, _)| *own == channel) else { return };
                for step in session.on_packet(&data) {
                    match step {
                        Step::Send(packet) => host.send(channel, &packet),
                        Step::Answered(label, answer) => _ = self.answers.insert(label, answer),
                        _ => {}
                    }
                }
            }
            Event::Disconnected { reason, .. } => say(&format!("phone: link down (0x{reason:02X})")),
            _ => {}
        }
    }
}

/// The codec to configure for an endpoint that can do `theirs`; None: it is
/// of another codec
fn configuration(codec: &[u8], theirs: &[u8]) -> Option<Vec<u8>> {
    const VENDOR_CODEC: u8 = 0xFF;
    const APTX_LL: [u8; 2] = [0x02, 0x00];
    // It goes by two vendors
    const APTX_LL_VENDORS: [[u8; 4]; 2] = [[0x0A, 0, 0, 0], [0xD7, 0, 0, 0]];
    if codec.get(1)? != theirs.get(1)? {
        return None;
    }
    if codec[1] != VENDOR_CODEC {
        return Some(codec.to_vec());
    }
    let (vendor, id): (&[u8; 4], &[u8; 2]) = (codec.get(2..6)?.try_into().ok()?, codec.get(6..8)?.try_into().ok()?);
    let (their_vendor, their_id) = (theirs.get(2..6)?, theirs.get(6..8)?);
    let either =
        *id == APTX_LL && APTX_LL_VENDORS.contains(vendor) && APTX_LL_VENDORS.iter().any(|v| v == their_vendor);
    let same = id == their_id && (vendor == their_vendor || either);
    same.then(|| [&codec[..2], their_vendor, &codec[6..]].concat())
}

/// The packet with a zero byte between its RTP header and the frames
fn with_lead_byte(packet: &[u8]) -> Vec<u8> {
    let sources = packet.first().map_or(0, |b| usize::from(b & 0x0F));
    let (header, frames) = packet.split_at((RTP_HEADER + 4 * sources).min(packet.len()));
    [header, &[0], frames].concat()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Does all of it. False: BlueCaster has no sink for any of the streams
pub fn run(runtime: &Runtime<Phone>, plan: &Plan) -> Result<bool, String> {
    sleep(plan.delay);
    let phone = Caller { runtime };
    let class = phone.find(plan.target)?;
    say(&format!("phone: found BlueCaster, class of device 0x{class:06X}"));
    let link = match phone.ask("connecting", PAGE, |host| host.connect(plan.target))? {
        Reply::Link(link) => link,
        other => return Err(format!("connecting: {other:?}")),
    };
    say("phone: connected");
    phone.ask("pairing", ANSWER, |host| host.authenticate(link))?;
    phone.ask("encrypting the link", ANSWER, |host| host.encrypt(link))?;
    say("phone: paired");
    let channel = phone.open_channel(link, AVDTP)?;
    runtime.with(|phone, host| {
        phone.signalling = Some((channel, Session::new(Vec::new(), host.channel_mtu(channel))));
    });
    let Some((sink, replay)) = phone.configure(plan)? else { return Ok(false) };
    phone.command(signal::OPEN, &[sink])?;
    let media = phone.open_channel(link, AVDTP)?;
    phone.command(signal::START, &[sink])?;
    say("phone: streaming");
    std::thread::scope(|scope| {
        if let Some((at, volume)) = plan.volume {
            // On the side: the stream goes on without it
            scope.spawn(move || {
                sleep(at);
                if let Err(e) = (Caller { runtime }).set_volume(link, volume) {
                    say(&format!("phone: AVRCP volume failed: {e}"));
                }
            });
        }
        phone.send(media, replay, plan);
    });
    sleep(Duration::from_secs(1));
    phone.command(signal::SUSPEND, &[sink])?;
    phone.command(signal::CLOSE, &[sink])?;
    phone.ask("closing the media channel", ANSWER, |host| host.close_channel(media))?;
    say("phone: stream closed");
    Ok(true)
}

struct Caller<'a> {
    runtime: &'a Runtime<Phone>,
}

impl Caller<'_> {
    fn ask(&self, what: &str, limit: Duration, ask: impl FnOnce(&mut Host) -> Ticket) -> Result<Reply, String> {
        self.runtime.ask(limit, ask).map_err(|e| format!("{what}: {e}"))
    }

    /// The class of device
    fn find(&self, target: Address) -> Result<u32, String> {
        self.runtime.with(|_, host| host.inquire(INQUIRY_LENGTH));
        let class = self.runtime.wait_until(FOUND, |phone, _| phone.found.get(&target).copied());
        self.ask("stopping the inquiry", ANSWER, Host::stop_inquiry)?;
        class.ok_or_else(|| "BlueCaster was not found".into())
    }

    fn open_channel(&self, link: u16, psm: u16) -> Result<ChannelId, String> {
        match self.ask("opening a channel", ANSWER, |host| host.open_channel(link, psm))? {
            Reply::Channel(channel) => Ok(channel),
            other => Err(format!("opening a channel: {other:?}")),
        }
    }

    fn command(&self, signal: u8, parameters: &[u8]) -> Result<Vec<u8>, String> {
        let label = self.runtime.with(|phone, host| {
            let (channel, session) = phone.signalling.as_mut()?;
            let (label, steps) = session.ask(signal, parameters);
            for step in steps {
                if let Step::Send(packet) = step {
                    host.send(*channel, &packet);
                }
            }
            Some(label)
        });
        let label = label.ok_or("no A2DP connection")?;
        let answer = self.runtime.wait_until(ANSWER, |phone, _| phone.answers.remove(&label));
        let answer = answer.ok_or_else(|| format!("AVDTP signal 0x{signal:02X} got no answer"))?;
        answer.map_err(|e| format!("AVDTP signal 0x{signal:02X} was rejected: {e:02x?}"))
    }

    /// Configures the first stream BlueCaster has a sink for; the sink as in
    /// commands, and the stream
    fn configure<'p>(&self, plan: &'p Plan) -> Result<Option<(u8, &'p Replay)>, String> {
        const OWN_ENDPOINT: u8 = 1 << 2;
        let endpoints = avdtp::endpoints(&self.command(signal::DISCOVER, &[])?);
        let mut sinks = Vec::new();
        for &(number, sink) in &endpoints {
            let told = self.command(signal::GET_ALL_CAPABILITIES, &[number << 2])?;
            if let Some(codec) = avdtp::codec_of(&told).filter(|_| sink) {
                sinks.push((number, codec.to_vec()));
            }
        }
        let count = endpoints.iter().filter(|(_, sink)| *sink).count();
        say(&format!("phone: {} endpoints, {count} sink endpoints", endpoints.len()));
        for (i, replay) in plan.replays.iter().enumerate() {
            let fits = |(number, theirs): &(u8, Vec<u8>)| Some((*number, configuration(&replay.codec, theirs)?));
            let Some((number, codec)) = sinks.iter().find_map(fits) else {
                let more = if i + 1 < plan.replays.len() { ", trying the next one" } else { "" };
                say(&format!("phone: no sink endpoint for codec {}{more}", hex(&replay.codec)));
                continue;
            };
            let services = avdtp::plain_configuration(&codec);
            self.command(signal::SET_CONFIGURATION, &[&[number << 2, OWN_ENDPOINT][..], &services].concat())?;
            say(&format!("phone: configured SEID {number} ({})", hex(&codec)));
            return Ok(Some((number << 2, replay)));
        }
        Ok(None)
    }

    fn send(&self, media: ChannelId, replay: &Replay, plan: &Plan) {
        let start = Instant::now();
        for (time, packet) in &replay.packets {
            let due = start + Duration::from_secs_f64(time / (1.0 + plan.clock_ppm * 1e-6));
            if let Some(left) = until(due, Instant::now()) {
                sleep(left);
            }
            let packet = if plan.lead_byte { with_lead_byte(packet) } else { packet.clone() };
            self.runtime.with(|_, host| host.send(media, &packet));
        }
        say(&format!("phone: sent {} packets", replay.packets.len()));
    }

    /// As phones do for headphones that take a volume
    fn set_volume(&self, link: u16, volume: u8) -> Result<(), String> {
        const SETTLES: Duration = Duration::from_millis(500);
        let channel = self.open_channel(link, buttons::PSM)?;
        self.runtime.with(|phone, _| phone.remote_control = Some(channel));
        sleep(SETTLES);
        let ask = |label, message: Vec<u8>| {
            self.runtime.with(|_, host| host.send(channel, &message));
            self.runtime.wait_until(ANSWER, |phone, _| phone.told.remove(&label)).ok_or("no answer".to_string())
        };
        // The kind asked for and the number of events come before them
        let events = ask(0, buttons::ask_events(0))?;
        say(&format!("phone: AVRCP events of BlueCaster: {:?}", events.parameters.get(2..).unwrap_or_default()));
        let answer = ask(1, buttons::set_volume(1, volume))?;
        if !answer.accepted {
            return Err("BlueCaster refused it".into());
        }
        say(&format!("phone: volume {volume} set"));
        Ok(())
    }
}

/// How long to wait for the next packet, none if it is late already: on a busy
/// PC, even a sleep of no length costs a time slice, and a phone that is late
/// would never catch up
fn until(due: Instant, now: Instant) -> Option<Duration> {
    due.checked_duration_since(now).filter(|left| !left.is_zero())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_packet_does_not_wait() {
        let now = Instant::now();
        let later = now + Duration::from_millis(3);
        assert_eq!(until(later, now), Some(Duration::from_millis(3)));
        assert_eq!(until(now, now), None);
        assert_eq!(until(now, later), None);
    }

    #[test]
    fn a_sink_is_chosen_by_its_codec() {
        let sbc = [0, 0, 0x21, 0x15, 2, 53];
        assert_eq!(configuration(&sbc, &[0, 0, 0xFF, 0xFF, 2, 53]), Some(sbc.to_vec()));
        assert_eq!(configuration(&sbc, &[0, 2, 0x80, 1, 4, 0, 0, 0]), None);
        let vendor = |vendor: u8, id: u8, rest: u8| vec![0, 0xFF, vendor, 0, 0, 0, id, 0, rest];
        // aptX
        assert_eq!(configuration(&vendor(0x4F, 1, 0x21), &vendor(0x4F, 1, 0xFF)), Some(vendor(0x4F, 1, 0x21)));
        assert_eq!(configuration(&vendor(0x4F, 1, 0x21), &vendor(0xD7, 1, 0xFF)), None);
        assert_eq!(configuration(&vendor(0x4F, 1, 0x21), &vendor(0x4F, 2, 0xFF)), None);
        // aptX LL with the sink's vendor
        assert_eq!(configuration(&vendor(0x0A, 2, 0x21), &vendor(0xD7, 2, 0xFF)), Some(vendor(0xD7, 2, 0x21)));
        assert_eq!(configuration(&vendor(0x4F, 2, 0x21), &vendor(0xD7, 2, 0xFF)), None);
        assert_eq!(configuration(&[0], &sbc), None);
    }

    #[test]
    fn the_zero_byte_comes_after_the_header() {
        let packet: Vec<u8> = (0x80..0x90).collect();
        assert_eq!(with_lead_byte(&packet), [&packet[..12], &[0], &packet[12..]].concat());
        let with_source = [&[0x81][..], &[7; 16]].concat();
        assert_eq!(with_lead_byte(&with_source), [&with_source[..16], &[0, 7]].concat());
        assert_eq!(with_lead_byte(&[]), [0]);
    }
}
