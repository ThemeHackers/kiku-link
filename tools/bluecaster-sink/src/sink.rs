//! The A2DP sink on the Bluetooth host: links, AVDTP channels, streams, and
//! what goes into the statistics.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use bluecaster_emu_headset::avdtp::{Endpoint, Session, State, Step};
use bluecaster_emu_headset::records;
use bluecaster_emu_host::runtime::Application;
use bluecaster_emu_host::{
    Address, ChannelId, Config, Event, Host, Identity, IoCapability, Link, PairingRules, Reply, Ticket,
};
use serde_json::{Value, json};

use crate::args::Args;
use crate::codecs::{self, Codec, Configuration, LDAC_LEAST_MTU};
use crate::keys::KeyFile;
use crate::report::{self, log};
use crate::stats::{Snapshot, StreamStats, rounded};

const AVDTP: u16 = 0x0019;
const AUDIO_SINK_RECORD: u32 = 0x0001_0001;
/// Audio, wearable headset
const HEADSET: u32 = 0x24_0404;
/// Of the protocol with BlueCaster, and its name for this program. The name
/// is an old one: BlueCaster looks for it
const VERSION: u32 = 1;
const TOOL: &str = "a2dpwb_sink";
/// A stream without media for this long is told of, once
const IDLE_REPORT_S: f64 = 10.0;

/// The A2DP connection of a link
struct Signalling {
    channel: ChannelId,
    session: Session,
    /// The codec of each endpoint, and its state before
    codecs: Vec<Codec>,
    states: Vec<State>,
}

/// What BlueCaster may change, for the next connection
struct Settings {
    codecs: Vec<Codec>,
    mtu: u16,
    buffer_ms: u32,
}

/// What the controller says of the link
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Radio {
    /// Against the range the controller likes best
    pub rssi: Option<i8>,
    pub rssi_note: Option<String>,
    /// The channels the link hops over, of 79
    pub afh_channels: Option<u32>,
}

/// The statistics of a second
pub struct Second {
    /// For BlueCaster
    pub message: Value,
    /// Of a stream that runs
    pub stream: Option<Snapshot>,
}

pub struct Sink {
    settings: Settings,
    sbc_max_bitpool: u8,
    basic_rate: bool,
    wav: Option<PathBuf>,
    verbose: bool,
    name: String,
    host_name: String,
    /// What the adapter is called, and its address
    adapter: String,
    address: Address,
    /// The network port of the statistics
    port: u16,
    keys: KeyFile,
    /// The key of every paired device
    known: BTreeMap<Address, [u8; 16]>,
    clock: Instant,
    /// In the order they came up
    links: Vec<Link>,
    signalling: BTreeMap<u16, Signalling>,
    media: Vec<(ChannelId, u16)>,
    /// The packet types of a link are being changed
    restricting: Option<Ticket>,
    streams: u32,
    /// The stream configured last
    current: Option<StreamStats>,
    /// Its last start, and whether it runs
    started_at: f64,
    streaming: bool,
    /// It ran, and its summary was not told yet
    unsummarized: bool,
    idle_reported: bool,
    pub radio: Radio,
}

/// How the Bluetooth host is set up
pub fn config(name: &str) -> Config {
    Config {
        name: name.into(),
        class_of_device: HEADSET,
        pairing: PairingRules { io: IoCapability::NoInputNoOutput, protected: false, bonding: true },
        identity: Identity::default(),
    }
}

impl Sink {
    pub fn new(args: &Args, name: String, host_name: String, adapter: String, keys: KeyFile) -> Sink {
        Sink {
            settings: Settings { codecs: args.codecs.clone(), mtu: args.mtu, buffer_ms: args.buffer_ms },
            sbc_max_bitpool: args.sbc_max_bitpool,
            basic_rate: args.basic_rate,
            wav: args.wav.clone(),
            verbose: args.verbose,
            name,
            host_name,
            adapter,
            address: Address::NONE,
            port: args.port,
            keys,
            known: BTreeMap::new(),
            clock: Instant::now(),
            links: Vec::new(),
            signalling: BTreeMap::new(),
            media: Vec::new(),
            restricting: None,
            streams: 0,
            current: None,
            started_at: 0.0,
            streaming: false,
            unsummarized: false,
            idle_reported: false,
            radio: Radio::default(),
        }
    }

    /// Offers the service. Nobody can connect yet: [`Host::set_scan`]
    pub fn turn_on(&mut self, host: &mut Host, port: u16) {
        self.port = port;
        self.address = host.address();
        self.known = self.keys.of(self.address).into_iter().collect();
        for (device, key) in &self.known {
            host.set_link_key(*device, Some(*key));
        }
        host.add_record(AUDIO_SINK_RECORD, records::audio_sink());
        host.listen_with_mtu(AVDTP, self.settings.mtu);
    }

    pub fn address(&self) -> Address {
        self.address
    }

    /// The link the radio is asked about
    pub fn first_link(&self) -> Option<u16> {
        self.links.first().map(|l| l.handle)
    }

    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    fn codec_names(&self) -> Vec<&'static str> {
        self.settings.codecs.iter().map(|c| c.name()).collect()
    }

    /// What a search for receivers is told
    pub fn about(&self) -> Value {
        json!({
            "version": VERSION, "tool": TOOL, "host": self.host_name, "port": self.port,
            "bt_address": self.address.to_string(), "bt_name": self.name,
            "codecs": self.codec_names(), "mtu": self.settings.mtu, "buffer_ms": self.settings.buffer_ms,
            "adapter": self.adapter, "address": self.address.to_string(),
        })
    }

    /// Settings from BlueCaster, for the next connection:
    /// `{"type":"configure","mtu":1005,"codecs":["SBC"],"buffer_ms":200}`
    pub fn on_message(&mut self, host: &mut Host, message: &Value) {
        if message["type"] != "configure" {
            return;
        }
        let mut changes = Vec::new();
        let settings = &mut self.settings;
        let number = |name: &str| message[name].as_u64().and_then(|n| u16::try_from(n).ok());
        if let Some(mtu) = number("mtu").filter(|mtu| *mtu >= 48 && *mtu != settings.mtu) {
            settings.mtu = mtu;
            host.listen_with_mtu(AVDTP, mtu);
            changes.push(format!("L2CAP MTU {mtu}"));
            if settings.codecs.contains(&Codec::Ldac) && mtu < LDAC_LEAST_MTU {
                log(&format!("warning: LDAC needs an MTU of at least {LDAC_LEAST_MTU}"));
            }
        }
        if let Some(names) = message["codecs"].as_array() {
            let wanted: Vec<Codec> = names.iter().filter_map(Value::as_str).filter_map(Codec::named).collect();
            let wanted: Vec<Codec> = Codec::ALL.into_iter().filter(|c| wanted.contains(c)).collect();
            let wanted = codecs::offered(&wanted, self.sbc_max_bitpool);
            if !wanted.is_empty() && wanted != settings.codecs {
                settings.codecs = wanted;
                let names: Vec<&str> = settings.codecs.iter().map(|c| c.name()).collect();
                changes.push(format!("codecs {}", names.join(", ")));
            }
        }
        let buffer = number("buffer_ms").map(u32::from);
        if let Some(buffer) = buffer.filter(|b| (10..=5000).contains(b) && *b != settings.buffer_ms) {
            settings.buffer_ms = buffer;
            changes.push(format!("buffer {buffer} ms"));
        }
        if !changes.is_empty() {
            log(&format!("new settings from BlueCaster (apply from the next connection): {}", changes.join("; ")));
        }
    }

    // --- Links

    fn connected(&mut self, host: &mut Host, link: Link) {
        self.links.push(link);
        log(&format!("connected: {}", link.address));
        if self.basic_rate {
            // Change Connection Packet Type (Core Vol 4 Part E, 7.1.14): every
            // basic rate packet, and the bits that forbid those of EDR
            const COMMAND: [u8; 3] = [0x0F, 0x04, 4];
            const BASIC_RATE: u16 = 0xCC18 | 0x3306;
            let parameters = [link.handle.to_le_bytes(), BASIC_RATE.to_le_bytes()].concat();
            self.restricting = Some(host.raw_command(&[&COMMAND[..], &parameters].concat()));
        }
    }

    fn disconnected(&mut self, link: Link, reason: u8) {
        self.links.retain(|l| l.handle != link.handle);
        self.signalling.remove(&link.handle);
        self.media.retain(|(_, of)| *of != link.handle);
        self.radio = Radio::default();
        log(&format!("disconnected: {} (reason 0x{reason:02X})", link.address));
        self.end_stream();
    }

    fn paired(&mut self, host: &Host, link: Link) {
        let Some(key) = host.keys_of(link.address).and_then(|k| k.link_key) else { return };
        self.known.insert(link.address, key);
        let all: Vec<_> = self.known.iter().map(|(device, key)| (*device, *key)).collect();
        if let Err(e) = self.keys.keep(self.address, &all) {
            log(&format!("warning: could not save the pairing: {e}"));
        }
    }

    // --- Streams

    /// The first channel of a link is for signalling, the next one for media
    fn channel_opened(&mut self, host: &Host, link: u16, channel: ChannelId) {
        if self.signalling.contains_key(&link) {
            return self.media.push((channel, link));
        }
        let codecs = codecs::endpoints(&self.settings.codecs);
        let dual_channel = self.settings.codecs.contains(&Codec::SbcXq);
        let endpoint = |c: &Codec| Endpoint::new(None, c.capability(self.sbc_max_bitpool, dual_channel));
        let session = Session::new(codecs.iter().map(endpoint).collect(), host.channel_mtu(channel));
        let states = vec![State::Idle; codecs.len()];
        self.signalling.insert(link, Signalling { channel, session, codecs, states });
    }

    fn channel_closed(&mut self, channel: ChannelId) {
        let media = self.media.iter().any(|(c, _)| *c == channel);
        let signalling = self.signalling.values().any(|s| s.channel == channel);
        self.media.retain(|(c, _)| *c != channel);
        self.signalling.retain(|_, s| s.channel != channel);
        if media || signalling {
            self.end_stream();
        }
    }

    fn channel_data(&mut self, host: &mut Host, channel: ChannelId, data: &[u8]) {
        if self.media.iter().any(|(c, _)| *c == channel) {
            return self.on_media(data);
        }
        let Some((&link, signalling)) = self.signalling.iter_mut().find(|(_, s)| s.channel == channel) else { return };
        for step in signalling.session.on_packet(data) {
            match step {
                Step::Send(packet) => host.send(channel, &packet),
                Step::Changed(index, state) => self.changed(link, index, state),
                // Every endpoint takes what the other side chose: the
                // statistics tell of what does not fit
                _ => {}
            }
        }
    }

    fn changed(&mut self, link: u16, index: usize, state: State) {
        let Some(signalling) = self.signalling.get_mut(&link) else { return };
        let before = std::mem::replace(&mut signalling.states[index], state);
        match (before, state) {
            // Open to Open: only the codec's settings changed
            (_, State::Configured) | (State::Open, State::Open) => {
                // The media type and the codec type come first
                let codec = signalling.session.endpoints[index].configured_codec();
                let information = codec.and_then(|c| c.get(2..)).unwrap_or_default();
                let configuration = Configuration::new(signalling.codecs[index], information);
                self.configured(configuration);
            }
            (_, State::Streaming) => self.started(),
            (State::Streaming, State::Open) => {
                if self.streaming {
                    log("stream suspended");
                }
                self.streaming = false;
            }
            (_, State::Idle) => self.end_stream(),
            (_, State::Open) => {}
        }
    }

    fn configured(&mut self, configuration: Configuration) {
        self.end_stream();
        self.close_current();
        self.streams += 1;
        let codec = configuration.codec;
        let wav = self.wav.as_ref().filter(|_| codec != Codec::Ldac).map(|prefix| {
            let mut path = prefix.clone().into_os_string();
            path.push(format!("_{}_{}.wav", self.streams, codec.id()));
            PathBuf::from(path)
        });
        let stats = StreamStats::new(self.streams, configuration, self.settings.buffer_ms, wav);
        let note = if stats.is_decoding() || codec == Codec::Ldac { "" } else { " (no decoder library: headers only)" };
        log(&format!("configured: {}{note}", stats.configuration().description));
        self.current = Some(stats);
    }

    fn started(&mut self) {
        self.started_at = self.now();
        let Some(stats) = &mut self.current else { return };
        stats.on_start(self.settings.mtu);
        (self.streaming, self.unsummarized, self.idle_reported) = (true, true, false);
        log(&format!("streaming {}", stats.configuration().description));
    }

    fn on_media(&mut self, packet: &[u8]) {
        let now = self.now();
        let Some(stats) = self.current.as_mut().filter(|_| self.streaming) else { return };
        stats.on_packet(now, packet);
        if std::mem::take(&mut self.idle_reported) {
            log("media resumed");
        }
    }

    fn end_stream(&mut self) {
        if std::mem::take(&mut self.streaming) {
            log("stream closed");
        }
        self.summarize();
    }

    /// BlueCaster suspends its stream before it closes it: also then
    fn summarize(&mut self) {
        if !std::mem::take(&mut self.unsummarized) {
            return;
        }
        let now = self.now();
        if let Some(stats) = &mut self.current {
            report::summary(&stats.snapshot(now)).iter().for_each(|line| log(line));
        }
    }

    fn close_current(&mut self) {
        if let Some(Err(e)) = self.current.take().map(StreamStats::close) {
            log(&format!("warning: could not write the WAV file: {e}"));
        }
    }

    /// The program ends
    pub fn close(&mut self) {
        self.streaming = false;
        self.summarize();
        self.close_current();
    }

    // --- Every second

    pub fn second(&mut self, host: &mut Host, time: f64) -> Second {
        self.look_at_packet_types(host);
        let now = self.now();
        if let Some(stats) = self.current.as_ref().filter(|_| self.streaming && !self.idle_reported)
            && now - stats.last_packet_at().unwrap_or(self.started_at) > IDLE_REPORT_S
        {
            log(&format!("no media for {IDLE_REPORT_S:.0} s: the source is sending nothing (stream still open)"));
            self.idle_reported = true;
        }
        let mut stream = self.current.as_mut().map(|stats| stats.snapshot(now));
        if let Some(stream) = stream.as_mut().filter(|_| !self.streaming) {
            stream.buffer_ms = None;
        }
        let device = self.links.first().map(|l| l.address.to_string());
        let message = json!({
            "type": "stats", "version": VERSION, "time": rounded(time, 3),
            "adapter": self.adapter, "address": self.address.to_string(),
            "connected": device.is_some(), "device": device,
            "streaming": self.streaming, "buffer_target_ms": self.settings.buffer_ms, "mtu": self.settings.mtu,
            "codecs": self.codec_names(),
            "rssi": self.radio.rssi, "tx_power": null, "rssi_note": self.radio.rssi_note,
            "afh_channels": self.radio.afh_channels,
            "stream": stream,
        });
        Second { message, stream: stream.filter(|s| self.streaming && !s.idle) }
    }

    fn look_at_packet_types(&mut self, host: &mut Host) {
        let Some(result) = self.restricting.and_then(|ticket| host.result(ticket)) else { return };
        self.restricting = None;
        // A Command Status event: its code, its length, the status
        match result {
            Ok(Reply::Bytes(event)) if event.get(2) == Some(&0) => log("packet types: basic rate only (no EDR)"),
            Ok(Reply::Bytes(event)) => {
                let status = event.get(2).copied().unwrap_or_default();
                let why = bluecaster_emu_host::hci::error_name(status);
                log(&format!("warning: could not restrict packet types: {why}"));
            }
            Ok(_) => {}
            Err(e) => log(&format!("warning: could not restrict packet types: {e}")),
        }
    }
}

impl Application for Sink {
    fn on_event(&mut self, host: &mut Host, event: Event) {
        match event {
            Event::Connected(link) => self.connected(host, link),
            Event::Disconnected { link, reason } => self.disconnected(link, reason),
            Event::Paired(link) => self.paired(host, link),
            Event::PairingFailed { link, reason } => log(&format!("pairing with {} failed: {reason}", link.address)),
            Event::ChannelOpened { link, channel, psm: AVDTP } => self.channel_opened(host, link.handle, channel),
            Event::ChannelData { channel, data } => self.channel_data(host, channel, &data),
            Event::ChannelClosed { channel } => self.channel_closed(channel),
            Event::Problem(what) if self.verbose => log(&format!("Bluetooth: {what}")),
            _ => {}
        }
    }

    fn on_lost(&mut self, _why: &str) {
        self.links.clear();
        self.end_stream();
    }
}
