//! What a MediaTek controller gets for LE Audio: its set-up command, its own
//! USB interface and a deeper queue. In a program of its own: which
//! controller is open is known to the whole process, so these would disturb
//! the unit tests beside them.

// The unit tests' controller and headphones; not all of them is used here
#[allow(dead_code)]
#[path = "../src/tests/earbud.rs"]
mod earbud;
#[allow(dead_code)]
#[path = "../src/tests/fake.rs"]
mod fake;
#[allow(dead_code)]
#[path = "../src/tests/headset.rs"]
mod headset;
#[allow(dead_code)]
#[path = "../src/tests/keyboard.rs"]
mod keyboard;
#[allow(dead_code)]
#[path = "../src/tests/usb.rs"]
mod usb;

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bt_api::{A2dpSetup, Adapter, Auracast, CapsObserver, RawSep, RemoteSeps, SepHint};
use bt_chips::mtk_command;
use bt_hci::TransportSource;
use bt_stack_host::{BondFiles, HostConfig, LeAudio, LeSetup, StackHost};
use le_audio::broadcast::{BroadcastConfig, BroadcastLayout, STANDARD_PRESET};
use le_audio::presets::PresetTable;

use fake::{Behaviour, Fake};
use usb::UsbFake;

const MEDIATEK: u16 = 0x0046;
const INTEL: u16 = 0x0002;
const ISO_SETUP: [u8; 5] = [0x98, 0xFD, 0x02, 0x56, 0x01];

/// One test at a time
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

struct Observer;

impl CapsObserver for Observer {
    fn sep(&self, _sep: &RawSep) -> SepHint {
        SepHint { wants_link_clock: false, log: None }
    }

    fn summary(&self, _seps: &RemoteSeps) -> String {
        String::new()
    }

    fn output_summary(&self, _seps: &RemoteSeps) -> String {
        String::new()
    }
}

fn behaviour(company: u16) -> Behaviour {
    Behaviour { le: true, company, iso_packets: 24, ..Behaviour::default() }
}

fn start(transport: Box<dyn TransportSource>, le_audio: bool) -> StackHost {
    let a2dp = A2dpSetup { source: vec![], sink: vec![], observer: Arc::new(Observer) };
    let audio = le_audio.then(LeAudio::default);
    let le = Some(LeSetup { files: BondFiles::default(), audio, asha: false, cross_keys: false });
    StackHost::start(HostConfig { le, ..HostConfig::new(a2dp) }, transport, Arc::default()).unwrap()
}

/// Waits until a command sent after the start is answered: those before it
/// are too
fn settle(host: &StackHost) {
    assert!(host.controller_responds(Duration::from_secs(5)));
}

/// Broadcasts silence to nobody until no more goes out, as the controller
/// reports nothing completed; the packets it got
fn broadcast(host: &StackHost, fake: &Fake) -> Vec<Vec<u8>> {
    let config = BroadcastConfig {
        name: "Test".into(),
        code: None,
        preset: PresetTable::new().find(STANDARD_PRESET).unwrap().clone(),
        rear_preset: None,
        layout: BroadcastLayout::Stereo,
        broadcast_id: 1,
    };
    let silence = |plan: &le_audio::plan::StreamPlan| vec![vec![0; plan.max_octets().into()]; plan.cis.len()];
    host.le_start_broadcast(config, &silence).map(drop).unwrap();
    let mut sent = 0;
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(200));
        let now = fake.world().iso.len();
        if now > 0 && now == sent {
            break;
        }
        sent = now;
    }
    let packets = std::mem::take(&mut fake.world().iso);
    host.le_stop_broadcast();
    packets
}

#[test]
fn a_mediatek_controller_gets_the_iso_setup_once_per_start() {
    let _turn = turn();
    let fake = Fake::new(behaviour(MEDIATEK));
    for starts in 1..=2 {
        let host = start(Box::new(fake.clone()), true);
        settle(&host);
        let w = fake.world();
        assert_eq!(w.vendor_commands, vec![ISO_SETUP.to_vec(); starts]);
        // After the last step of HCI init, before anything else
        let at = w.commands.iter().rposition(|&c| c == 0xFD98).unwrap();
        assert_eq!(w.commands[at - 1], 0x0C1A);
        drop(w);
        host.shutdown();
    }
}

#[test]
fn other_controllers_and_le_audio_off_get_none() {
    let _turn = turn();
    for (company, le_audio) in [(0x5D, true), (INTEL, true), (MEDIATEK, false)] {
        let fake = Fake::new(behaviour(company));
        let host = start(Box::new(fake.clone()), le_audio);
        settle(&host);
        assert_eq!(fake.world().vendor_commands, Vec::<Vec<u8>>::new(), "0x{company:04X}, LE Audio {le_audio}");
        host.shutdown();
    }
}

#[test]
fn a_typed_command_goes_in_its_place() {
    let _turn = turn();
    let typed = mtk_command::parse("FD98 08 01").unwrap();
    mtk_command::set(typed.clone());
    let sent = |company, le_audio| {
        let fake = Fake::new(behaviour(company));
        let host = start(Box::new(fake.clone()), le_audio);
        settle(&host);
        host.shutdown();
        std::mem::take(&mut fake.world().vendor_commands)
    };
    let got = [sent(MEDIATEK, true), sent(MEDIATEK, false), sent(INTEL, true)];
    // The loader's to send, and there is none here
    mtk_command::set_before_reset(true);
    let before_reset = sent(MEDIATEK, true);
    mtk_command::set_before_reset(false);
    mtk_command::set(None);
    let typed = typed.unwrap();
    assert_eq!(got, [vec![typed.clone()], vec![typed], vec![]]);
    assert!(before_reset.is_empty());
}

#[test]
fn iso_goes_to_the_third_usb_interface_padded_and_twelve_deep() {
    let _turn = turn();
    let usb = UsbFake { mediatek: true, ..UsbFake::new(behaviour(MEDIATEK)) };
    let host = start(Box::new(usb.clone()), true);
    settle(&host);
    assert_eq!(usb.fake.world().vendor_commands, [ISO_SETUP]);
    let log = usb.state.log();
    assert!(log.iter().any(|l| l == "claim 2") && log.iter().any(|l| l == "alt 2=1"), "{log:?}");
    let packets = broadcast(&host, &usb.fake);
    // Two streams
    assert_eq!(packets.len(), 2 * 12);
    assert!(packets.iter().all(|p| p.len() == 342));
    host.shutdown();
}

#[test]
fn the_queue_of_other_controllers_stays_short() {
    let _turn = turn();
    let sent = |company| {
        let fake = Fake::new(behaviour(company));
        let host = start(Box::new(fake.clone()), true);
        let packets = broadcast(&host, &fake);
        host.shutdown();
        packets.len()
    };
    assert_eq!([sent(INTEL), sent(MEDIATEK)], [2 * 2, 2 * 12]);
    // Adapters > Developer
    bt_stack_host::set_iso_queue(6);
    let debug = [sent(INTEL), sent(MEDIATEK)];
    bt_stack_host::set_iso_queue(0);
    assert_eq!(debug, [2 * 2, 2 * 6]);
}
