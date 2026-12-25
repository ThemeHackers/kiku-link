//! LE devices as the core asks for them

use bt_api::{
    Asha, CtkdOutcome, GattClient, ImportedLeBond, LE_CONNECT_TIMED_OUT, LE_NO_ANSWER, LE_NO_LINK,
    LE_PAIRING_NOT_ASKED, LE_PAIRING_REFUSED, LeAddr, LeBondAdded, LeCentral, LeDeviceId, LeLinkParams, LeUnicast,
    Pairing,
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

fn bond(ltk: [u8; 16]) -> ImportedLeBond {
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
    let (why, status) = host.le_connect_hearing_aid(ADDR, "", WAIT, link).unwrap_err();
    assert!(why.contains("(0x3e)") && status == 0x3E, "{why}");
    assert_eq!(fake.world().earbud.fails, 0);
    let id = host.le_connect_hearing_aid(ADDR, "", WAIT, link).unwrap();
    assert!(host.asha_prepare_link(id) && host.asha_link_interval(id).is_some());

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
