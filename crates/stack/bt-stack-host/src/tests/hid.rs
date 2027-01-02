//! Keyboards as the core asks for them

use std::sync::Mutex;
use std::sync::mpsc::Receiver;

use bt_api::{Hid, HidEvent, ImportedLeBond, LeAddr, LeBondAdded, Pairing};
use bt_config::HidConfig;
use hid_types::{Delivery, HidCounters, Inject, InputKind, InputSink, SelfTest};

use super::earbud::{EARBUD, EARBUD_KEY, Earbud};
use super::keyboard::{A_DOWN, ALL_UP, CONTROL, INTERRUPT, LIGHTS};
use super::*;

const LE_KEYBOARD: LeAddr = LeAddr { addr: EARBUD, addr_type: 1 };
const WAIT: Duration = Duration::from_secs(10);
/// Long enough for anything that must not happen
const A_WHILE: Duration = Duration::from_millis(300);
const KEYS: InputKind = InputKind { keyboard: true, pointer: false, game_controller: false, touch: false };

/// Whose input came, and whether each key went up; no key goes anywhere
#[derive(Debug, Default)]
struct Keys(Mutex<Vec<(Option<[u8; 6]>, bool)>>);

impl InputSink for Keys {
    fn pass(&self, from: Option<[u8; 6]>, injects: &[Inject], _: &Arc<HidCounters>) {
        let ups = injects.iter().map(|i| if let Inject::Key { up, .. } = i { (from, *up) } else { panic!("{i:?}") });
        self.0.lock().unwrap().extend(ups);
    }

    fn lock_keys(&self) -> Option<u8> {
        None
    }

    fn delivered(&self, _: &[u8; 6]) -> Option<Delivery> {
        None
    }

    fn self_test(&self, _: Duration) -> SelfTest {
        SelfTest::NotTested
    }
}

impl Keys {
    fn take(&self) -> Vec<(Option<[u8; 6]>, bool)> {
        std::mem::take(&mut self.0.lock().unwrap())
    }

    fn is_empty(&self) -> bool {
        self.0.lock().unwrap().is_empty()
    }
}

struct Desk {
    fake: Fake,
    host: StackHost,
    events: Receiver<HostEvent>,
    keys: Arc<Keys>,
}

impl Desk {
    fn new(how: Behaviour, list: HidConfig) -> Desk {
        let fake = Fake::new(Behaviour { keyboard: true, ..how });
        Desk::again(fake, list)
    }

    fn again(fake: Fake, list: HidConfig) -> Desk {
        let keys = Arc::<Keys>::default();
        let hid = HidConfig { dry_run: true, leds: Some(1), sink: Some(keys.clone()), ..list };
        let le = LeSetup { files: BondFiles::default(), audio: None, asha: false, cross_keys: false };
        let host = try_start(&fake, HostConfig { hid: Some(hid), le: Some(le), ..config() }).unwrap();
        let events = bt_api::Adapter::take_events(&host).unwrap();
        Desk { fake, host, events, keys }
    }

    /// What is told of keyboards next
    fn next(&self) -> HidEvent {
        loop {
            if let HostEvent::Hid(e) = self.events.recv_timeout(WAIT).expect("nothing is told") {
                return e;
            }
        }
    }

    fn count(&self, of: impl Fn(&HidCounters) -> &std::sync::atomic::AtomicU64) -> u64 {
        of(self.host.hid_counters()).load(Ordering::Relaxed)
    }

    /// The keyboard woke up: it opens the first of its channels
    fn wakes_up(&self) {
        self.fake.world().connects();
        until("its link", || self.fake.world().has_link());
        self.fake.world().opens(CONTROL);
    }

    fn stays_quiet(&self) {
        std::thread::sleep(A_WHILE);
        let told = self.events.try_iter().find(|e| matches!(e, HostEvent::Hid(_)));
        assert_eq!(told, None);
    }
}

fn classic() -> HidConfig {
    HidConfig { devices: vec![HEADPHONES], ..HidConfig::default() }
}

fn over_le() -> HidConfig {
    HidConfig { le_devices: vec![LE_KEYBOARD], ..HidConfig::default() }
}

#[test]
fn a_keyboard_is_connected_types_and_is_taken_off_the_list() {
    let d = Desk::new(paired(), classic());
    let host = &d.host;
    assert!(host.hid_enabled() && host.hid_sink().is_some() && host.hid_counters().active.load(Ordering::Relaxed));
    assert_eq!(host.hid_connect([9; 6]), Err(status::COMMAND_DISALLOWED));
    assert_eq!(host.hid_connect(HEADPHONES), Ok(()));
    assert_eq!((d.next(), d.next()), (HidEvent::Connected(HEADPHONES), HidEvent::Ready(HEADPHONES, KEYS)));
    // There already
    assert_eq!((host.hid_connect(HEADPHONES), host.hid_connected()), (Ok(()), vec![HEADPHONES]));
    until("the lights", || d.fake.world().to_keyboard == [[0xA2, 1]]);
    assert_eq!(d.count(|c| &c.leds), 1);
    d.fake.world().types(A_DOWN);
    until("the key", || !d.keys.is_empty());
    assert_eq!(d.keys.take(), [(Some(HEADPHONES), false)]);

    // Still held: let go before the call returns
    host.hid_set_devices(vec![], vec![]);
    assert_eq!(d.keys.take(), [(None, true)]);
    assert_eq!(d.next(), HidEvent::Disconnected(HEADPHONES));
    assert!(host.hid_connected().is_empty());
    assert_eq!((d.count(|c| &c.reports), d.count(|c| &c.events), d.count(|c| &c.undecoded)), (1, 2, 0));
    assert_eq!(host.hid_connect(HEADPHONES), Err(status::COMMAND_DISALLOWED));
}

#[test]
fn a_keyboard_that_wakes_up_connects_itself_and_lets_go_when_it_leaves() {
    let d = Desk::new(paired(), classic());
    d.wakes_up();
    until("the control channel", || d.fake.world().has_channel(CONTROL));
    d.fake.world().opens(INTERRUPT);
    assert_eq!((d.next(), d.next()), (HidEvent::Connected(HEADPHONES), HidEvent::Ready(HEADPHONES, KEYS)));
    d.fake.world().types(A_DOWN);
    d.fake.world().types(ALL_UP);
    d.fake.world().types(A_DOWN);
    until("the keys", || d.keys.0.lock().unwrap().len() == 3);
    d.keys.take();
    d.fake.world().link_down(status::CONNECTION_TIMEOUT);
    assert_eq!(d.next(), HidEvent::Disconnected(HEADPHONES));
    assert_eq!(d.keys.take(), [(None, true)]);
    // It is none of the headphones
    assert!(!bt_api::A2dpSource::is_connected(&d.host));
}

#[test]
fn a_device_that_is_not_on_the_list_gets_no_channel() {
    let d = Desk::new(paired(), HidConfig { devices: vec![[9; 6]], ..HidConfig::default() });
    d.wakes_up();
    until("the refusal", || d.count(|c| &c.refused) == 1);
    d.stays_quiet();
    let world = d.fake.world();
    assert!(!world.has_channel(CONTROL) && world.authentications == 0);
}

#[test]
fn what_is_held_is_let_go_when_the_stack_ends() {
    for stalls in [false, true] {
        let d = Desk::new(paired(), classic());
        assert_eq!(d.host.hid_connect(HEADPHONES), Ok(()));
        d.next();
        d.next();
        d.fake.world().types(A_DOWN);
        until("the key", || !d.keys.is_empty());
        d.keys.take();
        if stalls {
            d.fake.world().unplug();
            until("the release", || !d.keys.is_empty());
        } else {
            bt_api::Adapter::shutdown(&d.host);
        }
        assert_eq!(d.keys.take(), [(None, true)]);
        assert!(!d.host.hid_counters().active.load(Ordering::Relaxed) && d.host.hid_connected().is_empty());
        assert_eq!(d.host.hid_connect(HEADPHONES), Err(status::COMMAND_DISALLOWED));
    }
}

#[test]
fn only_the_keyboard_being_added_gets_a_number() {
    let number = || Behaviour { types_number: Some(42), ..paired() };
    let d = Desk::new(number(), classic());
    let first = d.host.hid_pairing_begin(HEADPHONES, false);
    let window = d.host.hid_pairing_begin(HEADPHONES, false);
    // That one is over
    d.host.hid_pairing_end(HEADPHONES, Some(first));
    assert!(window != first && d.host.hid_connect(HEADPHONES).is_ok());
    let HidEvent::Passkey(HEADPHONES, shown) = d.next() else { panic!("no number") };
    assert_eq!((shown.digits().as_str(), d.next()), ("000042", HidEvent::PasskeyDone(HEADPHONES)));
    assert_eq!((d.next(), d.next()), (HidEvent::Connected(HEADPHONES), HidEvent::Ready(HEADPHONES, KEYS)));

    // Without the window, and with one for another device
    let d = Desk::new(number(), classic());
    d.host.hid_pairing_begin([9; 6], false);
    assert_eq!(d.host.hid_connect(HEADPHONES), Ok(()));
    assert_eq!(d.next(), HidEvent::Connected(HEADPHONES));
}

fn bond(key: [u8; 16]) -> ImportedLeBond {
    ImportedLeBond {
        identity_addr_type: 1,
        identity_addr: EARBUD,
        irk: [0; 16],
        ltk: key,
        key_size: 16,
        ediv: 0,
        rand: [0; 8],
        authenticated: false,
        secure_connection: true,
    }
}

/// An LE keyboard on the list, with its key, which turns up now
fn le_desk(dir: Option<PathBuf>) -> Desk {
    let d = Desk::new(Behaviour { le: true, ..paired() }, HidConfig { descriptor_dir: dir, ..HidConfig::default() });
    assert_eq!(d.host.add_le_bond(HEADPHONES, bond(EARBUD_KEY)), Some(LeBondAdded::Added));
    assert!(d.host.hid_le_ready() && !d.host.hid_le_unavailable());
    d.host.hid_set_devices(vec![], vec![LE_KEYBOARD]);
    d
}

#[test]
fn an_le_keyboard_is_connected_when_it_advertises() {
    let dir = std::env::temp_dir().join(format!("bc-hid-le-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let d = le_desk(Some(dir.clone()));
    let connected = || (HidEvent::Connected(EARBUD), HidEvent::Ready(EARBUD, KEYS));
    assert_eq!((d.next(), d.next()), connected());
    // Its keys are asked for, then its lights go out
    let lights = [LIGHTS as u8, 0, 1];
    until("the lights", || d.fake.world().earbud.written == [&[6, 0, 1, 0][..], &lights].concat());
    d.fake.world().types_over_le(A_DOWN);
    until("the key", || !d.keys.is_empty());
    assert_eq!(d.keys.take(), [(Some(EARBUD), false)]);
    // It is a keyboard, no LE Audio device
    assert!(bt_api::GattClient::le_devices(&d.host).is_empty());

    d.fake.world().earbud.silent = true;
    d.fake.world().earbud_goes(status::REMOTE_USER_TERMINATED);
    assert_eq!(d.next(), HidEvent::Disconnected(EARBUD));
    assert_eq!(d.keys.take(), [(None, true)]);

    // It comes back. What was kept of it is good from the encryption on.
    d.fake.world().earbud.silent = false;
    let undecoded = || d.count(|c| &c.undecoded);
    assert_eq!(bt_api::GattClient::le_scan(&d.host, A_WHILE).len(), 1);
    assert_eq!((d.next(), d.next()), connected());
    d.fake.world().types_over_le(A_DOWN);
    until("the key", || !d.keys.is_empty());
    assert_eq!((undecoded(), d.fake.world().earbud.links), (0, 2));
    d.host.hid_set_devices(vec![], vec![]);
    assert_eq!(d.keys.take().last(), Some(&(None, true)));
    assert_eq!(d.next(), HidEvent::Disconnected(EARBUD));
    d.stays_quiet();
    let earbud = |of: fn(&Earbud) -> u32| of(&d.fake.world().earbud);
    assert_eq!((earbud(|e| e.links), earbud(|e| e.pairings)), (2, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The stack's thread learns a keyboard's descriptor, and waits for the lock
/// while the other threads do
#[test]
fn keeping_a_keyboard_does_not_wait_for_the_disk() {
    use_plain_files();
    let folder = Folder::new("keyboard-busy-disk");
    let files = || std::fs::read_dir(&folder.0).unwrap().count();
    let d = Desk::new(paired(), HidConfig { descriptor_dir: Some(folder.0.clone()), ..classic() });
    let busy = BusyDisk::new(&folder);
    assert_eq!(d.host.hid_connect(HEADPHONES), Ok(()));
    assert_eq!((d.next(), d.next()), (HidEvent::Connected(HEADPHONES), HidEvent::Ready(HEADPHONES, KEYS)));
    let file = bt_store::hid_files::descriptor_file(&folder.0, &HEADPHONES, 0);
    assert!(bt_store::hid_files::read_descriptor(&file).is_some());
    assert_eq!(files(), 0);
    drop(busy);
    drop(d);
    assert!(file.exists());
}

#[test]
fn an_le_keyboard_that_refuses_to_pair_is_left_alone_until_it_is_asked_for() {
    let d = Desk::new(Behaviour { le: true, ..paired() }, over_le());
    until("the refusal", || d.fake.world().earbud.pairings == 1);
    d.stays_quiet();
    // Nor is it paired behind the user's back by a scan that hears it
    bt_api::GattClient::le_scan(&d.host, A_WHILE);
    assert_eq!(d.fake.world().earbud.links, 1);
    assert_eq!(d.host.hid_le_connect(LeAddr { addr: [9; 6], addr_type: 1 }), Err(status::COMMAND_DISALLOWED));
    assert_eq!(d.host.hid_le_connect(LE_KEYBOARD), Ok(()));
    until("another try", || d.fake.world().earbud.pairings == 2);
}

/// Whoever has its address and not its key types nothing
#[test]
fn an_le_device_without_the_key_types_nothing() {
    let d = Desk::new(Behaviour { le: true, ..paired() }, HidConfig::default());
    d.fake.world().earbud.stalls = true;
    assert_eq!(d.host.add_le_bond(HEADPHONES, bond(EARBUD_KEY)), Some(LeBondAdded::Added));
    d.host.hid_set_devices(vec![], vec![LE_KEYBOARD]);
    until("the link", || d.fake.world().earbud.links == 1);
    d.fake.world().types_over_le(A_DOWN);
    d.stays_quiet();
    assert_eq!((d.count(|c| &c.reports), d.keys.is_empty()), (0, true));
}

#[test]
fn without_le_only_classic_keyboards_connect() {
    let d = Desk::new(paired(), over_le());
    assert!(!d.host.hid_le_ready() && d.host.hid_le_unavailable());
    assert_eq!(d.host.hid_le_connect(LE_KEYBOARD), Err(0x11));
}
