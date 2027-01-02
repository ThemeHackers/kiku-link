//! Voice links of both hosts, through a broker with a fake adapter.

use super::super::tests::{Rig, Sinks};
use super::super::{ACL, OP_CREATE_CONNECTION, OP_READ_BUFFER_SIZE, OP_RESET, SCO, completed};
use super::*;

const PHONE: Address = [0x20, 0, 0, 0xD0, 0xA2, 0];
const HEADSET: Address = [0x02, 0, 0, 0xD0, 0xA2, 0];
/// Data links, and their voice links
const PHONE_LINK: u8 = 7;
const HEADSET_LINK: u8 = 8;
const PHONE_VOICE: u8 = 0x43;
const HEADSET_VOICE: u8 = 0x44;
/// The adapter's voice buffers
const LENGTH: u8 = 60;
const COUNT: u8 = 3;

/// The adapter carries voice and is set up; Windows is there
fn without_links() -> Rig {
    let mut r = Rig::new(&[]);
    r.b.carry_voice(Way::Packets);
    set_up(&mut r);
    assert!(r.b.offer_voice(true));
    r
}

fn set_up(r: &mut Rig) {
    r.primary(&cmd(OP_READ_BUFFER_SIZE, &[]));
    r.controller(&complete_with(OP_READ_BUFFER_SIZE, &[0, 0xFD, 3, LENGTH, 8, 0, COUNT, 0]));
    assert_eq!(r.io.phy.last(), Some(&cmd(OP_WRITE_FLOW_CONTROL, &[1])));
    r.controller(&complete(OP_WRITE_FLOW_CONTROL, 0));
    // It read the address too
    r.b.audio_ready = true;
    r.io = Sinks::default();
}

/// ...with a phone connected to Windows, and headphones to this host
fn rig() -> Rig {
    let mut r = without_links();
    connect(&mut r, true, PHONE_LINK, PHONE);
    connect(&mut r, false, HEADSET_LINK, HEADSET);
    r
}

fn connect(r: &mut Rig, windows: bool, handle: u8, addr: Address) {
    let page = cmd(OP_CREATE_CONNECTION, &[&addr[..], &[0x18, 0xCC, 2, 0, 0, 0, 0]].concat());
    if windows {
        r.guest(&page)
    } else {
        r.primary(&page)
    };
    r.controller(&status_event(OP_CREATE_CONNECTION, 0));
    r.controller(&[&[EVENT, 3, 11, 0, handle, 0], &addr[..], &[1, 0]].concat());
    // Past the time this host's stream may take to start
    r.advance(10_000);
    r.io = Sinks::default();
}

const PARAMETERS: [u8; 15] = [0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 12, 0, 0x60, 0, 2, 0x88, 3];

fn setup(handle: u8) -> Vec<u8> {
    cmd(OP_SETUP, &[&[handle, 0], &PARAMETERS[..]].concat())
}

fn accept(addr: Address) -> Vec<u8> {
    cmd(OP_ACCEPT, &[&addr[..], &PARAMETERS[..]].concat())
}

fn reject(addr: Address, reason: u8) -> Vec<u8> {
    cmd(OP_REJECT, &[&addr[..], &[reason]].concat())
}

fn request(addr: Address) -> Vec<u8> {
    [&[EVENT, 4, 10], &addr[..], &[0, 0, 0, 2]].concat()
}

fn up(status: u8, handle: u8, addr: Address) -> Vec<u8> {
    [&[EVENT, 0x2C, 17, status, handle, 0], &addr[..], &[2, 12, 2, 60, 0, 60, 0, 2]].concat()
}

fn down(handle: u8) -> Vec<u8> {
    vec![EVENT, 5, 4, 0, handle, 0, 0x13]
}

fn data(handle: u8) -> Vec<u8> {
    let mut p = vec![SCO, handle, 0, LENGTH];
    p.resize(4 + usize::from(LENGTH), 0x55);
    p
}

impl Rig {
    fn sent(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.io.phy)
    }

    fn heard(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.io.primary)
    }

    fn windows_voice(&mut self) {
        self.guest(&setup(PHONE_LINK));
        self.controller(&status_event(OP_SETUP, 0));
        self.controller(&up(0, PHONE_VOICE, PHONE));
        self.io = Sinks::default();
    }

    fn host_voice(&mut self) {
        self.primary(&setup(HEADSET_LINK));
        self.controller(&status_event(OP_SETUP, 0));
        self.controller(&up(0, HEADSET_VOICE, HEADSET));
        self.io = Sinks::default();
    }
}

#[test]
fn windows_opens_a_voice_link_and_ends_it() {
    let mut r = rig();
    assert!(r.guest(&setup(PHONE_LINK)));
    assert_eq!(r.sent(), [setup(PHONE_LINK)]);
    r.controller(&status_event(OP_SETUP, 0));
    r.controller(&up(0, PHONE_VOICE, PHONE));
    assert_eq!(r.told(), [status_event(OP_SETUP, 0), up(0, PHONE_VOICE, PHONE)]);
    // Its data, both ways, and a change of the link
    assert!(r.guest(&data(PHONE_VOICE)));
    assert_eq!(r.sent(), [data(PHONE_VOICE)]);
    r.controller(&data(PHONE_VOICE));
    let changed = vec![EVENT, 0x2D, 9, 0, PHONE_VOICE, 0, 12, 2, 60, 0, 60, 0];
    r.controller(&changed);
    assert_eq!(r.told(), [data(PHONE_VOICE), changed]);
    r.guest(&setup(PHONE_VOICE));
    assert_eq!(r.sent(), [setup(PHONE_VOICE)]);
    r.controller(&status_event(OP_SETUP, 0));
    r.told();
    let end = cmd(OP_DISCONNECT, &[PHONE_VOICE, 0, 0x13]);
    r.guest(&end);
    assert_eq!(r.sent(), [end]);
    r.controller(&status_event(OP_DISCONNECT, 0));
    r.controller(&down(PHONE_VOICE));
    assert_eq!(r.told(), [status_event(OP_DISCONNECT, 0), down(PHONE_VOICE)]);
    // The data link is as it was
    assert!(r.b.of_windows(PHONE_LINK.into()));
    assert!(r.io.changes.is_empty() && r.heard().is_empty());
    // After its end nothing goes out on the handle
    r.guest(&data(PHONE_VOICE));
    assert!(r.sent().is_empty());
}

#[test]
fn a_device_opens_a_voice_link_to_windows() {
    let mut r = rig();
    r.controller(&request(PHONE));
    assert_eq!(r.told(), [request(PHONE)]);
    assert!(r.guest(&accept(PHONE)));
    assert_eq!(r.sent(), [accept(PHONE)]);
    r.controller(&status_event(OP_ACCEPT, 0));
    r.controller(&up(0, PHONE_VOICE, PHONE));
    assert_eq!(r.told(), [status_event(OP_ACCEPT, 0), up(0, PHONE_VOICE, PHONE)]);
    r.controller(&down(PHONE_VOICE));
    r.told();
    // Another time Windows does not want it
    r.controller(&request(PHONE));
    r.guest(&reject(PHONE, 0x0F));
    assert_eq!(r.sent(), [reject(PHONE, 0x0F)]);
    r.controller(&status_event(OP_REJECT, 0));
    r.controller(&up(0x0F, 0, PHONE));
    assert_eq!(r.told(), [request(PHONE), status_event(OP_REJECT, 0), up(0x0F, 0, PHONE)]);
    // This host heard nothing, and can have voice now
    assert!(r.heard().is_empty());
    r.host_voice();
    assert_eq!(r.b.voice.owner(HEADSET_VOICE.into()), Some(Owner::BlueCaster));
}

#[test]
fn each_host_only_on_its_own_links() {
    let mut r = rig();
    r.guest(&setup(HEADSET_LINK));
    r.guest(&setup(0x70));
    r.guest(&accept(HEADSET));
    r.guest(&reject(PHONE, 0x0F));
    let unknown = |op| status_event(op, UNKNOWN_CONNECTION);
    assert_eq!(r.told(), [unknown(OP_SETUP), unknown(OP_SETUP), unknown(OP_ACCEPT), unknown(OP_REJECT)]);
    r.guest(&cmd(OP_SETUP, &[PHONE_LINK, 0]));
    r.guest(&cmd(OP_ACCEPT, &PHONE));
    let invalid = |op| status_event(op, INVALID_PARAMETERS);
    assert_eq!(r.told(), [invalid(OP_SETUP), invalid(OP_ACCEPT)]);
    // This host cannot end Windows' voice link, or send on it
    r.windows_voice();
    r.primary(&cmd(OP_DISCONNECT, &[PHONE_VOICE, 0, 0x13]));
    assert_eq!(r.heard(), [unknown(OP_DISCONNECT)]);
    assert!(!r.primary(&data(PHONE_VOICE)));
    assert!(r.sent().is_empty());
    // ...nor Windows this host's. Its data stays here
    let mut r = rig();
    r.host_voice();
    r.guest(&cmd(OP_DISCONNECT, &[HEADSET_VOICE, 0, 0x13]));
    assert_eq!(r.told(), [unknown(OP_DISCONNECT)]);
    r.guest(&data(HEADSET_VOICE));
    assert!(r.sent().is_empty());
    r.controller(&data(HEADSET_VOICE));
    assert!(r.primary(&data(HEADSET_VOICE)));
    assert_eq!((r.heard(), r.sent()), (vec![data(HEADSET_VOICE)], vec![data(HEADSET_VOICE)]));
    assert!(r.told().is_empty());
}

#[test]
fn windows_voice_link_keeps_this_host_from_one() {
    let mut r = rig();
    // From the moment it is set up
    r.guest(&setup(PHONE_LINK));
    r.sent();
    r.primary(&setup(HEADSET_LINK));
    assert_eq!(r.heard(), [status_event(OP_SETUP, LIMITED_RESOURCES)]);
    assert!(r.sent().is_empty());
    r.controller(&status_event(OP_SETUP, 0));
    r.controller(&up(0, PHONE_VOICE, PHONE));
    // ...and its headphones, of whose request it does not hear
    r.controller(&request(HEADSET));
    assert_eq!(r.sent(), [reject(HEADSET, LIMITED_RESOURCES)]);
    r.controller(&status_event(OP_REJECT, 0));
    r.controller(&up(LIMITED_RESOURCES, 0, HEADSET));
    assert!(r.heard().is_empty());
    assert_eq!(r.b.voice.owner(PHONE_VOICE.into()), Some(Owner::Windows));
    // Until it ended
    r.controller(&down(PHONE_VOICE));
    r.primary(&setup(HEADSET_LINK));
    assert_eq!(r.sent(), [setup(HEADSET_LINK)]);
}

#[test]
fn this_hosts_voice_link_keeps_windows_from_one() {
    let mut r = rig();
    r.host_voice();
    r.guest(&setup(PHONE_LINK));
    assert_eq!(r.told(), [status_event(OP_SETUP, LIMITED_RESOURCES)]);
    r.controller(&request(PHONE));
    assert_eq!(r.sent(), [reject(PHONE, LIMITED_RESOURCES)]);
    r.controller(&status_event(OP_REJECT, 0));
    r.controller(&up(LIMITED_RESOURCES, 0, PHONE));
    assert!(r.told().is_empty());
    assert_eq!(
        r.io.decisions,
        [
            "windows voice link refused: BlueCaster has one",
            "voice request turned away: the other host has a voice link"
        ]
    );
    r.controller(&down(HEADSET_VOICE));
    r.heard();
    r.guest(&setup(PHONE_LINK));
    assert_eq!(r.sent(), [setup(PHONE_LINK)]);
}

#[test]
fn a_link_that_fails_does_not_block_the_other_host() {
    let mut r = rig();
    // Refused by the adapter at once
    r.guest(&setup(PHONE_LINK));
    r.controller(&status_event(OP_SETUP, 0x0C));
    // Failed later
    r.guest(&setup(PHONE_LINK));
    r.controller(&status_event(OP_SETUP, 0));
    r.controller(&up(0x1F, 0, PHONE));
    let told = [status_event(OP_SETUP, 0x0C), status_event(OP_SETUP, 0), up(0x1F, 0, PHONE)];
    assert_eq!(r.told(), told);
    r.sent();
    r.primary(&setup(HEADSET_LINK));
    assert_eq!(r.sent(), [setup(HEADSET_LINK)]);
    r.controller(&status_event(OP_SETUP, 0));
    // The adapter never tells how this one ended
    r.guest(&setup(PHONE_LINK));
    assert_eq!(r.told(), [status_event(OP_SETUP, LIMITED_RESOURCES)]);
    r.advance(SETUP_MAX.as_millis() as u64);
    r.guest(&setup(PHONE_LINK));
    assert_eq!(r.sent(), [setup(PHONE_LINK)]);
}

#[test]
fn an_accept_the_adapter_refused_can_be_repeated() {
    let mut r = rig();
    r.controller(&request(PHONE));
    r.guest(&accept(PHONE));
    r.controller(&status_event(OP_ACCEPT, 0x12));
    r.sent();
    r.guest(&accept(PHONE));
    assert_eq!(r.sent(), [accept(PHONE)]);
}

#[test]
fn completed_packets_go_to_the_owner_who_wants_them() {
    let mut r = rig();
    r.windows_voice();
    r.guest(&cmd(OP_WRITE_FLOW_CONTROL, &[1]));
    assert_eq!(r.told(), [complete(OP_WRITE_FLOW_CONTROL, 0)]);
    let (voice, phone, headset) = (PHONE_VOICE.into(), PHONE_LINK.into(), HEADSET_LINK.into());
    r.controller(&completed(&[(voice, 2), (headset, 3), (phone, 1)]));
    assert_eq!(r.told(), [completed(&[(voice, 2), (phone, 1)])]);
    assert_eq!(r.heard(), [completed(&[(headset, 3)])]);
    // Turned off: the adapter counts on, and Windows does not hear
    r.guest(&cmd(OP_WRITE_FLOW_CONTROL, &[0]));
    r.told();
    r.controller(&completed(&[(voice, 1), (headset, 1)]));
    assert!(r.told().is_empty());
    assert_eq!(r.heard(), [completed(&[(headset, 1)])]);
    assert!(r.sent().is_empty());
    // The same for this host. The adapter keeps counting for the other
    let mut r = rig();
    r.host_voice();
    let mine = completed(&[(HEADSET_VOICE.into(), 1)]);
    r.controller(&mine);
    assert!(r.heard().is_empty());
    for on in [1, 0] {
        r.primary(&cmd(OP_WRITE_FLOW_CONTROL, &[on]));
        assert_eq!(r.sent(), [cmd(OP_WRITE_FLOW_CONTROL, &[1])]);
        r.controller(&complete(OP_WRITE_FLOW_CONTROL, 0));
        assert_eq!(r.heard(), [complete(OP_WRITE_FLOW_CONTROL, 0)]);
        r.controller(&mine);
        assert_eq!(r.heard().len(), usize::from(on));
    }
}

/// Windows never has more voice packets at the adapter than there are
/// buffers, and its voice takes none of its data buffers
#[test]
fn windows_voice_stays_within_the_buffers() {
    let mut r = rig();
    r.windows_voice();
    for _ in 0..COUNT + 2 {
        r.guest(&data(PHONE_VOICE));
    }
    assert_eq!(r.sent().len(), usize::from(COUNT));
    let acl = vec![ACL, PHONE_LINK, 0x20, 1, 0, 9];
    r.guest(&acl);
    assert_eq!(r.sent(), [acl]);
    r.controller(&completed(&[(PHONE_VOICE.into(), 2)]));
    for _ in 0..COUNT {
        r.guest(&data(PHONE_VOICE));
    }
    assert_eq!(r.sent().len(), 2);
    // Longer than a buffer, cut short, empty
    r.controller(&completed(&[(PHONE_VOICE.into(), COUNT.into())]));
    let mut long = data(PHONE_VOICE);
    long[3] += 1;
    long.push(0);
    for bad in [&long[..], &data(PHONE_VOICE)[..20], &[SCO, PHONE_VOICE, 0, 0], &[SCO]] {
        assert!(r.guest(bad));
    }
    assert!(r.sent().is_empty());
    // The next link starts with all of them
    r.guest(&data(PHONE_VOICE));
    r.controller(&down(PHONE_VOICE));
    r.windows_voice();
    for _ in 0..COUNT {
        r.guest(&data(PHONE_VOICE));
    }
    assert_eq!(r.sent().len(), usize::from(COUNT));
}

#[test]
fn windows_reads_its_own_voice_setting_and_the_adapters_buffers() {
    let mut r = rig();
    r.guest(&cmd(OP_READ_VOICE_SETTING, &[]));
    r.guest(&cmd(OP_WRITE_VOICE_SETTING, &[0x43, 0]));
    r.guest(&cmd(OP_READ_VOICE_SETTING, &[]));
    r.guest(&cmd(OP_WRITE_VOICE_SETTING, &[]));
    r.guest(&cmd(OP_READ_FLOW_CONTROL, &[]));
    assert_eq!(
        r.told(),
        [
            complete_with(OP_READ_VOICE_SETTING, &[0, 0x60, 0]),
            complete(OP_WRITE_VOICE_SETTING, 0),
            complete_with(OP_READ_VOICE_SETTING, &[0, 0x43, 0]),
            complete(OP_WRITE_VOICE_SETTING, INVALID_PARAMETERS),
            complete_with(OP_READ_FLOW_CONTROL, &[0, 0]),
        ]
    );
    // The adapter keeps this host's
    assert!(r.sent().is_empty());
    r.primary(&cmd(OP_WRITE_VOICE_SETTING, &[0x60, 0]));
    assert_eq!(r.sent(), [cmd(OP_WRITE_VOICE_SETTING, &[0x60, 0])]);
    r.guest(&cmd(OP_READ_BUFFER_SIZE, &[]));
    let told = r.told().remove(0);
    assert_eq!((told[9], u16_at(&told, 12)), (LENGTH, COUNT.into()));
}

/// With voice off, and on an adapter without a way for voice, Windows' controller
/// is as before there was voice
#[test]
fn without_a_way_for_voice_data_windows_gets_none() {
    for carried in [true, false] {
        let mut r = Rig::new(&[]);
        r.b.carry_voice(if carried { Way::Packets } else { Way::None });
        r.primary(&cmd(OP_READ_BUFFER_SIZE, &[]));
        r.controller(&complete_with(OP_READ_BUFFER_SIZE, &[0, 0xFD, 3, LENGTH, 8, 0, COUNT, 0]));
        // Only an adapter that carries voice is told to count it
        assert_eq!(r.sent().len(), 1 + usize::from(carried));
        r.controller(&complete(OP_WRITE_FLOW_CONTROL, 0));
        assert!(!r.b.offer_voice(!carried));
        connect(&mut r, true, PHONE_LINK, PHONE);
        for op in [OP_SETUP, OP_ACCEPT, OP_REJECT, OP_READ_VOICE_SETTING, OP_WRITE_VOICE_SETTING] {
            assert!(!r.guest(&cmd(op, &[PHONE_LINK, 0])), "{op:04x}");
        }
        assert!(!r.guest(&data(PHONE_VOICE)));
        r.guest(&cmd(OP_READ_BUFFER_SIZE, &[]));
        assert_eq!(r.told()[0][9..], [0, 4, 0, 0, 0]);
        r.controller(&request(PHONE));
        assert_eq!(r.sent(), [reject(PHONE, LIMITED_RESOURCES)]);
        r.controller(&status_event(OP_REJECT, 0));
        r.controller(&up(LIMITED_RESOURCES, 0, PHONE));
        assert!(r.told().is_empty() && r.heard().is_empty());
    }
}

/// An adapter on USB whose isochronous interface is open: `length` and `count`
/// are its voice buffers
fn on_usb(length: u8, count: u8) -> Rig {
    let mut r = Rig::new(&[]);
    r.b.carry_voice(Way::Isochronous);
    r.primary(&cmd(OP_READ_BUFFER_SIZE, &[]));
    r.controller(&complete_with(OP_READ_BUFFER_SIZE, &[0, 0xFD, 3, length, 8, 0, count, 0]));
    r.b.audio_ready = true;
    r
}

#[test]
fn an_adapter_on_usb_is_counted_by_the_way_to_it() {
    let mut r = on_usb(LENGTH, 1);
    // Both hosts share the queue in front of it, whatever it has itself
    let told = r.heard();
    assert_eq!(told[0][9..], [LENGTH, told[0][10], 0, 8, 0]);
    assert!(r.b.offer_voice(true));
    // Its flow control stays as it is
    r.sent();
    r.primary(&cmd(OP_WRITE_FLOW_CONTROL, &[1]));
    assert_eq!(r.heard(), [complete(OP_WRITE_FLOW_CONTROL, 0)]);
    r.guest(&cmd(OP_WRITE_FLOW_CONTROL, &[1]));
    assert_eq!(r.told(), [complete(OP_WRITE_FLOW_CONTROL, 0)]);
    assert!(r.sent().is_empty());
    r.guest(&cmd(OP_READ_BUFFER_SIZE, &[]));
    assert_eq!(r.told()[0][9..], [LENGTH, 4, 0, 8, 0]);

    connect(&mut r, true, PHONE_LINK, PHONE);
    assert_eq!(r.b.windows_voice_queue(), None);
    r.windows_voice();
    // Longer than the adapter's buffers: it is cut on its way
    let mut long = data(PHONE_VOICE);
    long[3] = 120;
    long.resize(4 + 120, 0);
    for _ in 0..10 {
        r.guest(&long);
    }
    assert_eq!((r.sent().len(), r.b.windows_voice_queue()), (8, Some(8)));
    let gone = completed(&[(PHONE_VOICE.into(), 3)]);
    r.controller(&gone);
    assert_eq!((r.told(), r.b.windows_voice_queue()), (vec![gone], Some(5)));
}

#[test]
fn an_adapter_on_usb_with_too_small_buffers_has_no_voice() {
    for (length, count) in [(0, 0), (LENGTH, 0), (47, 8)] {
        let mut r = on_usb(length, count);
        assert_eq!(r.heard()[0][12..], [0, 0]);
        assert!(!r.b.offer_voice(true));
    }
}

#[test]
fn an_adapter_that_does_not_count() {
    let mut r = Rig::new(&[]);
    r.b.carry_voice(Way::Packets);
    r.primary(&cmd(OP_READ_BUFFER_SIZE, &[]));
    r.controller(&complete_with(OP_READ_BUFFER_SIZE, &[0, 0xFD, 3, LENGTH, 8, 0, COUNT, 0]));
    r.controller(&complete(OP_WRITE_FLOW_CONTROL, 1));
    r.b.offer_voice(true);
    connect(&mut r, true, PHONE_LINK, PHONE);
    r.guest(&cmd(OP_WRITE_FLOW_CONTROL, &[1]));
    assert_eq!(r.told(), [complete(OP_WRITE_FLOW_CONTROL, DISALLOWED)]);
    // Its pace is Windows' own then
    r.windows_voice();
    for _ in 0..COUNT + 2 {
        r.guest(&data(PHONE_VOICE));
    }
    assert_eq!(r.sent().len(), usize::from(COUNT) + 2);
}

#[test]
fn windows_leaves_during_a_call() {
    let mut r = rig();
    r.windows_voice();
    r.guest(&cmd(OP_WRITE_VOICE_SETTING, &[0x43, 0]));
    r.told();
    assert!(!r.guest(&cmd(OP_RESET, &[])));
    assert_eq!(r.sent(), [cmd(OP_DISCONNECT, &[PHONE_LINK, 0, 0x13])]);
    // Nobody hears the rest of it
    r.controller(&data(PHONE_VOICE));
    r.controller(&completed(&[(PHONE_VOICE.into(), 1)]));
    // Its slots are not free yet
    r.primary(&setup(HEADSET_LINK));
    assert_eq!(r.heard(), [status_event(OP_SETUP, LIMITED_RESOURCES)]);
    r.controller(&down(PHONE_VOICE));
    r.controller(&status_event(OP_DISCONNECT, 0));
    r.controller(&down(PHONE_LINK));
    assert!(r.told().is_empty() && r.heard().is_empty());
    r.primary(&setup(HEADSET_LINK));
    assert_eq!(r.sent(), [setup(HEADSET_LINK)]);
    // Its settings are gone too
    r.guest(&cmd(OP_READ_VOICE_SETTING, &[]));
    assert_eq!(r.told(), [complete_with(OP_READ_VOICE_SETTING, &[0, 0x60, 0])]);
}

#[test]
fn windows_leaves_while_a_voice_link_is_set_up() {
    let mut r = rig();
    r.guest(&setup(PHONE_LINK));
    r.controller(&status_event(OP_SETUP, 0));
    r.told();
    r.b.guest_closed(&mut r.io);
    r.controller(&status_event(OP_DISCONNECT, 0));
    r.sent();
    r.controller(&up(0, PHONE_VOICE, PHONE));
    assert_eq!(r.sent(), [cmd(OP_DISCONNECT, &[PHONE_VOICE, 0, 0x13])]);
    assert!(r.told().is_empty() && r.heard().is_empty());
}

#[test]
fn this_host_resets_the_adapter() {
    let mut r = rig();
    r.windows_voice();
    r.primary(&cmd(OP_RESET, &[]));
    let ended = |handle| vec![EVENT, 5, 4, 0, handle, 0, LOCAL_HOST_TERMINATED];
    assert_eq!(r.told(), [ended(PHONE_VOICE), ended(PHONE_LINK)]);
    r.controller(&complete(OP_RESET, 0));
    // The adapter forgot that it counts
    set_up(&mut r);
    connect(&mut r, true, PHONE_LINK, PHONE);
    r.guest(&setup(PHONE_LINK));
    r.controller(&status_event(OP_SETUP, 0));
    r.told();
    r.primary(&cmd(OP_RESET, &[]));
    assert_eq!(r.told(), [failed(PHONE, LOCAL_HOST_TERMINATED), ended(PHONE_LINK)]);
    r.controller(&complete(OP_RESET, 0));
    assert!(!r.b.voice.busy_for(Owner::BlueCaster));
}

/// The data link ends, and with it whatever ran on it
#[test]
fn a_lost_data_link_takes_its_voice_link_along() {
    let mut r = rig();
    r.windows_voice();
    r.controller(&down(PHONE_LINK));
    assert_eq!(r.told(), [down(PHONE_LINK)]);
    r.primary(&setup(HEADSET_LINK));
    assert_eq!(r.sent(), [setup(HEADSET_LINK)]);
}

#[test]
fn events_cut_short_do_not_panic() {
    for full in [request(PHONE), up(0, 9, PHONE), down(9), vec![EVENT, 0x2D, 9, 0, 9, 0, 1, 2, 3]] {
        for cut in 0..full.len() {
            let mut r = rig();
            r.windows_voice();
            r.controller(&full[..cut]);
        }
    }
}
