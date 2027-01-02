//! Whole sessions as the core runs them, over `Arc<dyn Host>`

mod earbud;
mod fake;
mod fuzz;
mod headset;
mod hid;
mod keyboard;
mod le;
mod shared_radio;
mod usb;
mod voice;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bt_api::{
    A2dpSetup, A2dpSource as _, BusyStart, Button, CapsObserver, ConfigureError, ConnectFailure, EndpointDef, Host,
    HostEvent, InitFailure, MediaKey, RawSep, ReconnectError, RemoteSeps, RfcommError, SepHint, SetConfiguration,
};
use bt_config::afh::ControllerHistory;
use bt_proto::avdtp::signal;
use bt_proto::hci::status;
use bt_stack::operation;
use media_queue::MediaPacket;

use super::*;
use fake::{ADAPTER, Behaviour, Fake, HEADPHONES, SBC_ALL};
use usb::UsbFake;

const SBC: [u8; 4] = [0x21, 0x15, 2, 53];
const TAG: u16 = 7;
const KEY: [u8; 16] = [0x5A; 16];

/// The headphones' clock is wanted for SBC, for the test's sake
struct Observer;

impl CapsObserver for Observer {
    fn sep(&self, sep: &RawSep) -> SepHint {
        SepHint { wants_link_clock: sep.codec_type == 0, log: Some("SBC".into()) }
    }

    fn summary(&self, seps: &RemoteSeps) -> String {
        format!("{} codecs", seps.seps.len())
    }

    fn output_summary(&self, _seps: &RemoteSeps) -> String {
        String::new()
    }
}

fn config() -> HostConfig {
    let sbc = EndpointDef { tag: TAG, label: "SBC", codec_type: 0, caps: SBC_ALL.to_vec(), config: SBC.to_vec() };
    HostConfig::new(A2dpSetup { source: vec![sbc], sink: vec![], observer: Arc::new(Observer) })
}

fn try_start(fake: &Fake, config: HostConfig) -> Result<StackHost, InitFailure> {
    StackHost::start(config, Box::new(fake.clone()), Arc::default())
}

fn start(how: Behaviour) -> (Fake, Arc<dyn Host>) {
    let fake = Fake::new(how);
    let host = try_start(&fake, config()).unwrap();
    (fake, Arc::new(host))
}

fn paired() -> Behaviour {
    Behaviour { pairing_mode: true, ..Behaviour::default() }
}

fn rebuild(seps: &RemoteSeps) -> Option<SetConfiguration> {
    let sep = seps.seps.iter().find(|s| s.codec_type == 0)?;
    Some(SetConfiguration { tag: TAG, label: "SBC", remote_seid: sep.seid, codec_type: 0, info: SBC.to_vec() })
}

/// Connects the way the core does; how often it was told of a retry
fn connect(host: &dyn Host) -> (Result<RemoteSeps, ConnectFailure>, u32) {
    let mut retries = 0;
    let result = host.connect_retrying(HEADPHONES, &|| false, &mut |_, of| {
        assert_eq!(of, 3);
        retries += 1;
    });
    assert_eq!(host.last_connect_failure(), result.as_ref().err().copied());
    (result, retries)
}

fn play(host: &dyn Host) {
    let seps = connect(host).0.unwrap();
    assert!(host.configure(&rebuild(&seps).unwrap()).is_ok() && host.start_stream() && host.is_streaming());
}

/// The headphones do something, and the state follows
fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..500 {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("never: {what}");
}

fn packet(rtp: bool) -> MediaPacket {
    let mut p = MediaPacket { rtp, len: 600, timestamp: 128, ..MediaPacket::default() };
    p.data[..600].fill(0xAB);
    p
}

#[test]
fn a_session_from_start_to_shutdown() {
    let (fake, host) = start(paired());
    let events = host.take_events().unwrap();
    assert!(host.take_events().is_none());
    assert_eq!((host.hci_version(), host.controller_company()), (Some(9), Some(0x5D)));
    assert_eq!(host.local_address().as_deref(), Some("E0:00:00:00:00:01"));
    assert!(host.le_audio_capable() && !host.stalled() && host.controller_responds(Duration::from_secs(2)));
    host.set_media_payload_limit(700);
    host.set_media_keys(true);
    host.set_restore_volume(None);

    let (seps, retries) = connect(&*host);
    let seps = seps.unwrap();
    assert_eq!(retries, 0);
    // The one a phone streams to is counted only
    assert_eq!((seps.seps.len(), seps.audio_sinks, seps.audio_sinks_in_use), (1, 2, 1));
    assert_eq!(seps, host.remote_caps());
    assert!(host.is_connected() && !host.is_streaming());
    assert!(host.link_age(HEADPHONES).is_some() && host.link_came_up() == Some(HEADPHONES));
    // Our own link is not one to take over
    assert!(!host.take_link_from_device(HEADPHONES));
    let link = host.stats().link();
    assert_eq!((link.central, link.encryption_key_size), (Some(true), Some(16)));

    assert_eq!(host.configure(&rebuild(&seps).unwrap()), Ok(700));
    assert!(host.start_stream() && host.is_streaming());
    let mut media = host.take_media_sink().unwrap();
    assert!(media.send(&packet(true)));
    until("the first packet", || fake.world().media == 1);
    // RTP version 2, and the payload after its 12 bytes
    let first = fake.world().last_media.clone();
    assert_eq!((first[0], first[12]), (0x80, 0xAB));
    assert!(media.send(&packet(false)));
    until("the second packet", || fake.world().media == 2);
    assert_eq!(fake.world().last_media[0], 0xAB);
    let stats = host.stats();
    assert_eq!(stats.packets_sent.load(Ordering::Relaxed), 2);
    assert_eq!((stats.dropped(), stats.stream_starts.load(Ordering::Relaxed)), (0, 1));

    assert!(host.restart_stream() && host.is_streaming());
    assert!(host.suspend_idle_stream() && !host.is_streaming() && host.is_connected());
    assert!(!host.suspend_idle_stream() && !host.restart_stream());
    assert!(host.start_stream());
    host.return_media_sink(media);
    host.stop_stream();
    assert!(!host.is_streaming());
    host.disconnect();
    host.drop_acl_link(Duration::from_secs(5));
    assert!(!host.is_connected() && !fake.world().has_link());
    assert_eq!(host.link_age(HEADPHONES), None);
    // Asked for: not a loss
    assert!(!host.check_disconnected());
    host.shutdown();
    assert!(!fake.world().open && !host.controller_responds(Duration::from_millis(10)));
    assert_eq!(host.connect(HEADPHONES), Err(ConnectFailure::Other));
    assert_eq!(events.try_iter().collect::<Vec<_>>(), []);
}

/// Plays 60 packets, then as many as the controller has buffers for and
/// more while it completes none
#[test]
fn a_session_over_a_transport_with_room_for_one_packet() {
    for late_events in [false, true] {
        let (fake, host) = start(Behaviour { is_async: true, late_events, ..paired() });
        play(&*host);
        let mut media = host.take_media_sink().unwrap();
        // The packets held back below wait as long as a slow test machine
        // takes: by the queue's own limit they would be dropped as too old
        host.stats().queue_max_wait_ms.store(60_000, Ordering::Relaxed);
        for n in 1..=60 {
            assert!(media.send(&packet(true)));
            until("the packet", || fake.world().media == n);
        }
        fake.world().how.holds_credits = true;
        for _ in 0..12 {
            assert!(media.send(&packet(true)));
        }
        until("eight buffers full", || fake.world().media == 68);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(fake.world().media, 68);
        fake.world().gives_credits();
        until("the rest", || fake.world().media == 72);
        assert!(host.suspend_idle_stream() && host.start_stream());
        host.return_media_sink(media);
        host.stop_stream();
        host.disconnect();
        host.shutdown();
        assert_eq!((fake.world().overruns, host.stats().dropped()), (0, 0));
    }
}

#[test]
fn audio_waits_for_a_transport_without_room_for_data() {
    let (fake, host) = start(Behaviour { is_async: true, ..paired() });
    play(&*host);
    let mut media = host.take_media_sink().unwrap();
    // The packet waits as long as a slow test machine takes: by the queue's
    // own limit it would be dropped as too old
    host.stats().queue_max_wait_ms.store(60_000, Ordering::Relaxed);
    fake.world().how.no_data_room = true;
    assert!(media.send(&packet(true)));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(fake.world().media, 0);
    // Commands go on
    assert!(host.controller_responds(Duration::from_secs(2)));
    fake.world().how.no_data_room = false;
    until("the packet", || fake.world().media == 1);
}

#[test]
fn more_headphones_have_a_queue_and_a_volume_of_their_own() {
    let (fake, host) = start(Behaviour { tells_volume: true, ..paired() });
    host.set_restore_volume(Some(99));
    let mut out = host.output_connect(HEADPHONES, true).ok().unwrap();
    let slot = out.slot;
    // One connection to a device; the next headphones would get a new slot
    assert!(host.output_connect(HEADPHONES, true).is_err());
    assert!(!host.output_start(slot + 1) && host.output_configure(slot + 1, &rebuild(&out.caps).unwrap()).is_err());
    assert!(host.output_configure(slot, &rebuild(&out.caps).unwrap()).is_ok() && host.output_start(slot));
    let link = host.output_link(slot);
    assert!(link.used && link.connected && link.streaming && !link.closed && link.mtu > 0);
    // Nothing of it is the stream's
    assert!(!host.is_connected() && !host.is_streaming() && !host.device_came_back(HEADPHONES));
    let mut stream = host.take_media_sink().unwrap();
    assert!(!stream.send(&packet(true)) && out.media.send(&packet(true)));
    until("the packet", || fake.world().media == 1);
    until("AVRCP", || host.output_link(slot).avrcp);
    host.output_set_volume(slot, 40);
    until("the volume", || fake.world().volumes == [40]);
    until("its answer", || host.output_link(slot).volume == Some(40));
    assert_eq!(host.remote_volume(), None);
    host.output_close(slot);
    let link = host.output_link(slot);
    assert!(!link.used && link.closed && !link.avrcp && !fake.world().has_link() && !out.media.is_streaming());
    // Without control there is no AVRCP, and the slot is free again
    let out = host.output_connect(HEADPHONES, false).ok().unwrap();
    assert!(out.slot == slot && host.output_configure(slot, &rebuild(&out.caps).unwrap()).is_ok());
    assert!(host.output_start(slot));
    std::thread::sleep(Duration::from_millis(100));
    assert!(!host.output_link(slot).avrcp);
    fake.world().link_down(status::REMOTE_POWER_OFF);
    until("the loss", || host.output_link(slot).closed);
    assert!(!host.output_link(slot).connected && !host.check_disconnected());
    host.output_close(slot);
    assert!(!host.output_link(slot).used);
}

/// Headphones that accept the connection and never go on do not hold up the
/// others' next try
#[test]
fn more_headphones_that_do_not_finish_connecting_are_given_up() {
    use bt_api::Outputs as _;
    let fake = Fake::new(Behaviour { stays_silent: 1, ..paired() });
    let host = try_start(&fake, config()).unwrap();
    let begun = Instant::now();
    let failure = host.output_connect_within(HEADPHONES, true, Duration::from_millis(500)).err();
    assert_eq!(failure, Some(bt_api::ConnectFailure::NoAnswer));
    assert!(begun.elapsed() >= Duration::from_millis(500));
    until("the link's end", || !fake.world().has_link());
    // The slot is free, and the next try finds them ready
    let out = host.output_connect(HEADPHONES, true).ok().unwrap();
    assert!(out.slot == 0 && host.output_link(0).connected);
}

#[test]
fn a_transport_that_sends_no_more_is_a_lost_connection() {
    let (fake, host) = start(Behaviour { is_async: true, ..paired() });
    let events = host.take_events().unwrap();
    play(&*host);
    let mut media = host.take_media_sink().unwrap();
    fake.world().how.sent_is_lost = true;
    assert!(media.send(&packet(true)));
    assert_eq!(events.recv_timeout(Duration::from_secs(10)), Ok(HostEvent::TransportFailed));
    assert!(host.stalled());
}

#[test]
fn a_start_that_fails_says_how() {
    let closed = Fake::new(Behaviour { closed: true, ..Behaviour::default() });
    assert_eq!(try_start(&closed, config()).err(), Some(InitFailure::Failed));
    let dead = Fake::new(Behaviour { dead: true, ..Behaviour::default() });
    assert_eq!(try_start(&dead, config()).err(), Some(InitFailure::NoAnswer));
    assert!(!dead.world().open);
}

/// Issue #1162 on a simulated USB adapter: hung, it is told as one that does
/// not answer (which is what offers and runs a port reset), it starts once a
/// reset cleared the hang, and the stack leaves it reset at the end
#[test]
fn a_hung_usb_adapter_starts_after_a_reset_and_is_left_reset() {
    const RESET: &str = "command [03, 0c, 00]";
    let usb = UsbFake::new(Behaviour { dead: true, ..paired() });
    let start = || StackHost::start(config(), Box::new(usb.clone()), Arc::default());
    let commands = || usb.state.log().into_iter().filter(|l| l.starts_with("command")).collect::<Vec<_>>();
    assert_eq!(start().err(), Some(InitFailure::NoAnswer));
    // Opening it again without a reset changes nothing
    assert_eq!(start().err(), Some(InitFailure::NoAnswer));
    usb.fake.world().how.dead = false;
    let host: Arc<dyn Host> = Arc::new(start().unwrap());
    play(&*host);
    let before = commands().len();
    host.shutdown();
    let sent = commands();
    assert!(sent.len() > before);
    assert_eq!(sent.last().map(String::as_str), Some(RESET));
}

#[test]
fn no_answer_is_tried_three_times() {
    let pages = |n| [status::PAGE_TIMEOUT].repeat(n).into();
    let (fake, host) = start(Behaviour { pages: pages(2), ..paired() });
    let (result, retries) = connect(&*host);
    assert!(result.is_ok());
    assert_eq!((retries, fake.world().pages), (2, 3));
    // The link stays for the next connection, until it is dropped
    host.disconnect();
    assert!(connect(&*host).0.is_ok() && fake.world().pages == 3);
    host.disconnect();
    host.drop_acl_link(Duration::from_secs(5));
    fake.world().how.pages = pages(4);
    assert_eq!(connect(&*host), (Err(ConnectFailure::NoAnswer), 2));
    assert_eq!(fake.world().pages, 6);
}

#[test]
fn a_stale_key_is_replaced_and_kept_if_the_pairing_fails() {
    let (fake, host) = start(Behaviour { key: Some([1; 16]), ..Behaviour::default() });
    // Not in pairing mode: the key comes back
    assert!(host.store_link_key(HEADPHONES, KEY, 4));
    assert_eq!(connect(&*host), (Err(ConnectFailure::AuthFailed), 1));
    assert_eq!(fake.world().authentications, 2);
    let backup = host.take_pairing(HEADPHONES, true, true).unwrap();
    assert_eq!((backup.link_key, backup.adapter), (Some((KEY, 4)), Some(ADAPTER)));
    assert_eq!(host.restore_pairing(&backup), Some(1));
    // In pairing mode: the new one stays
    fake.world().how.pairing_mode = true;
    let (result, retries) = connect(&*host);
    assert!(result.is_ok());
    assert_eq!(retries, 1);
    let key = host.take_pairing(HEADPHONES, true, true).unwrap().link_key;
    assert_eq!(key.map(|k| k.0), fake.world().how.key);
    // Another adapter's keys do not go into this one's
    let other = bt_api::PairingBackup { adapter: Some([9; 6]), ..backup };
    assert_eq!(host.restore_pairing(&other), None);
}

#[test]
fn a_collision_keeps_the_key() {
    for collision in [status::LMP_TRANSACTION_COLLISION, status::DIFFERENT_TRANSACTION_COLLISION] {
        let how = Behaviour { key: Some(KEY), ..Behaviour::default() };
        let (fake, host) = start(how);
        host.store_link_key(HEADPHONES, KEY, 4);
        // The engine waits for the device to encrypt; the device drops the
        // link instead
        fake.world().how.auth = [collision].into();
        let (result, retries) = connect(&*host);
        assert!(result.is_ok(), "{result:?}");
        assert!(retries <= 1);
        assert_eq!(host.take_pairing(HEADPHONES, true, false).unwrap().link_key, Some((KEY, 4)));
    }
}

#[test]
fn a_key_too_short_is_refused() {
    let (fake, host) = start(Behaviour { key_size: 5, ..paired() });
    assert_eq!(connect(&*host), (Err(ConnectFailure::AuthFailed), 0));
    // The answer can come just before the link goes
    until("the link is gone", || !fake.world().has_link());
}

#[test]
fn a_device_that_ends_the_link_is_paged_again_only_on_an_old_one() {
    let (fake, host) = start(Behaviour { ends_link: 1, ..paired() });
    assert_eq!(connect(&*host), (Err(ConnectFailure::Refused), 0));
    // The device's own link, which it ends as the connect begins
    fake.world().connects();
    until("the device's link", || host.link_age(HEADPHONES).is_some());
    fake.world().how.ends_link = 1;
    let (result, retries) = connect(&*host);
    assert!(result.is_ok());
    assert_eq!((retries, fake.world().pages), (1, 2));
}

#[test]
fn a_device_that_refuses_on_its_own_link_may_open_a2dp_itself() {
    let (fake, host) = start(Behaviour { refuses_a2dp: 1, ..paired() });
    let events = host.take_events().unwrap();
    fake.world().connects();
    assert_eq!(events.recv_timeout(Duration::from_secs(5)), Ok(HostEvent::DeviceConnected(HEADPHONES)));
    assert_eq!(connect(&*host), (Err(ConnectFailure::Refused), 0));
    assert!(fake.world().has_link());
    fake.world().opens_signaling();
    assert_eq!(events.recv_timeout(Duration::from_secs(5)), Ok(HostEvent::DeviceConnected(HEADPHONES)));
    assert!(connect(&*host).0.is_ok());
    assert_eq!(fake.world().pages, 0);
    // The channel taken and closed: the link is dropped and a new one tried
    let (fake, host) = start(Behaviour { closes_a2dp: 1, ..paired() });
    fake.world().connects();
    until("the device's link", || host.link_age(HEADPHONES).is_some());
    let (result, retries) = connect(&*host);
    assert!(result.is_ok(), "{result:?}");
    assert_eq!((retries, fake.world().pages), (1, 1));
    // Refused on a link of ours: it ends
    let (fake, host) = start(Behaviour { refuses_a2dp: 1, ..paired() });
    assert_eq!(connect(&*host), (Err(ConnectFailure::Refused), 0));
    until("the link is gone", || !fake.world().has_link());
}

#[test]
fn a_device_that_goes_silent_is_tried_again() {
    let (fake, host) = start(Behaviour { stays_silent: 1, ..paired() });
    let (result, retries) = connect(&*host);
    assert!(result.is_ok());
    assert_eq!((retries, fake.world().pages), (1, 2));
}

#[test]
fn a_connect_is_cancelled() {
    let (_fake, host) = start(Behaviour { pages: [0xFF, 0xFF].into(), ..paired() });
    let canceller = host.canceller();
    let waiting = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        canceller.cancel();
    });
    assert_eq!(connect(&*host), (Err(ConnectFailure::Cancelled), 0));
    waiting.join().unwrap();
    // The next one of the user's is not
    let (_fake, host) = start(paired());
    host.cancel_pending_waits();
    let seps = connect(&*host).0.unwrap();
    // A cancel holds for what follows it
    host.cancel_pending_waits();
    assert_eq!(host.configure(&rebuild(&seps).unwrap()), Err(ConfigureError::NoAnswer));
}

#[test]
fn a_configuration_can_be_refused() {
    let (_fake, host) = start(Behaviour { refuses_config: true, ..paired() });
    let sbc = |seid| SetConfiguration { remote_seid: seid, ..rebuild_free() };
    assert_eq!(host.configure(&sbc(1)), Err(ConfigureError::NotConnected));
    assert!(!host.start_stream());
    connect(&*host).0.unwrap();
    assert_eq!(host.configure(&sbc(1)), Err(ConfigureError::Refused));
    assert_eq!(host.configure(&SetConfiguration { tag: 99, ..sbc(1) }), Err(ConfigureError::Refused));
    assert!(!host.start_stream() && host.is_connected());
}

fn rebuild_free() -> SetConfiguration {
    SetConfiguration { tag: TAG, label: "SBC", remote_seid: 1, codec_type: 0, info: SBC.to_vec() }
}

#[test]
fn a_lost_stream_comes_back() {
    let (fake, host) = start(paired());
    let events = host.take_events().unwrap();
    assert!(matches!(host.reconnect(&rebuild), Err(ReconnectError::Failed)));
    play(&*host);
    let mut media = host.take_media_sink().unwrap();
    fake.world().link_down(status::CONNECTION_TIMEOUT);
    until("the loss", || !host.is_streaming());
    assert!(host.check_disconnected() && !host.check_disconnected());
    assert!(!host.is_connected() && !host.lost_to_the_device());
    assert!(!media.send(&packet(true)));
    assert_eq!(events.try_iter().collect::<Vec<_>>(), [HostEvent::ConnectionLost]);

    let r = host.reconnect(&rebuild).unwrap();
    // The device takes 895 bytes, 12 of them for the RTP header
    assert_eq!((r.mtu, r.config), (883, rebuild_free()));
    assert!(host.is_streaming() && media.send(&packet(true)));
    // The codec is gone: nothing is left connected
    fake.world().link_down(status::REMOTE_POWER_OFF);
    until("the loss", || host.check_disconnected());
    assert!(host.lost_to_the_device());
    assert!(matches!(host.reconnect(&|_| None), Err(ReconnectError::CodecGone)));
    assert!(!host.is_connected() && !host.check_disconnected());
    host.drop_acl_link(Duration::from_secs(5));
    assert!(!fake.world().has_link());
    // A user's stop holds across the attempts
    host.cancel_pending_waits();
    let pages = fake.world().pages;
    assert!(matches!(host.reconnect(&rebuild), Err(ReconnectError::Failed)));
    assert_eq!(fake.world().pages, pages);
}

#[test]
fn headphones_that_close_the_stream_are_lost() {
    let (fake, host) = start(paired());
    play(&*host);
    fake.world().closes_signaling();
    until("the loss", || host.check_disconnected());
    assert!(!fake.world().has_link() && !host.lost_to_the_device());
}

/// The core drops a slow link to connect again (#1298)
#[test]
fn a_link_dropped_under_a_stream_is_lost() {
    let (fake, host) = start(paired());
    play(&*host);
    host.drop_acl_link(Duration::from_secs(5));
    until("the loss", || host.check_disconnected());
    assert!(!fake.world().has_link() && !host.is_connected() && !host.lost_to_the_device());
}

#[test]
fn a_device_that_connects_itself_is_told_and_used() {
    let (fake, host) = start(paired());
    let events = host.take_events().unwrap();
    fake.world().connects();
    assert_eq!(events.recv_timeout(Duration::from_secs(5)), Ok(HostEvent::DeviceConnected(HEADPHONES)));
    assert!(host.device_came_back(HEADPHONES) && !host.device_came_back(HEADPHONES));
    fake.world().opens_signaling();
    until("its endpoints", || fake.world().signals.contains(&signal::GET_ALL_CAPABILITIES));
    assert!(!host.is_connected());
    assert!(host.take_link_from_device(HEADPHONES) && !host.take_link_from_device(HEADPHONES));
    play(&*host);
    assert_eq!(fake.world().pages, 0);
    // The device paged, so the role was asked for (Switch Role)
    assert!(fake.world().commands.contains(&0x080B));
    assert!(host.release_classic_link(HEADPHONES) && !host.release_classic_link(HEADPHONES));
    assert!(!host.check_disconnected());
}

#[test]
fn an_adapter_pulled_out_stalls_the_stack() {
    let (fake, host) = start(paired());
    let events = host.take_events().unwrap();
    play(&*host);
    fake.world().unplug();
    assert_eq!(events.recv_timeout(Duration::from_secs(5)), Ok(HostEvent::TransportFailed));
    assert!(host.stalled() && !host.is_streaming() && !host.controller_responds(Duration::from_secs(1)));
    assert_eq!(connect(&*host), (Err(ConnectFailure::Stalled), 0));
    assert!(matches!(host.reconnect(&rebuild), Err(ReconnectError::Failed)));
    host.shutdown_lost();
}

/// The levels of the lines this crate logs about the end of the stack
#[derive(Clone, Default)]
struct EndLines(Arc<Mutex<Vec<(tracing::Level, String)>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for EndLines {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        struct Text(String);
        impl tracing::field::Visit for Text {
            fn record_debug(&mut self, _: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.0 += &format!("{value:?}");
            }
        }
        let mut text = Text(String::new());
        event.record(&mut text);
        if text.0.starts_with("Bluetooth stack st") {
            lock(&self.0).push((*event.metadata().level(), text.0));
        }
    }
}

#[test]
fn an_adapter_that_goes_as_the_pc_sleeps_is_no_error() {
    use tracing_subscriber::layer::SubscriberExt;
    // nextest runs each test in a process of its own; under cargo test the
    // other tests' lines come here as well
    let lines = EndLines::default();
    let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry().with(lines.clone()));
    let end = |expected, why: &str| {
        let (fake, host) = start(paired());
        let events = host.take_events().unwrap();
        expect_transport_loss(expected);
        fake.world().pc().fail(why);
        assert_eq!(events.recv_timeout(Duration::from_secs(5)), Ok(HostEvent::TransportFailed));
        expect_transport_loss(false);
        assert!(host.stalled());
        let lines = lock(&lines.0);
        lines.iter().find(|l| l.1.ends_with(why)).map(|l| (l.0, l.1.clone())).unwrap()
    };
    let slept = "Bluetooth stack stopped as expected: gone to sleep".to_owned();
    assert_eq!(end(true, "gone to sleep"), (tracing::Level::INFO, slept));
    let broke = "Bluetooth stack stalled: broken".to_owned();
    assert_eq!(end(false, "broken"), (tracing::Level::ERROR, broke));
}

#[test]
fn volume_and_buttons() {
    let (fake, host) = start(Behaviour { tells_volume: true, ..paired() });
    let events = host.take_events().unwrap();
    host.set_restore_volume(Some(40));
    connect(&*host).0.unwrap();
    until("the volume from before", || host.remote_volume() == Some(40));
    let next = || events.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(next(), HostEvent::Volume(40));
    host.request_volume(50);
    assert_eq!(next(), HostEvent::Volume(50));
    fake.world().turns_volume(70);
    assert_eq!((next(), host.remote_volume()), (HostEvent::Volume(70), Some(70)));
    let button = |pressed| HostEvent::Button { button: Button::Play, pressed, le_audio: false };
    fake.world().presses(operation::PLAY);
    assert_eq!([next(), next(), next()], [button(true), HostEvent::MediaKey(MediaKey::PlayPause), button(false)]);
    host.set_media_keys(false);
    fake.world().presses(operation::PLAY);
    assert_eq!([next(), next()], [button(true), button(false)]);
    assert_eq!(fake.world().volumes, [40, 50]);
    host.disconnect();
    until("the volume to be unknown", || host.remote_volume().is_none());
}

#[test]
fn devices_around_and_their_names() {
    let (fake, host) = start(paired());
    let mut shown = Vec::new();
    let found = host.scan_with(3, &mut |d| shown.push(d[0].name.clone()));
    // Without a name in its answer it was asked for it
    assert_eq!(shown, ["", "Fake"]);
    assert_eq!((found.len(), found[0].addr, found[0].rssi), (1, HEADPHONES, -40));
    assert!(found[0].is_audio() && !host.scan_stopped());
    assert_eq!(host.remote_name(HEADPHONES).as_deref(), Some("Fake"));
    // Stopped by the user as the first device is listed
    fake.world().how.endless_inquiry = true;
    let found = host.scan_with(60, &mut |_| host.stop_scan());
    assert!(host.scan_stopped() && found.len() == 1);
    assert_eq!(fake.world().commands.last(), Some(&0x0402));
}

#[test]
fn a_makers_own_services() {
    use bt_api::{L2capCloseReason as Reason, L2capError, L2capEvent, L2capSink, ServicesError};
    let (fake, host) = start(paired());
    let (tx, told) = mpsc::channel();
    let sink = move || -> L2capSink {
        let tx = tx.clone();
        Box::new(move |id, event| tx.send((id, event)).is_ok())
    };
    assert_eq!(host.l2cap_open(HEADPHONES, fake::VENDOR, sink()), Err(L2capError::NotConnected));
    assert_eq!(host.device_services(HEADPHONES), Err(ServicesError::NotConnected));
    play(&*host);
    assert_eq!(host.device_services(HEADPHONES), Ok(vec![]));
    let rfcomm = host.rfcomm_open(HEADPHONES, [7; 16], Box::new(|_, _| true));
    assert_eq!(rfcomm, Err(RfcommError::ServiceNotFound));
    assert_eq!(host.rfcomm_send(1, vec![1]).wait(), Err(RfcommError::NoChannel));

    let next = || told.recv_timeout(Duration::from_secs(5)).unwrap();
    let ours = host.l2cap_open(HEADPHONES, fake::VENDOR, sink()).unwrap();
    assert_eq!(host.l2cap_send(ours.id, vec![1, 2]).wait(), Ok(()));
    assert_eq!(next(), (ours.id, L2capEvent::Data(vec![1, 2])));
    let too_long = vec![0; usize::from(ours.mtu) + 1];
    assert_eq!(host.l2cap_send(ours.id, too_long).wait(), Err(L2capError::TooLong));
    assert_eq!(
        (host.l2cap_close(ours.id).wait(), host.l2cap_close(ours.id).wait()),
        (Ok(()), Err(L2capError::NoChannel))
    );

    let listener = host.l2cap_listen(HEADPHONES, fake::VENDOR, Box::new(move || Some(sink()))).unwrap();
    fake.world().opens(fake::VENDOR);
    let (theirs, L2capEvent::Opened(opened)) = next() else { panic!() };
    assert!(theirs == opened.id && theirs != ours.id && theirs != listener);
    host.disconnect();
    assert_eq!(next(), (theirs, L2capEvent::Closed(Reason::Disconnected)));
    // It went with the connection
    assert_eq!(host.l2cap_unlisten(listener).wait(), Err(L2capError::NoChannel));
}

#[test]
fn a_shutdown_closes_a_running_stream() {
    let (fake, host) = start(paired());
    let events = host.take_events().unwrap();
    play(&*host);
    host.shutdown();
    let w = fake.world();
    assert!(!w.open && !w.has_link() && w.signals.ends_with(&[signal::CLOSE]));
    drop(w);
    assert!(!host.is_streaming() && !host.stalled());
    assert_eq!(events.try_iter().collect::<Vec<_>>(), []);
}

#[test]
fn channels_are_left_to_wifi() {
    let fake = Fake::new(paired());
    let mut config = config();
    config.channels = Some(Box::new(|policy: &str, _: &ControllerHistory| {
        (policy == "6").then(|| ChannelChoice { map: [0x0F; 10], usable: 40, avoided: "6".into() })
    }));
    let host = try_start(&fake, config).unwrap();
    let host: &dyn Host = &host;
    let sent = || fake.world().commands.iter().filter(|&&c| c == 0x0C3F).count();
    host.set_afh_policy("6");
    until("the channels", || sent() == 1);
    assert_eq!((host.stats().radio().afh_usable, &*host.stats().radio().afh_avoided), (Some(40), "6"));
    host.set_afh_policy("off");
    until("all channels again", || sent() == 2);
}

#[test]
fn the_controllers_own_channel_map_reaches_the_chooser() {
    // The first 8 channels are left out
    let map = [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    let fake = Fake::new(Behaviour { channels: Some((1, map)), ..paired() });
    let (tx, seen) = mpsc::channel();
    let mut config = config();
    config.channels = Some(Box::new(move |policy: &str, controller: &ControllerHistory| {
        let _ = tx.send((policy.to_owned(), controller.readings()));
        None
    }));
    let host = try_start(&fake, config).unwrap();
    let host: &dyn Host = &host;
    let next = || seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(next(), ("auto".into(), 0));
    play(host);
    until("a reading", || host.stats().radio().afh_map.is_some());
    let radio = host.stats().radio();
    // Bit 79 is no channel
    assert_eq!((radio.afh_in_use, radio.afh_map.unwrap()[9]), (Some(71), 0x7F));
    let ask = |policy: &str| {
        host.set_afh_policy(policy);
        next()
    };
    let (policy, readings) = ask("blend-mild");
    assert!(policy == "blend-mild" && readings > 0);
    // The next link's maps are other ones
    assert!(host.release_classic_link(HEADPHONES));
    assert_eq!(ask("off"), ("off".into(), 0));
    assert_eq!(host.stats().radio().afh_map, None);
}

/// Without the first 8 channels
const FEWER: [u8; 10] = [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];
const BUSY: Option<BusyStart> = Some(BusyStart { afh_wait: Duration::from_secs(20), leave_bad_channels: true });

/// A host that leaves those out, on a controller with adaptive hopping off
fn start_with_channels(how: Behaviour) -> (Fake, Arc<dyn Host>) {
    let fake = Fake::new(Behaviour { channels: Some((0, FEWER)), ..how });
    let mut config = config();
    config.channels = Some(Box::new(|_: &str, _: &ControllerHistory| {
        Some(ChannelChoice { map: FEWER, usable: 71, avoided: "1".into() })
    }));
    let host = try_start(&fake, config).unwrap();
    until("the channels", || fake.world().commands.contains(&0x0C3F));
    host.set_busy_start(BUSY);
    (fake, Arc::new(host))
}

#[test]
fn a_busy_stream_waits_for_its_channels() {
    let (fake, host) = start_with_channels(paired());
    let seps = connect(&*host).0.unwrap();
    assert!(host.configure(&rebuild(&seps).unwrap()).is_ok());
    std::thread::scope(|s| {
        let started = s.spawn(|| host.start_stream());
        until("a reading", || fake.world().commands.iter().filter(|&&c| c == 0x1406).count() > 2);
        // Adaptive hopping is on, but not yet over the channels asked for
        fake.world().how.channels = Some((1, [0xFF; 10]));
        std::thread::sleep(Duration::from_millis(600));
        assert!(!host.is_streaming() && !fake.world().signals.contains(&signal::START));
        fake.world().how.channels = Some((1, FEWER));
        assert!(started.join().unwrap());
    });
    // Only the first start waits
    fake.world().how.channels = Some((1, [0xFF; 10]));
    assert!(host.restart_stream());
}

#[test]
fn a_wait_for_the_channels_ends_with_the_connection() {
    let (fake, host) = start_with_channels(paired());
    let seps = connect(&*host).0.unwrap();
    assert!(host.configure(&rebuild(&seps).unwrap()).is_ok());
    std::thread::scope(|s| {
        let started = s.spawn(|| host.start_stream());
        until("a reading", || fake.world().commands.contains(&0x1406));
        fake.world().link_down(status::CONNECTION_TIMEOUT);
        assert!(!started.join().unwrap());
    });
    let seps = connect(&*host).0.unwrap();
    assert!(host.configure(&rebuild(&seps).unwrap()).is_ok());
    std::thread::scope(|s| {
        let started = s.spawn(|| host.start_stream());
        std::thread::sleep(Duration::from_millis(300));
        host.cancel_pending_waits();
        assert!(!started.join().unwrap());
    });
    assert!(!fake.world().signals.contains(&signal::START));
}

#[test]
fn another_makers_controller_is_not_waited_for() {
    // CSR
    let (fake, host) = start_with_channels(Behaviour { company: 0x0A, ..paired() });
    play(&*host);
    fake.world().how.channels = Some((1, FEWER));
    until("a reading", || host.stats().radio().afh_map == Some(FEWER));
}

/// Told between two packets, an RTL8761BU's link would not take the channels
/// over
#[test]
fn channels_change_while_the_media_rests() {
    const READ_MAP: u16 = 0x1406;
    const CLASSIFY: u16 = 0x0C3F;
    let switch = |on| {
        let t = bt_api::media_tuning::MediaTuning { leave_bad_channels: on, ..Default::default() };
        bt_api::media_tuning::set(t);
    };
    let mut rounds = vec![(true, true), (true, false), (false, true)];
    let mut slow = 0;
    while let Some((rtl8761bu, developer)) = rounds.pop() {
        switch(developer);
        let fake = Fake::new(Behaviour { channels: Some((1, FEWER)), ..paired() });
        let mut config = HostConfig { rtl8761bu, ..config() };
        config.channels = Some(Box::new(|policy: &str, _: &ControllerHistory| {
            (policy != "auto").then(|| ChannelChoice { map: FEWER, usable: 71, avoided: "1".into() })
        }));
        let host: Arc<dyn Host> = Arc::new(try_start(&fake, config).unwrap());
        host.set_busy_start(Some(BusyStart { afh_wait: Duration::ZERO, leave_bad_channels: true }));
        play(&*host);
        let mut media = host.take_media_sink().unwrap();
        assert!(media.send(&packet(true)));
        until("the first packet", || fake.world().media == 1);
        // The controller keeps the next one for a while
        fake.world().how.holds_credits = true;
        assert!(media.send(&packet(true)));
        until("the second packet", || fake.world().media == 2);
        let before = fake.world().commands.len();
        let rest = Instant::now();
        host.set_afh_policy("1");
        let since = |c: u16| fake.world().commands[before..].contains(&c);
        if !(rtl8761bu && developer) {
            until("the channels at once", || since(CLASSIFY));
            continue;
        }
        until("the choice", || host.stats().radio().afh_usable == Some(71));
        std::thread::sleep(Duration::from_millis(40));
        assert!(!since(CLASSIFY));
        assert!(media.send(&packet(true)));
        fake.world().gives_credits();
        // The media rests 150 ms at most. A machine that took longer to get
        // here shows nothing about the order: once more
        if rest.elapsed() > Duration::from_millis(100) {
            slow += 1;
            assert!(slow < 20, "the machine is too slow for the rest");
            host.shutdown();
            rounds.push((rtl8761bu, developer));
            continue;
        }
        until("the channels", || since(CLASSIFY));
        until("the media goes on", || fake.world().media == 3);
        let w = fake.world();
        let told = w.commands[before..].iter().position(|&o| o == CLASSIFY).unwrap();
        // Read where the command arrived: by now the media may have gone on
        assert_eq!(w.media_before[before + told], 2, "the media rests");
        assert!(w.commands[before + told..].contains(&READ_MAP));
        drop(w);
        assert_eq!(host.stats().queue_drops.load(Ordering::Relaxed), 0);
        host.shutdown();
    }
}

/// Connects and starts a stream as [`BusyStart`] has it, without a wait
fn play_busy(host: &dyn Host) {
    host.set_busy_start(Some(BusyStart { afh_wait: Duration::ZERO, leave_bad_channels: false }));
    play(host);
}

#[test]
fn no_device_can_connect_while_a_busy_stream_plays() {
    let (fake, host) = start(paired());
    let scans = || fake.world().scans.clone();
    play_busy(&*host);
    until("page scan off", || scans() == [2, 0]);
    host.stop_stream();
    until("page scan on", || scans() == [2, 0, 2]);
    assert!(host.start_stream());
    until("page scan off again", || scans() == [2, 0, 2, 0]);
    host.disconnect();
    until("page scan on at the end", || scans() == [2, 0, 2, 0, 2]);
    // They can come back after a loss, and the next stream is a light one
    play_busy(&*host);
    until("page scan off", || scans().len() == 6);
    fake.world().link_down(status::CONNECTION_TIMEOUT);
    until("page scan on after the loss", || scans() == [2, 0, 2, 0, 2, 0, 2]);
    host.set_busy_start(None);
    play(&*host);
    host.disconnect();
    assert_eq!(scans().len(), 7);
}

#[test]
fn devices_can_connect_beside_other_streams() {
    // A light one, and one on a CSR controller
    let (fake, host) = start(paired());
    play(&*host);
    host.disconnect();
    assert_eq!(fake.world().scans, [2]);
    let (fake, host) = start(Behaviour { company: 0x0A, ..paired() });
    play_busy(&*host);
    host.disconnect();
    assert_eq!(fake.world().scans, [2]);
}

#[test]
fn a_stream_asks_for_a_short_poll_interval() {
    // Guaranteed, 20 kB/s twice, 7.5 ms, any variation
    const ASKED: [u8; 18] = [0, 2, 0x20, 0x4E, 0, 0, 0x20, 0x4E, 0, 0, 0x4C, 0x1D, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF];
    let (fake, host) = start(paired());
    let asked = || fake.world().qos.clone();
    play(&*host);
    until("the poll interval", || asked() == [ASKED]);
    host.stop_stream();
    assert!(host.start_stream());
    until("the poll interval again", || asked() == [ASKED; 2]);
    // The headphones lead now: theirs to decide
    fake.world().leads();
    until("their role", || host.stats().link().central == Some(false));
    host.stop_stream();
    assert!(host.start_stream() && host.controller_responds(Duration::from_secs(2)));
    assert_eq!(asked().len(), 2);
    // Refused values change nothing
    let (fake, host) = start(Behaviour { refuses_qos: 0x2D, ..paired() });
    play(&*host);
    until("the poll interval", || fake.world().qos.len() == 1);
    assert!(host.controller_responds(Duration::from_secs(2)) && host.is_streaming());
    for how in [Behaviour { company: 0x0A, ..paired() }, Behaviour { no_qos_setup: true, ..paired() }] {
        let (fake, host) = start(how);
        play(&*host);
        assert!(host.controller_responds(Duration::from_secs(2)));
        assert!(!fake.world().commands.contains(&0x0807));
    }
}

/// A folder of the test's own
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("bt-stack-host-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The folder whose files no write gets to for now
static BUSY_DISK: (Mutex<Option<PathBuf>>, Condvar) = (Mutex::new(None), Condvar::new());

/// While it is there. The thread that saves files is stuck from the start.
struct BusyDisk {
    _saver: Arc<Saver>,
    /// One test at a time
    _turn: MutexGuard<'static, ()>,
}

impl BusyDisk {
    fn new(folder: &Folder) -> BusyDisk {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        *BUSY_DISK.0.lock().unwrap() = Some(folder.0.clone());
        let saver = Arc::new(Saver::start().unwrap());
        bt_store::le_sets::save(&folder.0.join("busy"), &[], Some(&saver));
        BusyDisk { _saver: saver, _turn: turn }
    }
}

impl Drop for BusyDisk {
    fn drop(&mut self) {
        *BUSY_DISK.0.lock().unwrap() = None;
        BUSY_DISK.1.notify_all();
    }
}

/// The program encrypts the pairing files; made-up keys need none. One hook
/// for all tests of the process: the first one set stays.
fn use_plain_files() {
    bt_store::secret_files::set(bt_store::secret_files::SecretFiles {
        read: |path| std::fs::read(path),
        write: |path, data| {
            let busy = |folder: &mut Option<PathBuf>| folder.as_ref().is_some_and(|f| path.starts_with(f));
            let _free = BUSY_DISK.1.wait_while(BUSY_DISK.0.lock().unwrap(), busy).unwrap();
            // Others read it meanwhile
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, data)?;
            std::fs::rename(&tmp, path)
        },
    });
}

#[test]
fn keys_are_kept_in_the_adapters_file() {
    let folder = Folder::new("keys");
    use_plain_files();
    let start = |fake: &Fake| {
        let config = HostConfig { link_key_file: Some(folder.0.join("link_keys.txt")), ..config() };
        try_start(fake, config).unwrap()
    };
    let fake = Fake::new(paired());
    let host: Arc<dyn Host> = Arc::new(start(&fake));
    connect(&*host).0.unwrap();
    host.shutdown();
    // The next run knows it: no pairing
    fake.world().how.pairing_mode = false;
    let host: Arc<dyn Host> = Arc::new(start(&fake));
    assert_eq!(connect(&*host).1, 0);
    host.disconnect();
    assert!(host.forget_link_key(HEADPHONES));
    host.shutdown();
    let host: Arc<dyn Host> = Arc::new(start(&fake));
    assert!(host.take_pairing(HEADPHONES, true, true).unwrap().is_empty());
}

/// A pairing's key is stored on the stack's thread, which other headphones'
/// audio needs meanwhile
#[test]
fn a_pairing_does_not_wait_for_the_disk() {
    let folder = Folder::new("pairing-busy-disk");
    use_plain_files();
    let shared = folder.0.join("link_keys.txt");
    let fake = Fake::new(paired());
    let host = try_start(&fake, HostConfig { link_key_file: Some(shared.clone()), ..config() }).unwrap();
    let host: Arc<dyn Host> = Arc::new(host);
    let keys = || std::fs::read_to_string(&shared).unwrap_or_default().lines().filter(|l| !l.starts_with('#')).count();
    let busy = BusyDisk::new(&folder);
    play(&*host);
    // The core knows the key, the disk does not
    assert_eq!(bt_store::link_keys::entries_for_adapter(&shared, None).len(), 1);
    assert_eq!(keys(), 0);
    drop(busy);
    host.shutdown();
    assert_eq!(keys(), 1);
}

#[test]
fn a_role_that_is_off_answers_at_once() {
    let (_fake, host) = start(paired());
    assert!(!host.gatt_ready() && !host.le_ready() && !host.asha_ready());
    assert!(!host.voice_enabled() && !host.hid_enabled() && host.hid_sink().is_none());
    assert!(!host.hid_le_ready() && !host.hid_le_unavailable() && host.hid_connected().is_empty());
    assert_eq!(host.hid_connect(HEADPHONES), Err(status::COMMAND_DISALLOWED));
    assert!(host.remote_volume().is_none() && !host.volume_watch().is_zero());
    assert_eq!(host.le_iso_buffers(), (0, 0));
}

/// Over the USB transport itself
#[test]
fn a_chip_tool_leaves_a_usb_adapter_as_it_was() {
    use bt_chips::tool::Tool;
    use bt_hci::UsbNeeds;
    use bt_hci::capture::HciCapture;
    let run = |usb: &UsbFake, tool| {
        run_tool(ToolSetup {
            tool,
            transport: Box::new(usb.clone()),
            usb: UsbNeeds::default(),
            capture: HciCapture::new(),
            firmware_dir: PathBuf::new(),
        })
    };
    let usb = UsbFake::new(Behaviour::default());
    let report = run(&usb, Tool::probe());
    assert_eq!((report.error.as_deref(), report.steps.len()), (None, 9));
    assert!(report.steps[..8].iter().all(|s| s.answer.is_some()), "{report:?}");
    assert!(report.usb.is_some_and(|u| !u.device.is_empty()));
    // No reset, neither before nor after
    assert_eq!(usb.fake.world().commands, [0x1001, 0x1009, 0x1002, 0x1003, 0x1005, 0x0C14, 0x2003, 0x2002]);
    // One that answers nothing: that is told, too
    let usb = UsbFake::new(Behaviour { dead: true, ..Behaviour::default() });
    let report = run(&usb, Tool::script(bt_chips::script::parse("wait 1\nhci 1001").unwrap()));
    assert!(report.error.unwrap().starts_with("line 2: "));
}
