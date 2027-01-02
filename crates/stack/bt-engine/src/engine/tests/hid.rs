//! Keyboards and mice, through the whole engine

use bt_proto::l2cap::{connection_result, psm};
use bt_proto::sdp::attribute;

use super::*;
use crate::hid::HidEvent;

const DESCRIPTOR: [u8; 3] = [0x05, 0x01, 0xC0];
/// Shift and "a"
const KEYS: [u8; 9] = [1, 2, 0, 4, 0, 0, 0, 0, 0];

/// What the device answers for its report descriptor
pub fn hid_record() -> Element {
    let descriptor = Element::Sequence(vec![Element::U8(0x22), Element::Text(DESCRIPTOR.to_vec())]);
    Element::Sequence(vec![Element::U16(attribute::HID_DESCRIPTOR_LIST), Element::Sequence(vec![descriptor])])
}

fn sim(t: Traits) -> Sim {
    let mut s = Sim::new(t);
    s.e.hid_set_devices(s.now, vec![A]);
    s
}

impl Sim {
    fn take_hid(&mut self) -> Vec<HidEvent> {
        let hid = |e| if let Event::Hid { addr: A, event } = e { Some(event) } else { None };
        self.take().into_iter().filter_map(hid).collect()
    }

    fn hid_connected(t: Traits) -> Sim {
        let mut s = sim(t);
        s.e.hid_connect(s.now, A);
        s.run();
        assert_eq!(s.take_hid(), [descriptor(), HidEvent::Connected]);
        s
    }

    fn hid_sends(&mut self, psm: u16, message: &[u8]) {
        let cid = self.channels.iter().find(|c| c.psm == psm).unwrap().engine;
        self.send(cid, message);
        self.run();
    }

    fn closes(&mut self, psm: u16) {
        let c = self.channels.remove(self.channels.iter().position(|c| c.psm == psm).unwrap());
        self.signal(9, Signal::DisconnectionRequest { dcid: c.engine, scid: c.own });
        self.run();
    }

    fn encrypts(&mut self) {
        self.encrypted = true;
        self.event(0x08, &[0, H as u8, 0, 1]);
        self.run();
    }
}

fn descriptor() -> HidEvent {
    HidEvent::Descriptor(Ok(DESCRIPTOR.to_vec()))
}

#[test]
fn a_keyboard_is_connected_and_types() {
    let mut s = Sim::hid_connected(Traits { deaf_before_encryption: true, ..Traits::default() });
    let psms: Vec<_> = s.channels.iter().map(|c| c.psm).collect();
    assert_eq!(psms, [psm::HID_CONTROL, psm::HID_INTERRUPT]);
    s.hid_sends(psm::HID_INTERRUPT, &[&[0xA1], &KEYS[..]].concat());
    let report = HidEvent::Report(KEYS.to_vec());
    assert_eq!(format!("{report:?}"), "Report");
    assert_eq!(s.take_hid(), [report]);
    // Handshakes, input on the wrong channel, nothing
    s.hid_sends(psm::HID_CONTROL, &[0x00]);
    s.hid_sends(psm::HID_CONTROL, &[0xA1, 1]);
    s.hid_sends(psm::HID_INTERRUPT, &[]);
    assert_eq!(s.take_hid(), []);
    assert!(s.e.hid_send_output(s.now, A, &[1, 5]));
    s.run();
    assert_eq!(s.hid, [(psm::HID_INTERRUPT, vec![0xA2, 1, 5])]);
    // Feature reports: one request at a time, each with its answer
    s.hid.clear();
    s.e.hid_set_feature(s.now, A, &[3, 9]);
    s.e.hid_get_feature(s.now, A, 2);
    s.e.hid_get_feature(s.now, A, 4);
    s.run();
    assert_eq!(s.hid, [(psm::HID_CONTROL, vec![0x53, 3, 9])]);
    s.hid_sends(psm::HID_CONTROL, &[0x00]);
    assert_eq!(s.hid[1..], [(psm::HID_CONTROL, vec![0x43, 2])]);
    s.hid_sends(psm::HID_CONTROL, &[0xA3, 2, 7, 8]);
    assert_eq!(s.take_hid(), [HidEvent::Feature { id: 2, data: Some(vec![7, 8]) }]);
    assert_eq!(s.hid[2..], [(psm::HID_CONTROL, vec![0x43, 4])]);
    // No answer in time; a late one is nobody's
    s.wait();
    assert_eq!(s.take_hid(), [HidEvent::Feature { id: 4, data: None }]);
    s.hid_sends(psm::HID_CONTROL, &[0xA3, 4, 1]);
    assert_eq!(s.take_hid(), []);
    // Connected already
    s.e.hid_connect(s.now, A);
    s.run();
    assert_eq!(s.take_hid(), []);
    s.e.hid_set_devices(s.now, vec![]);
    s.run();
    assert_eq!((s.take_hid(), s.up), (vec![HidEvent::Disconnected], false));
    assert!(!s.e.hid_send_output(s.now, A, &[1, 5]));
    assert_eq!(s.e.next_timeout(), None);
}

#[test]
fn a_keyboard_comes_back_by_itself() {
    // It encrypts the link, or leaves that to this side
    for encrypts in [true, false] {
        let mut s = sim(Traits::default());
        s.link_up(0x03);
        s.run();
        s.opens(psm::HID_CONTROL);
        assert_eq!(s.take_hid(), [HidEvent::Asked { accepted: true }]);
        assert_eq!(s.channels[0].engine, 0, "not before the encryption");
        if encrypts {
            s.encrypts();
        } else {
            s.wait();
            assert_eq!(s.now, 500 * MS);
        }
        assert!(s.encrypted && s.channels[0].engine != 0);
        s.opens(psm::HID_INTERRUPT);
        assert_eq!(s.take_hid(), [HidEvent::Connected, descriptor()]);
        assert_eq!(s.commands.contains(&0x0411), !encrypts);
        s.link_down(status::REMOTE_USER_TERMINATED);
        s.run();
        assert_eq!((s.take_hid(), s.e.next_timeout()), (vec![HidEvent::Disconnected], None));
    }
}

#[test]
fn a_stranger_gets_no_channel() {
    let mut s = sim(Traits::default());
    s.e.hid_set_devices(s.now, vec![BdAddr([9; 6])]);
    s.link_up(0x03);
    s.run();
    s.opens(psm::HID_CONTROL);
    s.opens(psm::HID_INTERRUPT);
    assert_eq!(s.refused, [connection_result::SECURITY_BLOCK; 2]);
    assert_eq!(s.take_hid(), [HidEvent::Asked { accepted: false }]);
    // And the link is not secured, which might pair
    assert!(!s.commands.contains(&0x0411) && s.e.next_timeout().is_none_or(|t| t > 500 * MS));
    s.e.hid_connect(s.now, A);
    s.run();
    assert_eq!(s.take_hid(), [HidEvent::ConnectFailed(status::COMMAND_DISALLOWED)]);
}

#[test]
fn the_control_channel_comes_first_and_the_other_in_time() {
    let mut s = sim(Traits::default());
    s.link_up(0x03);
    s.run();
    s.encrypts();
    s.opens(psm::HID_INTERRUPT);
    assert_eq!((s.refused.len(), s.take_hid()), (1, vec![]));
    s.opens(psm::HID_CONTROL);
    s.opens(psm::HID_CONTROL);
    assert_eq!((s.refused.len(), s.take_hid()), (2, vec![HidEvent::Asked { accepted: true }]));
    while s.up {
        s.wait();
    }
    assert_eq!(s.take_hid(), [HidEvent::ConnectFailed(status::CONNECTION_TIMEOUT)]);
    assert!(s.now <= 60 * 1000 * MS);
}

#[test]
fn a_device_that_cannot_be_secured_gets_nothing() {
    let mut s = sim(Traits { auth: status::AUTHENTICATION_FAILURE, ..Traits::default() });
    s.link_up(0x03);
    s.run();
    s.opens(psm::HID_CONTROL);
    s.take();
    s.wait();
    // The refusal goes out with the end of the link, or not at all
    assert_eq!(s.channels.iter().filter(|c| c.engine != 0).count(), 0);
    assert_eq!(s.take_hid(), [HidEvent::ConnectFailed(status::AUTHENTICATION_FAILURE)]);
    assert!(!s.up);
}

#[test]
fn connects_of_keyboards_that_fail() {
    for (t, reason) in [
        (Traits { page: status::PAGE_TIMEOUT, ..Traits::default() }, status::PAGE_TIMEOUT),
        (Traits { auth: 6, ..Traits::default() }, 6),
    ] {
        let mut s = sim(t);
        s.e.hid_connect(s.now, A);
        s.run();
        assert_eq!(s.take_hid(), [HidEvent::ConnectFailed(reason)]);
        assert!(!s.up);
    }
    // Taken back while it is paged
    let mut s = sim(Traits::default());
    s.e.hid_connect(s.now, A);
    s.e.hid_set_devices(s.now, vec![]);
    s.run();
    assert_eq!((s.take_hid(), s.up), (vec![HidEvent::Disconnected], false));
}

#[test]
fn a_link_that_breaks_while_a_keyboard_connects() {
    let mut connected = 0;
    for n in 0..20 {
        let mut s = sim(Traits { breaks_after: Some(n), ..Traits::default() });
        s.e.hid_connect(s.now, A);
        s.run();
        let mut events = s.take_hid();
        if events.contains(&HidEvent::Connected) {
            connected += 1;
            s.link_down(8);
            s.run();
            events.extend(s.take_hid());
            assert_eq!(events.last(), Some(&HidEvent::Disconnected));
        } else {
            assert_eq!(events.last(), Some(&HidEvent::ConnectFailed(8)), "{n}");
        }
        assert_eq!(s.e.next_timeout(), None, "{n}");
        s.t.breaks_after = None;
        s.e.hid_connect(s.now, A);
        s.run();
        assert_eq!(s.take_hid().last(), Some(&HidEvent::Connected), "{n}");
    }
    assert!((3..18).contains(&connected), "{connected}");
}

#[test]
fn a_keyboard_ends_its_connection() {
    for psm in [psm::HID_INTERRUPT, psm::HID_CONTROL] {
        let mut s = Sim::hid_connected(Traits::default());
        s.closes(psm);
        assert_eq!((s.take_hid(), s.up), (vec![HidEvent::Disconnected], false));
    }
    // Virtual cable unplug
    let mut s = Sim::hid_connected(Traits::default());
    s.hid_sends(psm::HID_CONTROL, &[0x15]);
    assert_eq!((s.take_hid(), s.up), (vec![HidEvent::Disconnected], false));
}

#[test]
fn headphones_with_keys_keep_their_link() {
    let mut s = Sim::streaming(Traits::default());
    s.e.hid_set_devices(s.now, vec![A]);
    s.opens(psm::HID_CONTROL);
    s.opens(psm::HID_INTERRUPT);
    assert_eq!(s.take_hid(), [HidEvent::Asked { accepted: true }, HidEvent::Connected, descriptor()]);
    s.e.hid_set_devices(s.now, vec![]);
    s.run();
    assert_eq!((s.take_hid(), s.up), (vec![HidEvent::Disconnected], true));
    assert!(s.media(1));
}

#[test]
fn a_number_is_shown_for_the_device_being_added() {
    let mut s = sim(Traits::default());
    s.e.set_display(Some(A));
    s.link_up(0x03);
    s.run();
    s.take();
    s.with_addr(0x3B, &[], &123_456u32.to_le_bytes());
    s.run();
    let events = s.take();
    let [Event::Passkey { addr: A, passkey, legacy: false }] = events[..] else { panic!("{events:?}") };
    assert_eq!(passkey.digits(), "123456");
    assert!(!format!("{events:?}").contains("123456"));
    s.with_addr(0x36, &[0], &[]);
    s.run();
    assert_eq!(s.take(), [Event::DisplayEnded { addr: A }]);
}
