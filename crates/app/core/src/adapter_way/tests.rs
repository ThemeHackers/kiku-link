use os_api::fake::{FakeAdapters, FakeOs};

use super::*;

const DONGLE: &str = r"USB\VID_0BDA&PID_8771\1-4";

fn controller(id: &str, usb: Option<&str>, blocked: bool) -> SystemController {
    SystemController { id: id.into(), usb_instance_id: usb.map(str::to_owned), place: "serial0-0".into(), blocked }
}

const SYSTEM: Way = Way::Refused("system");

/// The way of a USB adapter; a controller of the system's is hci0, and
/// `System("hci0")` is [`SYSTEM`]
fn way(setting: WaySetting, access: bool, chip: Chip, hci0: Option<bool>, helper: Helper) -> Way {
    let c = hci0.map(|blocked| controller("hci0", Some(DONGLE), blocked));
    let usb = Usb { may_open: Some(access), chip, in_use: false };
    match decide(setting, Facts { usb: Some(usb), controller: c.as_ref(), helper }) {
        Way::System(name) => {
            assert_eq!(name, "hci0");
            SYSTEM
        }
        way => way,
    }
}

const MISSING: Way = Way::Refused("error.adapter_helper_missing");
const PERMISSION: Way = Way::Refused("error.adapter_permission");
const BLOCKED: Way = Way::Refused("error.adapter_blocked");

/// The system driver's side, in the order of the tables below: no
/// controller; the helper missing, without its privilege, ready; ready and
/// the wireless switch off
const SIDES: [(Option<bool>, Helper); 5] = [
    (None, Helper::Ready),
    (Some(false), Helper::Missing),
    (Some(false), Helper::NotAllowed),
    (Some(false), Helper::Ready),
    (Some(true), Helper::Ready),
];

#[track_caller]
fn table(setting: WaySetting, access: bool, chip: Chip, expected: [Way; 5]) {
    for ((hci0, helper), want) in SIDES.into_iter().zip(expected) {
        let got = way(setting, access, chip, hci0, helper);
        assert_eq!(got, want, "{setting:?}, access {access}, {chip:?}, controller blocked {hci0:?}, {helper:?}");
    }
}

#[test]
fn automatic_takes_direct_first_for_a_chip_that_runs_as_it_is() {
    use Way::Direct;
    let auto = WaySetting::Auto;
    table(auto, true, Chip::Runs, [Direct, Direct, Direct, Direct, Direct]);
    // Its firmware file is missing: the system's driver has its own
    table(auto, true, Chip::NoFirmware, [Direct, Direct, Direct, SYSTEM, Direct]);
    // The system's driver has loaded the firmware already
    table(auto, true, Chip::Loads, [Direct, Direct, Direct, SYSTEM, Direct]);
    table(auto, true, Chip::Unsupported, [NOT_SUPPORTED, MISSING, PERMISSION, SYSTEM, BLOCKED]);
    table(auto, false, Chip::Runs, [NO_ACCESS, NO_ACCESS, PERMISSION, SYSTEM, BLOCKED]);
    table(auto, false, Chip::NoFirmware, [NO_ACCESS, NO_ACCESS, PERMISSION, SYSTEM, BLOCKED]);
    table(auto, false, Chip::Loads, [NO_ACCESS, NO_ACCESS, PERMISSION, SYSTEM, BLOCKED]);
    table(auto, false, Chip::Unsupported, [NOT_SUPPORTED, MISSING, PERMISSION, SYSTEM, BLOCKED]);
}

#[test]
fn a_setting_forces_one_way() {
    let all = |w: Way| [w.clone(), w.clone(), w.clone(), w.clone(), w];
    let direct = WaySetting::Direct;
    table(direct, true, Chip::Runs, all(Way::Direct));
    table(direct, true, Chip::NoFirmware, all(Way::Direct));
    table(direct, true, Chip::Unsupported, all(NOT_SUPPORTED));
    table(direct, false, Chip::Runs, all(NO_ACCESS));
    table(direct, false, Chip::Unsupported, all(NOT_SUPPORTED));
    for access in [true, false] {
        for chip in [Chip::Runs, Chip::Loads, Chip::NoFirmware, Chip::Unsupported] {
            table(WaySetting::System, access, chip, [NOT_SUPPORTED, MISSING, PERMISSION, SYSTEM, BLOCKED]);
        }
    }
    // Another program has it from the system's driver
    let usb = Usb { may_open: Some(true), chip: Chip::Runs, in_use: true };
    let held = Facts { usb: Some(usb), controller: None, helper: Helper::Ready };
    assert_eq!(decide(WaySetting::System, held), IN_USE);
    assert_eq!(decide(WaySetting::Auto, held), Way::Direct, "the open says who has it");
}

#[test]
fn an_adapter_that_is_not_on_usb_has_the_systems_way_only() {
    for setting in [WaySetting::Auto, WaySetting::Direct, WaySetting::System] {
        let of = |blocked, helper| {
            let c = controller("hci3", None, blocked);
            decide(setting, Facts { usb: None, controller: Some(&c), helper })
        };
        assert_eq!(of(false, Helper::Ready), Way::System("hci3".into()));
        assert_eq!(of(false, Helper::Missing), MISSING);
        assert_eq!(of(false, Helper::NotAllowed), PERMISSION);
        assert_eq!(of(true, Helper::Ready), BLOCKED);
    }
}

#[test]
fn access_that_is_not_known_is_tried() {
    let usb = Usb { may_open: None, chip: Chip::Runs, in_use: false };
    assert_eq!(
        decide(WaySetting::Auto, Facts { usb: Some(usb), controller: None, helper: Helper::Missing }),
        Way::Direct
    );
}

#[test]
fn settings_have_keys() {
    for w in [WaySetting::Auto, WaySetting::Direct, WaySetting::System] {
        assert_eq!(WaySetting::from_key(w.key()), Some(w));
    }
    assert_eq!(WaySetting::from_key("usb"), None);
}

/// A USB adapter as the scan lists it
fn adapter(instance_id: &str, vid: u16, pid: u16) -> Adapter {
    let mut a = listed(&controller("hci0", Some(instance_id), false));
    (a.device.vid, a.device.pid) = (vid, pid);
    a.vendor = chips::vendor_for_usb(vid, pid, None);
    a.display_name = chips::display_name(vid, pid, None, a.vendor);
    a
}

fn with_way(instance_id: &str, way: Way) -> Adapter {
    let (vid, pid) = usb_ids(instance_id).unwrap_or_default();
    Adapter { way: Some(way), ..adapter(instance_id, vid, pid) }
}

/// Each adapter once, whichever of the two lists has it
#[test]
fn the_two_lists_become_one() {
    const CSR: &str = r"USB\VID_0A12&PID_0001\1-1";
    const HIDDEN: &str = r"USB\VID_1234&PID_5678\1-2";
    let os = FakeOs::default();
    let adapters = vec![adapter(CSR, 0x0A12, 0x0001), adapter(DONGLE, 0x0BDA, 0x8771)];
    os.set_adapters(FakeAdapters {
        usb: adapters.iter().map(|a| a.device.clone()).collect(),
        controllers: vec![
            controller("hci0", Some(&DONGLE.to_lowercase()), false),
            controller("hci1", None, false),
            controller("hci2", Some(HIDDEN), false),
        ],
        may_open: Some(false),
        ..Default::default()
    });
    let joined = join_with(adapters.clone(), &os, WaySetting::Auto, Helper::Ready, &|_| true);
    let ways: Vec<_> = joined.iter().map(|a| (a.device.instance_id.as_str(), a.way.clone().unwrap())).collect();
    assert_eq!(
        ways,
        [
            (CSR, NO_ACCESS),
            (DONGLE, Way::System("hci0".into())),
            (r"HCI\serial0-0", Way::System("hci1".into())),
            (HIDDEN, Way::System("hci2".into())),
        ]
    );
    assert_eq!(joined[2].display_name, "Bluetooth adapter (hci1)");
    assert_eq!((joined[3].device.vid, joined[3].device.pid), (0x1234, 0x5678));
    assert!(!usable(&joined[0], false) && usable(&joined[1], false) && usable(&joined[2], false));

    // Without access to USB devices being told, and no helper: direct
    os.set_adapters(FakeAdapters { usb: adapters.iter().map(|a| a.device.clone()).collect(), ..Default::default() });
    let joined = join_with(adapters, &os, WaySetting::Auto, Helper::Missing, &|_| true);
    assert!(joined.iter().all(|a| a.way == Some(Way::Direct)));
}

/// A chip without a loader runs with the system's driver, and is not called
/// unsupported then
#[test]
fn a_chip_without_a_loader_takes_the_systems_way() {
    const MARVELL: &str = r"USB\VID_0E8D&PID_0001\1-1";
    let a = adapter(MARVELL, 0x0E8D, 0x0001);
    assert!(a.display_name.ends_with(" [unsupported]"), "{}", a.display_name);
    let os = FakeOs::default();
    let plugged = |controllers| FakeAdapters {
        usb: vec![a.device.clone()],
        controllers,
        may_open: Some(true),
        ..Default::default()
    };
    os.set_adapters(plugged(vec![controller("hci0", Some(MARVELL), false)]));
    let joined = join_with(vec![a.clone()], &os, WaySetting::Auto, Helper::Ready, &|_| true);
    assert_eq!(joined[0].way, Some(Way::System("hci0".into())));
    assert!(!joined[0].display_name.contains("unsupported"));
    os.set_adapters(plugged(Vec::new()));
    let joined = join_with(vec![a.clone()], &os, WaySetting::Auto, Helper::Ready, &|_| true);
    assert_eq!(joined[0].way, Some(NOT_SUPPORTED));
}

const FIRST: &str = r"USB\VID_0A12&PID_0001\1-1";
const SECOND: &str = r"USB\VID_8087&PID_0033\1-2";

fn system_pick(name: &str, id: &str) -> Option<Pick> {
    let ids = usb_ids(id).unwrap_or_default();
    Some(Pick::System(SystemPick { controller: name.into(), ids, instance_id: id.into() }))
}

#[test]
fn a_stack_opens_the_adapter_asked_for() {
    let any = UsbSelector::default();
    let list = [with_way(FIRST, Way::System("hci0".into())), with_way(SECOND, Way::Direct)];
    let direct = Some(Pick::Direct { not: vec![FIRST.into()] });
    // None chosen: one opened directly first
    assert_eq!(pick(&list, &any, ""), direct);
    assert_eq!(pick(&list, &any, &FIRST.to_lowercase()), system_pick("hci0", FIRST));
    assert_eq!(pick(&list, &any, SECOND), direct);
    assert_eq!(pick(&list, &any, "gone"), direct);
    // One named on the command line, and no other
    let named = |id: &str| UsbSelector { instance_id: Some(id.into()), ..Default::default() };
    assert_eq!(pick(&list, &named(FIRST), SECOND), system_pick("hci0", FIRST));
    assert_eq!(pick(&list, &named("gone"), SECOND), None);
    let by_ids = UsbSelector { vid_pid: Some((0x0A12, 0x0001)), ..Default::default() };
    assert_eq!(pick(&list, &by_ids, SECOND), system_pick("hci0", FIRST));
    // One another part of BlueCaster has
    let excluded = UsbSelector { excluded: vec![SECOND.into()], ..Default::default() };
    assert_eq!(pick(&list, &excluded, ""), system_pick("hci0", FIRST));
}

#[test]
fn a_start_without_a_usable_adapter_says_why() {
    let any = UsbSelector::default();
    let refused = |key, id: &str| Some(Pick::Refused { key, instance_id: id.into() });
    let list = [with_way(FIRST, NO_ACCESS), with_way(SECOND, BLOCKED)];
    assert_eq!(pick(&list, &any, ""), refused("error.adapter_no_access", FIRST));
    assert_eq!(pick(&list, &any, SECOND), refused("error.adapter_blocked", SECOND));
    // Another one that works is used, as on other systems
    let list = [with_way(FIRST, NO_ACCESS), with_way(SECOND, Way::System("hci4".into()))];
    assert_eq!(pick(&list, &any, FIRST), system_pick("hci4", SECOND));
    // Held by a program: the open tells
    let mut held = with_way(SECOND, Way::Direct);
    held.device.probe = Some(Err("open failed (error 5)".into()));
    assert!(held.device.in_use());
    assert_eq!(pick(&[with_way(FIRST, NO_ACCESS), held], &any, ""), None);
    assert_eq!(pick(&[], &any, ""), None);
}

/// Every message is one the program has
#[test]
fn the_reasons_have_messages() {
    for w in [NO_ACCESS, NOT_SUPPORTED, IN_USE, MISSING, PERMISSION, BLOCKED] {
        let Way::Refused(key) = w else { unreachable!() };
        assert_ne!(crate::messages::translate("en", key, "none"), "none", "{key}");
    }
}

#[test]
fn a_shared_adapter_goes_through_the_systems_driver_first() {
    // A CSR dongle, which needs no firmware, and an Intel adapter
    const CSR: &str = r"USB\VID_0A12&PID_0001\1-2";
    const INTEL: &str = r"USB\VID_8087&PID_0032\1-3";
    let present = [adapter(CSR, 0x0A12, 0x0001), adapter(INTEL, 0x8087, 0x0032)];
    let os = |controllers: bool| {
        let both = vec![controller("hci0", Some(CSR), false), controller("hci1", Some(INTEL), false)];
        let os = FakeOs::default();
        os.set_adapters(FakeAdapters {
            usb: present.iter().map(|a| a.device.clone()).collect(),
            controllers: if controllers { both } else { vec![] },
            may_open: Some(true),
            ..Default::default()
        });
        os
    };
    let share = |named: &str, controllers, setting, helper| {
        let s = share_in(named, &present, &os(controllers), setting, helper)?;
        let how = match &s.pick {
            Pick::System(p) => format!("system {}", p.controller),
            Pick::Direct { .. } => "direct".to_owned(),
            Pick::Refused { key, .. } => (*key).to_owned(),
        };
        Some((s.adapter, how))
    };
    let is = |adapter: &str, how: &str| Some((adapter.to_owned(), how.to_owned()));
    let (auto, ready) = (WaySetting::Auto, Helper::Ready);
    // By its USB IDs, its instance ID and its controller's name
    for named in ["0a12:0001", CSR, "hci0"] {
        assert_eq!(share(named, true, auto, ready), is("hci0", "system hci0"), "{named}");
    }
    assert_eq!(share("8087:0032", true, auto, ready), is("hci1", "system hci1"));
    // Without the helper: directly, if the chip needs no firmware
    let missing = Helper::Missing;
    assert_eq!(share("0A12:0001", true, auto, missing), is(CSR, "direct"));
    assert_eq!(share("8087:0032", true, auto, missing), is("8087:0032", "error.adapter_helper_missing"));
    // The setting forces a way
    assert_eq!(share("0A12:0001", true, WaySetting::Direct, ready), is(CSR, "direct"));
    assert_eq!(share("8087:0032", true, WaySetting::Direct, ready), is("8087:0032", NEEDS_SYSTEM_DRIVER));
    assert_eq!(share("0A12:0001", true, WaySetting::System, missing), is("0A12:0001", "error.adapter_helper_missing"));
    assert_eq!(share("0A12:0001", false, WaySetting::System, ready), is("0A12:0001", "error.btstack_not_supported"));
    assert_eq!(share("8087:0032", false, auto, ready), is("8087:0032", NEEDS_SYSTEM_DRIVER));
    // Not there
    assert_eq!(share("1234:5678", true, auto, ready), None);
}

/// Automatic's own pick is told beside the way in force
#[test]
fn the_way_automatic_picks_is_known_whatever_is_chosen() {
    const INTEL: &str = r"USB\VID_8087&PID_0033\1-2";
    let a = adapter(INTEL, 0x8087, 0x0033);
    let os = FakeOs::default();
    os.set_adapters(FakeAdapters {
        usb: vec![a.device.clone()],
        controllers: vec![controller("hci0", Some(INTEL), false), controller("hci1", None, false)],
        may_open: Some(true),
        ..Default::default()
    });
    for setting in [WaySetting::Auto, WaySetting::Direct, WaySetting::System] {
        let joined = join_with(vec![a.clone()], &os, setting, Helper::Ready, &|_| true);
        assert_eq!(joined[0].auto_way, Some(Way::System("hci0".into())), "{setting:?}");
        let direct = setting == WaySetting::Direct;
        assert_eq!(joined[0].way == Some(Way::Direct), direct, "{setting:?}");
        // The one that is not on USB has one way
        assert_eq!((&joined[1].way, &joined[1].auto_way), (&Some(Way::System("hci1".into())), &joined[1].way));
        assert_eq!((direct_possible(&joined[0]), direct_possible(&joined[1])), (true, false));
    }
}

#[test]
fn a_microphone_the_systems_way_keeps_closed_leads_to_the_choice() {
    let failed = || Msg::new("status.headset_mic_adapter_failed");
    let on = |ids| SystemPick { controller: "hci0".into(), ids, instance_id: String::new() };
    let key = |msg, p: Option<&SystemPick>| microphone_message(msg, p).key;
    assert_eq!(key(failed(), Some(&on((0x8087, 0x0033)))), MIC_NEEDS_DIRECT);
    // Opened directly already, or no way to open it so
    assert_eq!(key(failed(), None), failed().key);
    assert_eq!(key(failed(), Some(&on((0, 0)))), failed().key);
    // The headphones' own failure stays theirs
    assert_eq!(key(Msg::new("status.headset_mic_failed"), Some(&on((0x8087, 0x0033)))), "status.headset_mic_failed");
}
