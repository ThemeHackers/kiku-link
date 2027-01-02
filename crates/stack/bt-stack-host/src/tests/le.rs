//! LE devices as the core asks for them

use bt_api::{
    Asha, CtkdOutcome, GattClient, ImportedLeBond, LE_CONNECT_TIMED_OUT, LE_NO_ANSWER, LE_NO_LINK,
    LE_PAIRING_NOT_ASKED, LE_PAIRING_REFUSED, LeAddr, LeBondAdded, LeCentral, LeDeviceId, LeLinkParams, LeSinkEvent,
    LeSinkSetup, LeSinkTool, LeUnicast, Pairing,
};

use super::earbud::{EARBUD, EARBUD_KEY, VALUE};
use super::*;

const ADDR: LeAddr = LeAddr { addr: EARBUD, addr_type: 1 };
const WAIT: Duration = Duration::from_secs(10);

fn start_le(devices: bool) -> (Fake, StackHost) {
    let fake = Fake::new(Behaviour { le: true, ..paired() });
    let le = Some(LeSetup {
        files: BondFiles::default(),
        audio: devices.then(LeAudio::default),
        asha: false,
        cross_keys: true,
    });
    let host = try_start(&fake, HostConfig { le, ..config() }).unwrap();
    (fake, host)
}

pub(super) fn bond(ltk: [u8; 16]) -> ImportedLeBond {
    ImportedLeBond {
        identity_addr_type: 1,
        identity_addr: EARBUD,
        irk: [0; 16],
        ltk,
        key_size: 16,
        ediv: 0,
        rand: [0; 8],
        authenticated: false,
        secure_connection: true,
    }
}

/// With the earbud's key
fn start_bonded() -> (Fake, StackHost) {
    let (fake, host) = start_le(true);
    assert_eq!(host.add_le_bond(HEADPHONES, bond(EARBUD_KEY)), Some(LeBondAdded::Added));
    (fake, host)
}

#[test]
fn an_earbud_is_found_connected_and_read() {
    let (fake, host) = start_bonded();
    assert!(host.le_ready() && host.gatt_ready());
    assert_eq!(host.le_iso_buffers(), (0x78, 6));
    let (i, found) = host.le_find_any(&[[9; 6], EARBUD], WAIT).unwrap();
    assert_eq!((i, found.addr, found.name.as_str(), found.le_audio), (1, ADDR, "Bud", true));
    let id = host.le_connect_with_keys(ADDR, WAIT).unwrap();
    // There already
    assert_eq!(host.le_connect(ADDR, "Bud", WAIT), Ok(id));
    let info = &host.le_devices()[0];
    assert!(info.connected && info.ready && info.has_ascs && info.name == "Bud");
    let services = host.le_services(id);
    assert_eq!((services.len(), services[0].uuid16, services[0].primary), (1, 0x184E, true));
    let c = &services[0].chars[0];
    assert_eq!((c.uuid16, c.start_handle, c.value_handle, c.end_handle, c.properties), (0x2BC6, 2, VALUE, 4, 0x1A));

    assert_eq!(host.le_read(id, VALUE), Ok(vec![0xAB, 0xCD]));
    assert_eq!(host.le_read(id, 9), Err(0x0A));
    assert_eq!(host.le_write(id, VALUE, vec![1]), Ok(()));
    assert_eq!(host.le_write_command(id, VALUE, vec![2]), Ok(()));
    let values = host.le_watch(id, VALUE).unwrap();
    assert_eq!(values.recv_timeout(WAIT), Ok(vec![0x77]));
    assert_eq!(host.le_watch(id, 9).err(), Some(0x0A));
    // Both writes, then the client configuration: notifications
    assert_eq!(fake.world().earbud.written, [1, 2, 1, 0]);
    assert_eq!(host.le_link_interval(id), Some(24));
    assert_eq!(host.le_set_link_interval(id, 48, 500), Ok(()));
    assert_eq!((host.le_link_interval(id), host.le_down_reason(id)), (Some(48), None));

    fake.world().earbud_goes(0x13);
    until("its end", || !host.le_connected(id));
    assert_eq!(host.le_down_reason(id), Some(0x13));
    assert!(values.recv_timeout(WAIT).is_err() && host.le_services(id).is_empty());
    assert_eq!(host.le_read(id, VALUE), Err(LE_NO_ANSWER));
    assert_eq!(host.le_set_link_interval(id, 48, 500), Err(0x02));
    // The same device again
    assert_eq!(host.le_connect_with_keys(ADDR, WAIT), Ok(id));
    host.le_disconnect_all();
    assert!(!host.le_connected(id));
    assert_eq!(host.le_down_reason(id), Some(0x16));
    assert_eq!(fake.world().earbud.pairings, 0);
}

/// Headphones subscribe to the PC's media player while they play. Each
/// subscription is saved, and audio would stop if its thread waited for that.
#[test]
fn subscribing_does_not_wait_for_the_disk() {
    use_plain_files();
    let folder = Folder::new("busy-disk");
    let shared = folder.0.join("le_audio_bonds.tlv");
    let fake = Fake::new(Behaviour { le: true, ..paired() });
    let files = BondFiles { bonds: Some(shared.clone()), imported: None };
    let le = Some(LeSetup { files, audio: Some(LeAudio::default()), asha: false, cross_keys: false });
    let host = try_start(&fake, HostConfig { le, ..config() }).unwrap();
    assert_eq!(host.add_le_bond(HEADPHONES, bond(EARBUD_KEY)), Some(LeBondAdded::Added));
    host.le_connect_with_keys(ADDR, WAIT).unwrap();

    let own = bt_store::le_bond_file::adapter_files(&shared).pop().unwrap();
    // Value handle and configuration of both
    let is_saved = || std::fs::read(&own).unwrap().ends_with(&[16, 0, 1, 0, 19, 0, 1, 0]);
    let busy = BusyDisk::new(&folder);
    // The client configurations of the player's name and of Track Changed,
    // then the name
    for (request, answer) in
        [(&[0x12, 17, 0, 1, 0][..], &[0x13][..]), (&[0x12, 20, 0, 1, 0], &[0x13]), (&[0x0A, 17, 0], &[0x0B, 1, 0])]
    {
        fake.world().earbud.answers.clear();
        fake.world().earbud_asks(request);
        until("the answer", || fake.world().earbud.answers == [answer]);
    }
    assert!(!is_saved());
    drop(busy);
    // All of it is saved when the stack has stopped
    drop(host);
    assert!(is_saved());
}

/// The services of a device are kept on the LE Audio thread as it connects,
/// while others may play
#[test]
fn keeping_services_does_not_wait_for_the_disk() {
    use_plain_files();
    let folder = Folder::new("services-busy-disk");
    let fake = Fake::new(Behaviour { le: true, ..paired() });
    let audio = Some(LeAudio { bond_dir: Some(folder.0.clone()), ..LeAudio::default() });
    let le = Some(LeSetup { files: BondFiles::default(), audio, asha: false, cross_keys: false });
    let host = try_start(&fake, HostConfig { le, ..config() }).unwrap();
    assert_eq!(host.add_le_bond(HEADPHONES, bond(EARBUD_KEY)), Some(LeBondAdded::Added));
    let file = folder.0.join(bt_store::le_gatt_cache::FILE_NAME);
    let kept = || bt_store::le_gatt_cache::service_uuids(&file, &bt_api::addr_str(&EARBUD));
    let busy = BusyDisk::new(&folder);
    host.le_connect_with_keys(ADDR, WAIT).unwrap();
    assert!(kept().is_some_and(|k| !k.is_empty()) && !file.exists());
    drop(busy);
    drop(host);
    assert!(file.exists() && kept().is_some());
}

/// Without LE Audio
#[test]
fn a_hearing_aid_is_connected_once_and_told_why_not() {
    let fake = Fake::new(Behaviour { le: true, ..paired() });
    let le = Some(LeSetup { files: BondFiles::default(), audio: None, asha: true, cross_keys: false });
    let host = try_start(&fake, HostConfig { le, ..config() }).unwrap();
    assert!(host.asha_ready() && !host.le_ready());
    assert_eq!(host.add_le_bond(HEADPHONES, bond(EARBUD_KEY)), Some(LeBondAdded::Added));
    let link = LeLinkParams { interval: 16, latency: 10, supervision_timeout: 100 };
    fake.world().earbud.fails = 1;
    let (why, status) = host.le_connect_hearing_aid(ADDR, "", WAIT, WAIT, link).unwrap_err();
    assert!(why.contains("(0x3e)") && status == 0x3E, "{why}");
    assert_eq!(fake.world().earbud.fails, 0);
    // Gone from the address it was seen at
    fake.world().earbud.away = true;
    let gone = host.le_connect_hearing_aid(ADDR, "", Duration::from_millis(300), WAIT, link);
    assert_eq!(gone, Err((LE_NO_LINK.to_string(), 0)));
    fake.world().earbud.away = false;
    let id = host.le_connect_hearing_aid(ADDR, "", WAIT, WAIT, link).unwrap();
    // After the handle: interval (min, max), latency, timeout, event length (min, max)
    let asked = |latency, ce| vec![16, 0, 16, 0, latency, 0, 100, 0, ce, 0, ce, 0];
    let prepared = |what: &str, wanted: Vec<u8>| {
        assert!(host.asha_prepare_link(id) && host.asha_link_interval(id).is_some());
        until(what, || fake.world().earbud.updates.last().is_some_and(|u| u[2..] == wanted));
    };
    prepared("the default link", asked(10, 12));
    bt_api::tuning::set_asha_ce(Some(24));
    bt_api::tuning::set_asha_latency(Some(0));
    prepared("the link set in Developer > Debug", asked(0, 24));
    bt_api::tuning::set_asha_ce(None);
    bt_api::tuning::set_asha_latency(None);
    prepared("the default link again", asked(10, 12));

    assert!(!host.le_request_volume(3) && host.le_remote_volume().is_none());
    host.asha_volume_targets(vec![(id, VALUE)], 0);
    assert_eq!(host.le_remote_volume(), Some(127));
    host.asha_mute(true);
    until("the mute", || fake.world().earbud.written == [0x80]);
    host.asha_mute(false);
    until("the volume", || fake.world().earbud.written == [0x80, 0]);
    host.asha_volume_targets(Vec::new(), 0);
    assert_eq!(host.le_remote_volume(), None);

    fake.world().earbud_goes(0x13);
    until("its end", || !host.le_connected(id));
    assert!(!host.asha_prepare_link(id));
    assert_eq!(host.asha_open(id, 0x80, WAIT).err().as_deref(), Some("not connected"));
}

#[test]
fn a_link_that_fails_to_be_established_is_made_again() {
    let (fake, host) = start_bonded();
    fake.world().earbud.fails = 2;
    assert!(host.le_connect_with_keys(ADDR, WAIT).is_ok());
    host.le_disconnect_all();
    fake.world().earbud.fails = 3;
    assert!(host.le_connect_with_keys(ADDR, WAIT).unwrap_err().contains("(0x3e)"));
    assert_eq!(fake.world().earbud.fails, 0);
}

#[test]
fn a_key_the_device_lost_is_dropped_only_for_a_new_pairing() {
    let (fake, host) = start_bonded();
    fake.world().earbud.forgot_key = true;
    let has_key = || host.le_keys(HEADPHONES).unwrap().is_ok();
    let e = host.le_connect_with_keys(ADDR, WAIT).unwrap_err();
    assert!(e.starts_with(LE_PAIRING_NOT_ASKED) && has_key(), "{e}");
    assert_eq!(fake.world().earbud.pairings, 0);
    let e = host.le_connect(ADDR, "", WAIT).unwrap_err();
    assert!(e.starts_with(LE_PAIRING_REFUSED) && !has_key(), "{e}");
    assert_eq!(fake.world().earbud.pairings, 1);
    assert_eq!(host.le_connect_with_keys(ADDR, WAIT).unwrap_err(), LE_PAIRING_NOT_ASKED);
    // Without security its services are read all the same
    let id = host.le_connect_unsecured(ADDR, "", WAIT).unwrap();
    assert_eq!(host.le_services(id).len(), 1);
}

#[test]
fn a_connect_ends_in_time_and_when_cancelled() {
    let (fake, host) = start_bonded();
    fake.world().earbud.away = true;
    let short = Duration::from_millis(300);
    assert_eq!(host.le_connect_within(ADDR, "", short, WAIT).unwrap_err(), LE_NO_LINK);
    assert_eq!(host.le_connect(ADDR, "", short).unwrap_err(), LE_CONNECT_TIMED_OUT);
    // The link is up, and the device says no more
    (fake.world().earbud.away, fake.world().earbud.stalls) = (false, true);
    assert_eq!(host.le_connect(ADDR, "", short).unwrap_err(), LE_CONNECT_TIMED_OUT);
    assert!(!host.le_connected(LeDeviceId(0)));
    let canceller = bt_api::Adapter::canceller(&host);
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(short);
            canceller.cancel();
        });
        assert_eq!(host.le_connect(ADDR, "", WAIT).unwrap_err(), "cancelled");
    });
    assert!(host.le_cancelled());
}

#[test]
fn keys_alone_need_no_devices() {
    let (_fake, host) = start_le(false);
    assert!(!host.le_ready() && !host.gatt_ready());
    assert_eq!(host.le_iso_buffers(), (0, 0));
    assert!(host.le_find(EARBUD, WAIT).is_none() && host.le_connect(ADDR, "", WAIT).is_err());
    assert_eq!(host.le_keys(HEADPHONES), Some(Err(CtkdOutcome::NotAsked)));
    host.add_le_bond(HEADPHONES, bond(EARBUD_KEY));
    let backup = host.take_pairing(EARBUD, true, true).unwrap();
    assert_eq!((backup.le_bonds.len(), host.restore_pairing(&backup)), (1, Some(1)));
    // Without LE devices, the LE keys go with the link key they came from
    assert!(host.forget_link_key(EARBUD) && host.le_keys(EARBUD).unwrap().is_err());
}

/// Windows' scans hear only what this host's scan does: it always runs
#[test]
fn a_shared_radio_scans_from_the_start() {
    const SCAN_ENABLE: u16 = 0x200C;
    let fake = Fake::new(Behaviour { le: true, shared: true, ..paired() });
    // As the core starts it: the LE keys of classic devices only
    let le = Some(LeSetup { files: BondFiles::default(), audio: None, asha: false, cross_keys: false });
    let host = try_start(&fake, HostConfig { le, ..config() }).unwrap();
    let scans = || fake.world().commands.iter().filter(|&&c| c == SCAN_ENABLE).count();
    until("the scan is on", || scans() == 1);
    // A search for peripherals listens to it, and leaves it on
    assert!(bt_api::Discovery::le_survey(&host, 2).is_some());
    assert!(bt_api::Adapter::controller_responds(&host, WAIT));
    assert_eq!(scans(), 1);
}

/// The phone's request, the PC's answer and what it is told beside it
fn asks(fake: &Fake, request: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>) {
    fake.world().earbud.answers.clear();
    fake.world().earbud_asks(request);
    let is_answer = |a: &Vec<u8>| a[0] != 0x1B;
    until("the answer", || fake.world().earbud.answers.iter().any(is_answer));
    // What is told follows the answer to another request at the latest
    if request[0] == 0x12 {
        let count = || fake.world().earbud.answers.iter().filter(|a| is_answer(a)).count();
        fake.world().earbud_asks(&[0x0A, 3, 0]);
        until("the next answer", || count() == 2);
    }
    let (mut answers, told): (Vec<_>, Vec<_>) = fake.world().earbud.answers.drain(..).partition(|a| is_answer(a));
    (answers.remove(0), told)
}

/// The value handles of all characteristics with this UUID
fn values_of(fake: &Fake, uuid: u16) -> Vec<u16> {
    let (mut from, mut found) = (1u16, Vec::new());
    loop {
        let [a, b] = from.to_le_bytes();
        let (answer, _) = asks(fake, &[0x08, a, b, 0xFF, 0xFF, 0x03, 0x28]);
        if answer[0] != 0x09 {
            return found;
        }
        for c in answer[2..].chunks(answer[1].into()) {
            from = u16::from_le_bytes([c[0], c[1]]) + 1;
            if c[5..] == uuid.to_le_bytes() {
                found.push(u16::from_le_bytes([c[3], c[4]]));
            }
        }
    }
}

#[test]
fn a_phone_plays_to_the_pc() {
    use ::le_audio::pacs_ascs as ascs;
    let fake = Fake::new(Behaviour { le: true, phone: true, ..paired() });
    let le = LeSetup { files: BondFiles::default(), audio: Some(LeAudio::default()), asha: false, cross_keys: true };
    let host = try_start(&fake, HostConfig { le: Some(le), ..config() }).unwrap();
    host.add_le_bond(HEADPHONES, bond(EARBUD_KEY));
    let (media, heard) = std::sync::mpsc::sync_channel(8);
    let count = |opcode: u16| fake.world().earbud.commands.iter().filter(|c| c.0 == opcode).count();

    let shared = host.le_sink_enable(LeSinkSetup { media }).unwrap();
    until("the advertising", || count(0x2039) == 1);
    let advertised = ::le_audio::sink_server::sink_address(ADAPTER);
    let set_address = fake.world().earbud.commands.iter().find(|c| c.0 == 0x2035).unwrap().1.clone();
    assert!(set_address[1..].iter().eq(advertised.iter().rev()));
    // The classic path is closed
    assert_eq!(fake.world().scans.last(), Some(&0));
    assert!(shared.state().on && shared.state().visible);

    fake.world().phone_connects();
    until("the phone", || shared.state().connected);
    assert_eq!(shared.state().remote, Some(EARBUD));
    let ases = values_of(&fake, 0x2BC4);
    let [cp] = values_of(&fake, 0x2BC6)[..] else { panic!("no control point") };
    let request = |code: u8, handle: u16, value: &[u8]| [&[code][..], &handle.to_le_bytes(), value].concat();
    // Nothing without encryption
    assert_eq!(asks(&fake, &request(0x0A, ases[0], &[])).0[4], 5);
    fake.world().phone_encrypts();
    until("the encryption", || asks(&fake, &request(0x0A, ases[0], &[])).0[0] == 0x0B);
    assert_eq!(asks(&fake, &request(0x0A, ases[0], &[])).0, [0x0B, 1, 0]);
    for value in [cp, ases[0]] {
        assert_eq!(asks(&fake, &request(0x12, value + 1, &[1, 0])).0, [0x13]);
    }

    // 16 kHz, 10 ms, 40 octets. Within the smallest MTU.
    let codec = ascs::ConfigCodec {
        ase_id: 1,
        target_latency: 2,
        target_phy: 2,
        codec_id: [6, 0, 0, 0, 0],
        config: vec![2, 1, 3, 2, 2, 1, 3, 4, 40, 0],
    };
    let mut configured = vec![0x16, 0, 0, 0, 0];
    configured[1..3].copy_from_slice(&cp.to_le_bytes());
    let long = ascs::cp_config_codec(&[codec]);
    for (i, part) in long.chunks(18).enumerate() {
        configured.truncate(3);
        configured.extend([i as u8 * 18, 0]);
        configured.extend(part);
        assert_eq!(asks(&fake, &configured).0[0], 0x17);
    }
    assert_eq!(asks(&fake, &[0x18, 1]).0, [0x19]);
    let qos = ascs::ConfigQos {
        ase_id: 1,
        cig_id: 3,
        cis_id: 4,
        sdu_interval_us: 10_000,
        framing: 0,
        phy: 2,
        max_sdu: 40,
        rtn: 2,
        max_transport_latency_ms: 10,
        presentation_delay_us: 40_000,
    };
    let told = |value: u16, v: &[u8]| request(0x1B, value, v);
    let (_, news) = asks(&fake, &request(0x12, cp, &ascs::cp_config_qos(&[qos])));
    assert_eq!(news[0], told(cp, &[2, 1, 1, 0, 0]));
    assert_eq!(news[1][..5], told(ases[0], &[1, 2]));
    // A stream before its time is refused
    fake.world().phone_streams(0x60, 3, 4);
    until("the refusal", || count(0x2067) == 1);
    let enable = ascs::cp_with_metadata(3, &[(1, ascs::enable_metadata(4, &[]))]);
    assert_eq!(asks(&fake, &request(0x12, cp, &enable)).1[1][..5], told(ases[0], &[1, 3]));
    let Ok(LeSinkEvent::Config { generation: 1, config }) = heard.recv_timeout(WAIT) else { panic!() };
    assert_eq!((config.sample_rate, config.frame_us, config.streams[0].octets), (16_000, 10_000, 40));

    fake.world().phone_streams(0x60, 3, 4);
    until("the stream", || shared.state().streaming);
    assert_eq!((count(0x2066), count(0x206E)), (1, 1));
    fake.world().phone_sends(0x60, 9, &[7; 40]);
    let sdu = LeSinkEvent::Sdu { stream: 0, sequence: 9, status: 0, data: vec![7; 40] };
    assert_eq!(heard.recv_timeout(WAIT), Ok(sdu));

    // The phone goes; another one may come
    fake.world().earbud_goes(0x13);
    assert_eq!(heard.recv_timeout(WAIT), Ok(LeSinkEvent::Stopped));
    until("the advertising again", || count(0x2039) == 2);
    assert!(!shared.state().connected && shared.state().config.is_none());
    fake.world().phone_connects();
    until("the phone again", || shared.state().connected);
    host.le_sink_disable();
    assert_eq!((shared.state().on, heard.recv_timeout(WAIT)), (false, Ok(LeSinkEvent::Stopped)));
    until("the scan again", || fake.world().scans.last() == Some(&2));
    assert!(bt_api::Adapter::controller_responds(&host, WAIT));
    // The set is gone, and the link: nobody connects any more
    assert_eq!(count(0x203C), 1);
    let links = fake.world().commands.iter().filter(|&&c| c == 0x0406).count();
    assert_eq!(links, 1);
}

/// Without extended advertising, or beside Windows
#[test]
fn the_pc_is_no_speaker_where_it_cannot_be_one() {
    for how in [
        Behaviour { le: true, ..paired() },
        Behaviour { le: true, phone: true, shared: true, ..paired() },
        Behaviour { phone: true, ..paired() },
    ] {
        let fake = Fake::new(how);
        let files = BondFiles::default();
        let le = LeSetup { files, audio: Some(LeAudio::default()), asha: false, cross_keys: false };
        let host = try_start(&fake, HostConfig { le: Some(le), ..config() }).unwrap();
        let (media, _heard) = std::sync::mpsc::sync_channel(8);
        assert!(host.le_sink_enable(LeSinkSetup { media }).is_none());
        host.le_sink_disable();
    }
}
