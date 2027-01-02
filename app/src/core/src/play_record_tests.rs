use super::*;

const ADDR: &str = "0A:00:00:00:00:03";
const DAY: i32 = 2_461_000;

fn key(codec: &str) -> Key {
    Key { device: ADDR.into(), codec: codec.into(), le_audio: false, adapter: "2357:0604".into() }
}

/// Test Buds play LDAC over the adapter in use, changed by `f`
fn snap(f: impl FnOnce(&mut serde_json::Value)) -> Snapshot {
    let mut s = serde_json::json!({
        "adapter": {"status": "ready", "adapters": [],
            "active": {"display_name": "", "vid": 0x2357, "pid": 0x0604, "vendor": "Realtek"}},
        "devices": [], "scanning": false,
        "stream": {"state": "streaming", "message": {"key": "status.connected", "args": []}, "profile": "P",
            "info": {"codec": "LDAC", "bitrate_kbps": 990, "sample_rate": 96000, "channels": 2,
                "source_sample_rate": 48000, "source_channels": 2, "source_bits": 32,
                "requested_codec": null, "requested_in_use": false}},
        "profiles": [{"name": "P", "device_address": "0a:00:00:00:00:03", "device_name": "Test Buds",
            "codec": "ldac", "quality": "hq", "abr": false, "codec_fallback": true, "sample_rate": 0,
            "bit_depth": 0, "capture_mode": "loopback", "audio_device_id": "", "audio_device_name": "",
            "auto_switch_device": true, "app_exe": "", "app_name": "", "volume_sync": "auto",
            "volume_device_id": "", "volume_device_name": "", "max_media_payload": 0}],
        "active_profile": "P",
        "settings": {"language": "en", "theme": "light", "start_with_windows": false, "start_minimized": false,
            "minimize_to_tray": true, "check_updates_on_startup": false, "include_prereleases": false,
            "media_keys": false, "developer_mode": false, "bt_chip_pid": 0, "bt_chip_fw_stem": "",
            "afh": "auto", "remote_sink": "auto"},
        "update": {"checking": false, "current_version": "3.2.0"},
        "config_dir": ""
    });
    f(&mut s);
    serde_json::from_value(s).unwrap()
}

#[test]
fn only_ordinary_playing_counts() {
    use serde_json::json;
    assert_eq!(now(&snap(|_| {})), Now::Plays { key: key("LDAC"), name: "Test Buds".into() });
    // The test tone, and an application that does not run
    let source = |kind: &str, waiting: bool| json!({"kind": kind, "name": "", "waiting": waiting});
    assert_eq!(now(&snap(|s| s["stream"]["info"]["source"] = source("tone", false))), Now::Other);
    assert_eq!(now(&snap(|s| s["stream"]["info"]["source"] = source("app", true))), Now::Other);
    // An Auracast broadcast
    assert_eq!(now(&snap(|s| s["stream"]["broadcast"] = json!("Room"))), Now::Other);
    // Overrides count in developer mode only
    let overrides = |s: &mut serde_json::Value| s["settings"]["dev_overrides"] = json!({"rtp_marker": true});
    assert!(matches!(now(&snap(overrides)), Now::Plays { .. }));
    let forced = |s: &mut serde_json::Value| {
        overrides(s);
        s["settings"]["developer_mode"] = json!(true);
    };
    assert_eq!(now(&snap(forced)), Now::Other);
    // No adapter known
    assert_eq!(now(&snap(|s| s["adapter"]["active"] = json!(null))), Now::Other);
    // The states
    assert_eq!(now(&snap(|s| s["stream"]["state"] = json!("idle"))), Now::Idle);
    let lost = |s: &mut serde_json::Value| {
        s["stream"]["state"] = json!("reconnecting");
        s["stream"]["message"]["key"] = json!("status.connection_lost");
    };
    assert_eq!(now(&snap(lost)), Now::Lost);
    // Turned off in Settings
    assert_eq!(now(&snap(|s| s["settings"]["ask_device_report"] = json!(false))), Now::Off);
}

/// An adapter that is no USB device goes by its place: two of them are two
/// combinations
#[test]
fn adapters_that_are_no_usb_devices_count_apart() {
    use serde_json::json;
    let plays = |instance: serde_json::Value| {
        let s = snap(|s| {
            (s["adapter"]["active"]["vid"], s["adapter"]["active"]["pid"]) = (json!(0), json!(0));
            s["adapter"]["active_instance"] = instance;
        });
        match now(&s) {
            Now::Plays { key, .. } => Some(key.adapter),
            _ => None,
        }
    };
    assert_eq!(plays(json!(r"HCI\serial0-0")).as_deref(), Some(r"HCI\SERIAL0-0"));
    assert_eq!(plays(json!(r"HCI\0000:00:14.7")).as_deref(), Some(r"HCI\0000:00:14.7"));
    assert_eq!(plays(json!(null)), None);
    // A USB adapter by its model, wherever it is plugged in
    let usb = snap(|s| s["adapter"]["active_instance"] = json!(r"USB\VID_2357&PID_0604\1-4"));
    assert_eq!(now(&usb), Now::Plays { key: key("LDAC"), name: "Test Buds".into() });
}

/// What versions before kept for all adapters that are no USB devices: the
/// playing goes, an answer stays
#[test]
fn a_record_of_adapters_that_cannot_be_told_apart_is_dropped() {
    let dir = temp_dir("no-model");
    let entry = |codec: &str, adapter: &str, answered| Entry {
        key: Key { adapter: adapter.into(), ..key(codec) },
        secs: PROVEN_SECS,
        first_day: DAY - 1,
        last_day: DAY,
        answered,
    };
    let kept = [entry("LDAC", "2357:0604", None), entry("AAC", NO_MODEL, Some(DAY))];
    let entries = [&kept[..], &[entry("LDAC", NO_MODEL, None)]].concat();
    let file = paths::play_record_file(&dir);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, serde_json::to_string(&Saved { entries }).unwrap()).unwrap();
    assert_eq!(PlayRecord::load(&dir).saved.entries, kept);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A fresh folder of its own under the system's temp folder
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bluecaster-play-record-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A record fed second by second
struct Run {
    record: PlayRecord,
    packets: u64,
    lost: u64,
    day: i32,
}

impl Run {
    fn new(name: &str) -> Run {
        Run { record: PlayRecord::load(&temp_dir(name)), packets: 0, lost: 0, day: DAY }
    }

    fn step(&mut self, now: Now, slept: bool) -> Option<WorksReport> {
        self.record.second(Second {
            now,
            packets: self.packets,
            lost: self.lost,
            day: self.day,
            slept,
            devices: vec![ADDR.into()],
        })
    }

    fn play(&mut self, codec: &str, secs: u32) -> Option<WorksReport> {
        let mut last = None;
        for _ in 0..secs {
            self.packets += 100;
            last = self.step(Now::Plays { key: key(codec), name: "Test Buds".into() }, false);
        }
        last
    }

    fn secs(&self, codec: &str) -> u32 {
        self.record.saved.entries.iter().find(|e| e.key == key(codec)).map_or(0, |e| e.secs)
    }

    /// Proven over two days
    fn prove(&mut self, codec: &str) -> Option<WorksReport> {
        self.play(codec, 60);
        self.step(Now::Idle, false);
        self.day += 1;
        self.play(codec, PROVEN_SECS)
    }
}

#[test]
fn asks_after_enough_playing_on_two_days() {
    let mut r = Run::new("two-days");
    // Long enough, but all on one day
    assert_eq!(r.play("LDAC", 2 * PROVEN_SECS), None);
    r.step(Now::Idle, false);
    r.day += 1;
    let ask = r.play("LDAC", 2).expect("another day");
    assert_eq!((ask.device.as_str(), ask.codecs.len(), ask.codecs[0].codec.as_str()), ("Test Buds", 1, "LDAC"));
    assert!(ask.codecs[0].minutes >= 30);
    // Only while they play
    assert_eq!(r.step(Now::Idle, false), None);
    // Two days, but not long enough
    let mut r = Run::new("too-short");
    r.play("LDAC", 60);
    r.day += 1;
    assert_eq!(r.play("LDAC", 60), None);
}

#[test]
fn an_answer_holds_for_good_and_silences_the_same_headphones_for_a_month() {
    let mut r = Run::new("answer");
    assert!(r.prove("LDAC").is_some());
    r.record.answered(r.day);
    assert_eq!(r.play("LDAC", 10), None);
    // Another codec: proven, but asked too soon
    assert_eq!(r.prove("AAC"), None);
    r.day += ASK_AGAIN_DAYS;
    let ask = r.play("AAC", 1).expect("a month later");
    // LDAC was answered: not in it
    assert_eq!(ask.codecs.iter().map(|c| c.codec.as_str()).collect::<Vec<_>>(), ["AAC"]);
    assert_eq!(r.play("LDAC", 2), None);
}

#[test]
fn an_answer_without_a_question_changes_nothing() {
    let mut r = Run::new("no-question");
    r.play("LDAC", 60);
    r.record.answered(r.day);
    assert_eq!(r.record.saved.entries[0].answered, None);
}

#[test]
fn other_headphones_are_asked_about_at_once() {
    let mut r = Run::new("other-headphones");
    r.prove("LDAC");
    r.record.answered(r.day);
    let other = Key { device: "0A:00:00:00:00:04".into(), ..key("LDAC") };
    let proven = Entry { key: other.clone(), secs: PROVEN_SECS, first_day: r.day - 1, last_day: r.day, answered: None };
    r.record.saved.entries.push(proven);
    assert!(r.step(Now::Plays { key: other, name: "Other Buds".into() }, false).is_some());
}

#[test]
fn turned_off_nothing_is_asked_or_recorded() {
    let mut r = Run::new("off");
    r.prove("AAC");
    r.record.answered(r.day);
    r.play("LDAC", 100);
    assert_eq!(r.step(Now::Off, false), None);
    // The answer stays, for when it is turned on again
    let left: Vec<_> = r.record.saved.entries.iter().map(|e| e.key.codec.as_str()).collect();
    assert_eq!(left, ["AAC"]);
}

#[test]
fn the_other_proven_codecs_come_along() {
    let mut r = Run::new("others");
    r.prove("AAC");
    r.step(Now::Idle, false);
    let ask = r.prove("LDAC").expect("both proven");
    assert_eq!(ask.codecs.iter().map(|c| c.codec.as_str()).collect::<Vec<_>>(), ["LDAC", "AAC"]);
}

#[test]
fn lost_packets_start_it_over() {
    let mut r = Run::new("lost");
    r.play("LDAC", 100);
    // A few are no trouble
    r.lost += LOST_MAX;
    r.play("LDAC", 20);
    assert!(r.secs("LDAC") > 100);
    r.lost += LOST_MAX + 1;
    r.play("LDAC", 1);
    assert_eq!(r.secs("LDAC"), 0);
}

#[test]
fn a_dropout_starts_it_over_but_headphones_turned_off_do_not() {
    let mut r = Run::new("dropout");
    r.play("LDAC", 100);
    let before = r.secs("LDAC");
    // Away for longer than a dropout
    r.step(Now::Lost, false);
    for _ in 0..DROPOUT_SECS + 1 {
        r.step(Now::Between, false);
    }
    r.play("LDAC", 1);
    assert_eq!(r.secs("LDAC"), before);
    // Lost as the PC went to sleep, back after it woke
    r.step(Now::Lost, false);
    r.step(Now::Between, true);
    r.play("LDAC", 1);
    assert_eq!(r.secs("LDAC"), before);
    // Connected again by the user, a codec change
    r.step(Now::Between, false);
    r.play("LDAC", 1);
    assert_eq!(r.secs("LDAC"), before);
    // A dropout
    r.step(Now::Lost, false);
    r.step(Now::Between, false);
    r.play("LDAC", 1);
    assert_eq!(r.secs("LDAC"), 0);
}

#[test]
fn seconds_without_packets_do_not_count() {
    let mut r = Run::new("silent");
    r.play("LDAC", 10);
    let before = r.secs("LDAC");
    for _ in 0..10 {
        r.step(Now::Plays { key: key("LDAC"), name: "Test Buds".into() }, false);
    }
    assert_eq!(r.secs("LDAC"), before);
}

#[test]
fn the_record_survives_a_restart_and_forgets_removed_devices() {
    let dir = temp_dir("restart");
    let mut r = Run { record: PlayRecord::load(&dir), packets: 0, lost: 0, day: DAY };
    r.prove("LDAC");
    r.record.answered(r.day);
    let again = PlayRecord::load(&dir);
    assert_eq!(again.saved.entries, r.record.saved.entries);
    assert_eq!(again.saved.entries[0].answered, Some(r.day));
    // The device is no longer saved: gone at the next save
    let mut second = |packets| {
        r.record.second(Second {
            now: Now::Plays { key: Key { device: "0A:00:00:00:00:04".into(), ..key("AAC") }, name: String::new() },
            packets,
            lost: 0,
            day: DAY,
            slept: false,
            devices: vec!["0A:00:00:00:00:04".into()],
        })
    };
    for i in 0..u64::from(SAVE_SECS) + 1 {
        second(1_000_000 + i);
    }
    assert!(PlayRecord::load(&dir).saved.entries.iter().all(|e| e.key.device != ADDR));
    // Not readable: empty
    std::fs::write(paths::play_record_file(&dir), "{not json").unwrap();
    assert!(PlayRecord::load(&dir).saved.entries.is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}
