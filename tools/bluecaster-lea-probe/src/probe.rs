//! The headphones: their services, their links and their streams.

use std::path::PathBuf;
use std::time::Duration;

use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::keys::KeyStore;
use bluecaster_emu_host::runtime::Application;
use bluecaster_emu_host::{
    Address, Advertising, Config, Event, Host, Identity, IoCapability, IsoDirection, LeKeys, LeParameters, Link,
    OwnAddress, PairingRules, StreamTiming,
};

use crate::args::Args;
use crate::ascs::{Act, Direction, Endpoints, PREFERRED_PHY, PRESENTATION_DELAYS};
use crate::describe;
use crate::keys::{KeyFile, name_of};
use crate::layout::LayoutFile;
use crate::log::{hex, log, warn};
use crate::player::{Decoders, Player};
use crate::profile::{self, Profile, uuid, value};
use crate::recorder::Recorder;

/// What waits for its time
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Later {
    /// The endpoint at this place is idle
    Release(usize),
    /// The source on this link has to look at the services again
    TellChange(u16),
    /// Microphone data for a stream, at this interval ([`Probe::feed`])
    Feed(u16, Duration),
}

/// Takes what is to be done after a while
pub type Timer = Box<dyn Fn(Duration, Later) + Send>;

#[derive(Default)]
struct Handles {
    control_point: u16,
    endpoints: Vec<u16>,
    service_changed: u16,
}

/// What the controller has room for (ISO data)
#[derive(Default)]
struct Room {
    packets: usize,
    /// It sends nothing of a stream before this many SDUs wait
    least: usize,
    /// The most data of a packet
    length: usize,
}

struct Stream {
    handle: u16,
    group: u8,
    id: u8,
    /// None: it is not up yet
    recorder: Option<Recorder>,
    decoders: Option<Decoders>,
    microphone: Option<Microphone>,
}

struct Microphone {
    sdu: Vec<u8>,
    sent: u32,
    /// Packets that are still in the controller
    waiting: usize,
}

pub struct Probe {
    profile_name: String,
    profile: Profile,
    name: String,
    out: PathBuf,
    save_sdus: u32,
    classic: bool,
    advertising_interval: u16,
    mic_fill: Option<u8>,
    keys: KeyFile,
    layouts: LayoutFile,
    player: Option<Player>,
    later: Timer,
    handles: Handles,
    endpoints: Endpoints,
    streams: Vec<Stream>,
    room: Room,
    /// The LE link, with its parameters as they were logged
    link: Option<(u16, Option<LeParameters>)>,
    /// The program ends
    closed: bool,
}

impl Probe {
    pub fn new(args: &Args, keys: KeyFile, layouts: LayoutFile, player: Option<Player>, later: Timer) -> Probe {
        let profile = profile::named(&args.profile).expect("the command line was checked");
        let profile = if args.microphone { profile } else { profile.without_microphone() };
        let p = &args.preferred;
        // With the results: a source may follow these
        let [least, most] = PRESENTATION_DELAYS.map(|us| us / 1000);
        log(&format!(
            "preferred QoS (the probe's, not the headset's): framing {}, PHY 0x{PREFERRED_PHY:02X}, RTN {}, max latency {} ms, presentation delay {least}-{most} ms",
            p.framing, p.retransmissions, p.latency
        ));
        Probe {
            profile_name: args.profile.clone(),
            name: args.name.clone().unwrap_or_else(|| profile.name.into()),
            out: args.out.clone(),
            save_sdus: args.save_sdus,
            classic: args.classic,
            advertising_interval: args.advertising_interval,
            mic_fill: args.mic_fill,
            keys,
            layouts,
            player,
            later,
            handles: Handles::default(),
            endpoints: Endpoints::new(profile.sink.endpoints, profile.source.endpoints, args.preferred),
            streams: Vec::new(),
            room: Room::default(),
            link: None,
            closed: false,
            profile,
        }
    }

    pub fn config(&self) -> Config {
        Config {
            name: self.name.clone(),
            class_of_device: self.profile.class_of_device,
            pairing: PairingRules { io: IoCapability::NoInputNoOutput, protected: false, bonding: true },
            identity: Identity::default(),
        }
    }

    pub fn key_store(&self) -> Result<KeyStore, String> {
        self.keys.store()
    }

    /// `length` is the most data of a packet, `packets` what fits in, and
    /// `least` how many SDUs have to wait in it
    pub fn set_iso_buffers(&mut self, length: u16, packets: usize, least: usize) {
        self.room = Room { packets, least, length: length.max(1).into() };
    }

    /// Offers the services, and lets sources find it
    pub fn turn_on(&mut self, host: &mut Host) {
        host.tell_all_of_sdus();
        self.handles.service_changed = host.add_generic_attribute_service(true);
        for service in self.profile.first_services(&self.name) {
            host.add_service(service);
        }
        host.add_service(self.profile.capabilities());
        let handles = host.add_service(self.stream_control());
        self.handles.control_point = handles[0];
        self.handles.endpoints = handles[1..].to_vec();
        host.take_streams();
        host.set_advertising_interval(self.advertising_interval);
        self.advertise(host);
        if self.classic {
            // A source that pairs over BR/EDR gets the keys for LE, too
            host.set_le_keys(LeKeys::Made);
            host.set_visible(true);
        }
        log(&format!(
            "advertising as \"{}\" ({}), profile {}; waiting for a source (Ctrl+C stops)",
            self.name,
            name_of(host.address()),
            self.profile_name
        ));
    }

    fn stream_control(&self) -> Service {
        const CONTROL_POINT: u16 = 0x2BC6;
        const CONTROL: u8 = property::WRITE | property::WRITE_WITHOUT_RESPONSE | property::NOTIFY;
        let protected = |uuid, properties, bytes| Characteristic { protected: true, ..value(uuid, properties, bytes) };
        let mut characteristics = vec![protected(CONTROL_POINT, CONTROL, Vec::new())];
        characteristics.extend(self.endpoints.all().iter().enumerate().map(|(place, endpoint)| {
            let uuid = if endpoint.direction == Direction::Sink { 0x2BC4 } else { 0x2BC5 };
            protected(uuid, property::READ | property::NOTIFY, self.endpoints.value(place))
        }));
        Service { uuid: uuid::STREAM_CONTROL, characteristics }
    }

    fn advertise(&self, host: &mut Host) {
        host.start_advertising(&Advertising {
            own: OwnAddress::Public,
            data: self.profile.advertising(self.classic),
            scan_response: Profile::scan_response(&self.name),
        });
    }

    /// Does what was put off
    pub fn act(&mut self, host: &mut Host, what: Later) {
        match what {
            Later::Release(place) => {
                let acts = self.endpoints.released(place);
                self.carry_out(host, None, acts);
            }
            Later::TellChange(link) => host.indicate(link, self.handles.service_changed, &[1, 0, 0xFF, 0xFF]),
            Later::Feed(..) => {}
        }
    }

    /// The figures of the streams that are up
    pub fn report(&self) {
        let recorders = self.streams.iter().filter_map(|s| s.recorder.as_ref());
        let lines: Vec<_> = recorders.map(Recorder::summary).collect();
        let player = self.player.as_ref().filter(|_| !lines.is_empty()).map(Player::report);
        lines.iter().chain(&player).for_each(|line| log(line));
    }

    /// The end of the program: no file stays open
    pub fn close(&mut self) {
        self.closed = true;
        self.report();
        for recorder in self.streams.iter_mut().filter_map(|s| s.recorder.as_mut()) {
            recorder.close();
        }
    }

    /// The host tells of no change of a link's parameters
    pub fn look_at_link(&mut self, host: &Host) {
        let Some((link, known)) = &mut self.link else { return };
        let now = host.le_parameters(*link);
        if now.is_some() && now != *known {
            *known = now;
            log(&format!("LE parameters now {}", parameters(now)));
        }
    }

    /// Sends microphone data that is due. False: the stream is gone
    pub fn feed(&mut self, host: &mut Host, stream: u16) -> bool {
        let mut waiting: usize = self.streams.iter().filter_map(|s| s.microphone.as_ref()).map(|m| m.waiting).sum();
        let microphone = self.streams.iter_mut().find(|s| s.handle == stream).and_then(|s| s.microphone.as_mut());
        let Some(microphone) = microphone else { return false };
        // Each SDU has a sequence number and a length before it
        let packets = (microphone.sdu.len() + 4).div_ceil(self.room.length);
        // What finds no room is left out: the source sees it as lost
        while waiting + packets <= self.room.packets {
            host.send_iso(stream, microphone.sent as u16, &microphone.sdu);
            microphone.sent += 1;
            microphone.waiting += packets;
            waiting += packets;
            if microphone.waiting >= self.room.least * packets {
                break;
            }
        }
        true
    }

    fn carry_out(&mut self, host: &mut Host, link: Option<u16>, acts: Vec<Act>) {
        for act in acts {
            match act {
                Act::Answer(answer) => {
                    if let Some(link) = link {
                        host.notify(link, self.handles.control_point, &answer);
                    }
                }
                Act::Tell(place) => {
                    self.log_state(place);
                    host.set_value(self.handles.endpoints[place], &self.endpoints.value(place));
                }
                Act::Changed(place) => {
                    self.log_state(place);
                    host.store_value(self.handles.endpoints[place], &self.endpoints.value(place));
                }
                Act::OpenPath(stream, direction) => host.open_data_path(stream, iso(direction)),
                Act::ClosePath(stream, direction) => host.close_data_path(stream, iso(direction)),
                Act::Send(stream, place) => self.start_microphone(stream, place),
                Act::FinishRelease(place) => (self.later)(Duration::from_millis(50), Later::Release(place)),
            }
        }
    }

    fn log_state(&self, place: usize) {
        let endpoint = &self.endpoints.all()[place];
        log(&format!("ASE {} ({}) -> {}", place + 1, endpoint.direction.name(), endpoint.state.name()));
    }

    fn start_microphone(&mut self, stream: u16, place: usize) {
        let Some(byte) = self.mic_fill else { return };
        let qos = self.endpoints.all()[place].qos;
        if qos.max_sdu == 0 || qos.sdu_interval == 0 {
            return warn(&format!(
                "CIS 0x{stream:04X}: no microphone data sent, because its SDUs have no length or time"
            ));
        }
        let Some(entry) = self.streams.iter_mut().find(|s| s.handle == stream) else { return };
        if entry.microphone.is_some() {
            return; // It goes on
        }
        entry.microphone = Some(Microphone { sdu: vec![byte; qos.max_sdu.into()], sent: 0, waiting: 0 });
        log(&format!(
            "CIS 0x{stream:04X}: sending {}-byte SDUs (0x{byte:02X}) every {:.2} ms on ASE {}",
            qos.max_sdu,
            f64::from(qos.sdu_interval) / 1000.0,
            place + 1
        ));
        (self.later)(Duration::ZERO, Later::Feed(stream, Duration::from_micros(qos.sdu_interval.into())));
    }

    fn connected(&mut self, host: &Host, link: Link) {
        let source = name_of(link.address);
        if !link.le {
            return log(&format!("classic connection from {source}"));
        }
        let now = host.le_parameters(link.handle);
        self.link = Some((link.handle, now));
        log(&format!("LE connection from {source}, {}", parameters(now)));
    }

    fn disconnected(&mut self, host: &mut Host, link: Link, reason: u8) {
        if !link.le {
            return log(&format!("classic disconnection, reason 0x{reason:02X}"));
        }
        log(&format!("LE disconnection, reason 0x{reason:02X}"));
        self.link = None;
        let acts = self.endpoints.reset();
        self.carry_out(host, None, acts);
        self.advertise(host);
    }

    fn keep_keys(&mut self, host: &Host, device: Address) {
        let kept = host.keys_of(device).map_or(Ok(()), |keys| self.keys.keep(device, keys));
        if let Err(e) = kept {
            warn(&format!("the pairing was not saved: {e}"));
        }
    }

    /// A paired source may know other services than there are now
    fn check_layout(&self, source: Address, link: u16) {
        match self.layouts.seen_by(source) {
            Ok(None) => {}
            Ok(Some(before)) => {
                log(&format!(
                    "GATT database changed ({before} -> {}): Service Changed to {}",
                    self.layouts.now(),
                    name_of(source)
                ));
                (self.later)(Duration::from_millis(500), Later::TellChange(link));
            }
            Err(e) => warn(&format!("what the source sees was not saved: {e}")),
        }
    }

    fn stream_asked(&mut self, host: &mut Host, handle: u16, group: u8, id: u8) {
        const LIMITED_RESOURCES: u8 = 0x0D;
        log(&format!("CIS request: CIG {group} CIS {id} handle 0x{handle:04X}"));
        if !self.endpoints.expects(group, id) {
            log(&format!("CIS 0x{handle:04X} rejected: no ASE is set up for it"));
            return host.reject_stream(handle, LIMITED_RESOURCES);
        }
        self.streams.push(Stream { handle, group, id, recorder: None, decoders: None, microphone: None });
        host.accept_stream(handle);
    }

    fn stream_up(&mut self, host: &mut Host, handle: u16) {
        let Some(stream) = self.streams.iter_mut().find(|s| s.handle == handle) else { return };
        let (group, id) = (stream.group, stream.id);
        let figures = host.stream_timing(handle).map(timing).unwrap_or_default();
        log(&format!("CIS established: CIG {group} CIS {id} handle 0x{handle:04X} {figures}"));
        stream.recorder = Some(Recorder::new(&self.out, handle, self.save_sdus));
        let sinks = self.endpoints.of_stream(group, id).filter(|(_, e)| e.direction == Direction::Sink);
        let numbered = sinks.map(|(place, e)| (place + 1, e));
        stream.decoders = self.player.as_ref().and_then(|player| player.attach(handle, numbered));
        let acts = self.endpoints.stream_up(handle, group, id);
        self.carry_out(host, None, acts);
    }

    fn stream_down(&mut self, host: &mut Host, handle: u16, reason: u8) {
        let Some(at) = self.streams.iter().position(|s| s.handle == handle) else { return };
        let mut stream = self.streams.swap_remove(at);
        match &mut stream.recorder {
            Some(recorder) => {
                log(&format!("CIS 0x{handle:04X} disconnected, reason 0x{reason:02X}; {}", recorder.summary()));
                recorder.close();
            }
            None => log(&format!("CIS 0x{handle:04X} failed: 0x{reason:02X}")),
        }
        if let Some(microphone) = stream.microphone {
            log(&format!("CIS 0x{handle:04X}: {} microphone SDUs sent", microphone.sent));
        }
        let acts = self.endpoints.stream_down(handle);
        self.carry_out(host, None, acts);
    }
}

fn iso(direction: Direction) -> IsoDirection {
    match direction {
        Direction::Sink => IsoDirection::Receive,
        Direction::Source => IsoDirection::Send,
    }
}

/// The interval in milliseconds, as is the timeout
fn parameters(p: Option<LeParameters>) -> String {
    p.map_or("interval unknown".into(), |p| {
        let (interval, timeout) = (f64::from(p.interval) * 1.25, u32::from(p.timeout) * 10);
        format!("interval {interval:?} ms, latency {}, timeout {timeout} ms", p.latency)
    })
}

/// `c_to_p` is from the source, `p_to_c` the way back
fn timing(t: StreamTiming) -> String {
    let both = |name: &str, [there, back]: [u32; 2]| format!("{name}_c_to_p {there}, {name}_p_to_c {back}");
    [
        format!("cig_sync_delay {}, cis_sync_delay {}", t.group_sync_delay, t.stream_sync_delay),
        both("transport_latency", t.latency),
        both("phy", t.phy.map(u32::from)),
        format!("nse {}", t.subevents),
        both("bn", t.burst.map(u32::from)),
        both("ft", t.flush_timeout.map(u32::from)),
        both("max_pdu", t.largest_pdu.map(u32::from)),
        format!("iso_interval {:?}", f64::from(t.interval) * 1.25),
    ]
    .join(", ")
}

impl Application for Probe {
    fn on_event(&mut self, host: &mut Host, event: Event) {
        match event {
            Event::Connected(link) => self.connected(host, link),
            Event::Disconnected { link, reason } => self.disconnected(host, link, reason),
            Event::EncryptionChanged(link) if link.le && link.encrypted => {
                if let Some(source) = host.identity_of(link.handle) {
                    self.check_layout(source, link.handle);
                }
            }
            Event::Paired(link) => {
                log(if link.le { "paired (bonded)" } else { "classic: paired (bonded)" });
                if let Some(source) = host.identity_of(link.handle) {
                    self.keep_keys(host, source);
                }
            }
            Event::LeKeysMade { device, .. } => {
                log("classic: keys for LE made");
                self.keep_keys(host, device);
            }
            Event::LeKeysFailed { reason, .. } => warn(&format!("classic: no keys for LE, reason 0x{reason:02X}")),
            Event::PairingFailed { reason, .. } => warn(&format!("pairing failed: {reason}")),
            Event::Written { link, handle, value } if handle == self.handles.control_point => {
                log(&format!("ASE control point write: {}", hex(&value)));
                describe::write(&value).iter().for_each(|line| log(&format!("  {line}")));
                let acts = self.endpoints.write(&value);
                self.carry_out(host, Some(link.handle), acts);
            }
            Event::IsoAsked { stream, group, id, .. } => self.stream_asked(host, stream, group, id),
            Event::IsoUp { stream } => self.stream_up(host, stream),
            Event::IsoDown { stream, reason } => self.stream_down(host, stream, reason),
            Event::SduReceived(sdu) => {
                if let Some(stream) = self.streams.iter_mut().find(|s| s.handle == sdu.stream) {
                    stream.recorder.iter_mut().for_each(|recorder| recorder.add(&sdu));
                    stream.decoders.iter_mut().for_each(|decoders| decoders.play(&sdu));
                }
            }
            Event::IsoSent { stream, count } => {
                let stream = self.streams.iter_mut().find(|s| s.handle == stream);
                if let Some(microphone) = stream.and_then(|s| s.microphone.as_mut()) {
                    microphone.waiting = microphone.waiting.saturating_sub(count.into());
                }
            }
            Event::Problem(problem) => warn(&problem),
            _ => {}
        }
    }

    fn on_lost(&mut self, why: &str) {
        if !self.closed {
            warn(why);
        }
    }
}
