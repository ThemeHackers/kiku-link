use ipc::{CodecScanMode, CodecVerdict};

use super::*;

fn adapter(instance: &str) -> ScanAdapter {
    ScanAdapter { vid: 0x0bda, pid: 0x8771, chip: "RTL8761BU".into(), instance_id: instance.into() }
}

#[test]
fn fingerprint_is_stable_and_order_independent() {
    let a = fingerprint(&["0x1844".into(), "0x184E".into()], &["48_4_2".into(), "16_2_2".into()], &["16_2_1".into()]);
    // Different order, different case, blank entries: same fingerprint
    let b = fingerprint(
        &["0x184e".into(), "".into(), "0x1844".into()],
        &["16_2_2".into(), "48_4_2".into()],
        &["16_2_1".into()],
    );
    assert_eq!(a, b);
    assert_eq!(a.len(), 16);
}

#[test]
fn fingerprint_changes_with_capabilities() {
    let base = fingerprint(&["0x1844".into()], &["48_4_2".into()], &[]);
    // A different service set, a different sink set, and a different source
    // set each give a different fingerprint
    assert_ne!(base, fingerprint(&["0x1850".into()], &["48_4_2".into()], &[]));
    assert_ne!(base, fingerprint(&["0x1844".into()], &["16_2_2".into()], &[]));
    assert_ne!(base, fingerprint(&["0x1844".into()], &["48_4_2".into()], &["16_2_1".into()]));
}

#[test]
fn merge_updates_in_place_on_same_adapter_and_fingerprint() {
    let mut dev = DeviceScans { identity: "AA:BB".into(), name: "Buds".into(), scans: Vec::new() };
    let mut first = declared_scan(adapter("usb1"), "fp1".into(), vec!["48_4_2".into()], vec![], &["sbc".into()]);
    first.timestamp_ms = 100;
    merge_scan(&mut dev, first);
    assert_eq!(dev.scans.len(), 1);

    // Same adapter + fingerprint, newer: replaces in place
    let mut again = declared_scan(adapter("usb1"), "fp1".into(), vec!["48_4_2".into(), "16_2_2".into()], vec![], &[]);
    again.timestamp_ms = 200;
    merge_scan(&mut dev, again);
    assert_eq!(dev.scans.len(), 1);
    assert_eq!(dev.scans[0].timestamp_ms, 200);
    assert_eq!(dev.scans[0].lc3.len(), 2);
}

#[test]
fn merge_adds_a_variant_for_a_different_adapter_or_fingerprint() {
    let mut dev = DeviceScans { identity: "AA:BB".into(), name: "Buds".into(), scans: Vec::new() };
    merge_scan(&mut dev, declared_scan(adapter("usb1"), "fp1".into(), vec![], vec![], &[]));
    // Different adapter
    merge_scan(&mut dev, declared_scan(adapter("usb2"), "fp1".into(), vec![], vec![], &[]));
    // Different fingerprint (device state changed)
    merge_scan(&mut dev, declared_scan(adapter("usb1"), "fp2".into(), vec![], vec![], &[]));
    assert_eq!(dev.scans.len(), 3);
}

#[test]
fn merge_preserves_earlier_verdicts_and_cells() {
    let mut dev = DeviceScans { identity: "AA:BB".into(), name: "Buds".into(), scans: Vec::new() };
    let mut first = declared_scan(adapter("usb1"), "fp1".into(), vec!["48_4_2".into()], vec![], &["sbc".into()]);
    // Manual/live results on the first scan.
    lc3_cell(&mut first, "48_4_2", false, false, None).verdict = CodecVerdict::Heard;
    classic_cell(&mut first, "sbc").verdict = CodecVerdict::Negotiated;
    merge_scan(&mut dev, first);

    // A later declared re-scan of the same (adapter, fingerprint) carries only
    // Declared cells; the earlier Heard/Negotiated must survive.
    let again = declared_scan(adapter("usb1"), "fp1".into(), vec!["48_4_2".into()], vec![], &["sbc".into()]);
    merge_scan(&mut dev, again);
    assert_eq!(dev.scans.len(), 1);
    let scan = &dev.scans[0];
    assert_eq!(scan.lc3.iter().find(|c| c.preset == "48_4_2").unwrap().verdict, CodecVerdict::Heard);
    assert_eq!(scan.classic.iter().find(|c| c.codec == "sbc").unwrap().verdict, CodecVerdict::Negotiated);
}

#[test]
fn merge_keeps_a_manual_label() {
    let mut dev = DeviceScans { identity: "AA:BB".into(), name: "Buds".into(), scans: Vec::new() };
    let mut labelled = declared_scan(adapter("usb1"), "fp1".into(), vec![], vec![], &[]);
    labelled.label = Some("LE Audio on".into());
    merge_scan(&mut dev, labelled);
    // A re-scan carries no label; the existing one is kept
    merge_scan(&mut dev, declared_scan(adapter("usb1"), "fp1".into(), vec!["48_4_2".into()], vec![], &[]));
    assert_eq!(dev.scans[0].label.as_deref(), Some("LE Audio on"));
}

#[test]
fn reset_device_drops_to_declared_or_untested() {
    let mut dev = DeviceScans { identity: "AA:BB".into(), name: "Buds".into(), scans: Vec::new() };
    let mut scan = declared_scan(adapter("usb1"), "fp1".into(), vec!["48_4_2".into()], vec![], &["sbc".into()]);
    // Raise cells above declared, and lay out an un-declared / mic variant.
    lc3_cell(&mut scan, "48_4_2", false, false, None).verdict = CodecVerdict::Heard;
    lc3_cell(&mut scan, "48_4_2", true, false, None).verdict = CodecVerdict::Negotiated;
    lc3_cell(&mut scan, "16_2_2", false, false, None).verdict = CodecVerdict::Unstable;
    classic_cell(&mut scan, "sbc").verdict = CodecVerdict::Negotiated;
    merge_scan(&mut dev, scan);

    reset_device(&mut dev);
    let scan = &dev.scans[0];
    // The advertised sink preset (mic/game off) drops to Declared.
    assert_eq!(
        scan.lc3.iter().find(|c| c.preset == "48_4_2" && !c.mic && !c.game).unwrap().verdict,
        CodecVerdict::Declared
    );
    // The mic variant is not an advertised sink cell -> Untested.
    assert_eq!(scan.lc3.iter().find(|c| c.preset == "48_4_2" && c.mic).unwrap().verdict, CodecVerdict::Untested);
    // A preset not in the declared sink list -> Untested.
    assert_eq!(scan.lc3.iter().find(|c| c.preset == "16_2_2").unwrap().verdict, CodecVerdict::Untested);
    // Classic cells drop to Declared.
    assert_eq!(scan.classic.iter().find(|c| c.codec == "sbc").unwrap().verdict, CodecVerdict::Declared);
}

#[test]
fn reset_targets_clears_only_the_listed_cells() {
    let mut dev = DeviceScans { identity: "AA:BB".into(), name: "Buds".into(), scans: Vec::new() };
    let mut scan =
        declared_scan(adapter("usb1"), "fp1".into(), vec!["48_4_2".into()], vec![], &["sbc".into(), "ldac".into()]);
    lc3_cell(&mut scan, "48_4_2", false, false, None).verdict = CodecVerdict::Heard;
    lc3_cell(&mut scan, "16_2_2", false, false, None).verdict = CodecVerdict::Negotiated;
    classic_cell(&mut scan, "sbc").verdict = CodecVerdict::Negotiated;
    classic_cell(&mut scan, "ldac").verdict = CodecVerdict::Failed;
    merge_scan(&mut dev, scan);

    // Reset only the two LC3 cells (one branch), leaving the classic cells.
    reset_targets(
        &mut dev,
        &[
            ipc::CodecTestTarget::Lc3 {
                preset: "48_4_2".into(),
                mic: false,
                game: false,
                mic_preset: None,
                audio_context: ipc::CodecAudioContext::Auto,
            },
            ipc::CodecTestTarget::Lc3 {
                preset: "16_2_2".into(),
                mic: false,
                game: false,
                mic_preset: None,
                audio_context: ipc::CodecAudioContext::Auto,
            },
        ],
    );
    let scan = &dev.scans[0];
    // 48_4_2 is advertised -> Declared; 16_2_2 is not -> Untested.
    assert_eq!(scan.lc3.iter().find(|c| c.preset == "48_4_2").unwrap().verdict, CodecVerdict::Declared);
    assert_eq!(scan.lc3.iter().find(|c| c.preset == "16_2_2").unwrap().verdict, CodecVerdict::Untested);
    // The classic cells were not in the target list: untouched.
    assert_eq!(scan.classic.iter().find(|c| c.codec == "sbc").unwrap().verdict, CodecVerdict::Negotiated);
    assert_eq!(scan.classic.iter().find(|c| c.codec == "ldac").unwrap().verdict, CodecVerdict::Failed);

    // Now reset only the ldac classic branch: sbc stays.
    reset_targets(&mut dev, &[ipc::CodecTestTarget::Classic { codec: "ldac".into() }]);
    let scan = &dev.scans[0];
    assert_eq!(scan.classic.iter().find(|c| c.codec == "ldac").unwrap().verdict, CodecVerdict::Declared);
    assert_eq!(scan.classic.iter().find(|c| c.codec == "sbc").unwrap().verdict, CodecVerdict::Negotiated);
}

#[test]
fn raise_only_climbs_the_ladder() {
    let mut v = CodecVerdict::Untested;
    raise(&mut v, CodecVerdict::Declared);
    assert_eq!(v, CodecVerdict::Declared);
    raise(&mut v, CodecVerdict::Negotiated);
    assert_eq!(v, CodecVerdict::Negotiated);
    // A weaker result never lowers it
    raise(&mut v, CodecVerdict::Failed);
    assert_eq!(v, CodecVerdict::Negotiated);
    raise(&mut v, CodecVerdict::Heard);
    assert_eq!(v, CodecVerdict::Heard);
}

#[test]
fn declared_mode_attempts_nothing() {
    let plan = matrix_plan(CodecScanMode::Declared, &["48_4_2".into(), "16_2_2".into()], true, true);
    assert!(plan.is_empty());
}

#[test]
fn full_mode_is_the_whole_matrix() {
    let presets = vec!["48_4_2".into(), "16_2_2".into()];
    // 2 presets × (mic off/on) × (game off/on) = 8
    let plan = matrix_plan(CodecScanMode::Full, &presets, true, true);
    assert_eq!(plan.len(), 8);
    // Without a source, the mic axis collapses; without game, the game axis
    let plan = matrix_plan(CodecScanMode::Full, &presets, false, false);
    assert_eq!(plan.len(), 2);
    assert!(plan.iter().all(|(_, mic, game, mic_preset)| !mic && !game && mic_preset.is_none()));
}

#[test]
fn quick_mode_samples_a_few_presets() {
    let presets: Vec<String> =
        ["48_6_2", "48_4_2", "48_2_2", "32_2_2", "24_2_2", "16_2_2"].into_iter().map(String::from).collect();
    // 3 representative presets (first, middle, last) × mic(off) × game(off)
    let plan = matrix_plan(CodecScanMode::Quick, &presets, false, false);
    assert_eq!(plan.len(), 3);
    let chosen: Vec<&str> = plan.iter().map(|(p, _, _, _)| p.as_str()).collect();
    assert_eq!(chosen, ["48_6_2", "48_2_2", "16_2_2"]);
}

#[test]
fn device_entry_inserts_and_updates_the_name() {
    let mut store = CodecTestStore::default();
    device_entry(&mut store, "aa:bb:cc", "First").scans.push(declared_scan(
        adapter("u"),
        "fp".into(),
        vec![],
        vec![],
        &[],
    ));
    assert!(store.devices.contains_key("AA:BB:CC"));
    // A later name wins; the key is unchanged
    device_entry(&mut store, "AA:BB:CC", "Renamed");
    assert_eq!(store.devices["AA:BB:CC"].name, "Renamed");
    assert_eq!(store.devices["AA:BB:CC"].scans.len(), 1);
}

#[test]
fn negotiate_plan_records_and_raises_cells() {
    let mut scan = declared_scan(adapter("u"), "fp".into(), vec!["48_4_2".into()], vec!["16_2_1".into()], &[]);
    let plan = cell_plans(CodecScanMode::Full, &["48_4_2".into()], true, false);
    // 1 preset × mic(off/on) × game(off) = 2 cells
    assert_eq!(plan.len(), 2);
    // A mock live attempt: the mic-off cell negotiates, the mic-on cell fails
    negotiate_plan(&mut scan, &plan, |c| if c.mic { CodecVerdict::Failed } else { CodecVerdict::Negotiated });
    let off = scan.lc3.iter().find(|c| c.preset == "48_4_2" && !c.mic && !c.game).unwrap();
    let on = scan.lc3.iter().find(|c| c.preset == "48_4_2" && c.mic && !c.game).unwrap();
    assert_eq!(off.verdict, CodecVerdict::Negotiated);
    assert_eq!(on.verdict, CodecVerdict::Failed);
}

#[test]
fn negotiate_classic_raises_each_codec() {
    let mut scan = declared_scan(adapter("u"), "fp".into(), vec![], vec![], &["sbc".into(), "ldac".into()]);
    negotiate_classic(&mut scan, &["sbc".into(), "ldac".into()], |codec| {
        if codec == "ldac" { CodecVerdict::Negotiated } else { CodecVerdict::Failed }
    });
    assert_eq!(classic_cell(&mut scan, "sbc").verdict, CodecVerdict::Failed);
    assert_eq!(classic_cell(&mut scan, "ldac").verdict, CodecVerdict::Negotiated);
}

#[test]
fn lay_out_plan_shows_the_grid_without_lowering() {
    let mut scan = declared_scan(adapter("u"), "fp".into(), vec!["48_4_2".into()], vec![], &[]);
    // The declared cell is Declared; laying out the plan must not lower it
    let plan = cell_plans(CodecScanMode::Full, &["48_4_2".into()], false, true);
    // 1 preset × mic(off) × game(off/on) = 2
    assert_eq!(plan.len(), 2);
    lay_out_plan(&mut scan, &plan);
    let declared = scan.lc3.iter().find(|c| !c.mic && !c.game).unwrap();
    assert_eq!(declared.verdict, CodecVerdict::Declared);
    // The game variant is newly laid out as Untested
    let game = scan.lc3.iter().find(|c| c.game).unwrap();
    assert_eq!(game.verdict, CodecVerdict::Untested);
}

#[test]
fn cells_are_found_or_inserted() {
    let mut scan = declared_scan(adapter("u"), "fp".into(), vec!["48_4_2".into()], vec![], &["sbc".into()]);
    // Existing declared cell is found, not duplicated
    raise(&mut lc3_cell(&mut scan, "48_4_2", false, false, None).verdict, CodecVerdict::Negotiated);
    assert_eq!(scan.lc3.len(), 1);
    assert_eq!(scan.lc3[0].verdict, CodecVerdict::Negotiated);
    // A new axis combination is inserted
    lc3_cell(&mut scan, "48_4_2", true, false, None);
    assert_eq!(scan.lc3.len(), 2);
    // A different microphone pairing of the same sink is a distinct cell
    lc3_cell(&mut scan, "48_4_2", true, false, Some("16_2_gs"));
    assert_eq!(scan.lc3.len(), 3);
    raise(&mut classic_cell(&mut scan, "sbc").verdict, CodecVerdict::Heard);
    assert_eq!(scan.classic.len(), 1);
    assert_eq!(scan.classic[0].verdict, CodecVerdict::Heard);
}

#[test]
fn a_re_scan_keeps_what_played_in_a_failed_preset_s_place() {
    let adapter = ScanAdapter { vid: 1, pid: 2, chip: String::new(), instance_id: String::new() };
    let scan = || declared_scan(adapter.clone(), "f".into(), vec!["48_4_1".into()], Vec::new(), &[]);
    let mut device = DeviceScans::default();
    let mut first = scan();
    let cell = lc3_cell(&mut first, "48_4_1", false, false, None);
    cell.verdict = CodecVerdict::Failed;
    cell.played = Some("32_2_2".into());
    merge_scan(&mut device, first);
    merge_scan(&mut device, scan());
    let cell = lc3_cell(&mut device.scans[0], "48_4_1", false, false, None);
    assert_eq!((cell.verdict, cell.played.as_deref()), (CodecVerdict::Failed, Some("32_2_2")));
}
