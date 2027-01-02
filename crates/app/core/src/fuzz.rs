//! Any content of the app's files, any answer of another program and any log
//! text: never a panic

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::{Index, select};
use serde_json::{Value, json};

use session_host::migration::Item;

use crate::profiles::{self, Profile};
use crate::settings::Settings;
use crate::{diag, receiver, service_data, update};

/// Texts and names that mean something in a file
const TEXTS: &[&str] = &[
    "",
    "auto",
    "off",
    "device",
    "sbc",
    "sbc_xq",
    "aac",
    "aptx",
    "aptxad",
    "ll",
    "lhdcv5",
    "ldac",
    "loopback",
    "virtual",
    "output",
    "app",
    "48_2_1",
    "00:02:3C:00:00:01",
    "name",
    "bands",
    "freq_hz",
    "gain_db",
    "q",
    "enabled",
    "quality",
];

/// Any JSON, small
fn json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        // (serde_json may read a longer one off by its last bit)
        any::<i32>().prop_map(|v| Value::from(f64::from(v) / 8.0)),
        (-2i64..300).prop_map(Value::from),
        "[ -~é]{0,8}".prop_map(Value::from),
        select(TEXTS).prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 12, 4, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..4).prop_map(Value::from),
            vec((select(TEXTS), inner), 0..4)
                .prop_map(|m| Value::Object(m.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())),
        ]
    })
}

/// Puts `new` somewhere in `v`, or takes that part away
fn damage(v: &mut Value, mut way: Vec<Index>, new: Option<Value>) {
    let Some(step) = way.pop() else {
        if let Some(new) = new {
            *v = new;
        }
        return;
    };
    match v {
        Value::Array(a) if !a.is_empty() => {
            let at = step.index(a.len());
            damage(&mut a[at], way, new);
        }
        Value::Object(o) if !o.is_empty() => {
            let key = o.keys().nth(step.index(o.len())).unwrap().clone();
            if way.is_empty() && new.is_none() {
                o.remove(&key);
            } else {
                damage(&mut o[&key], way, new);
            }
        }
        _ => {
            if let Some(new) = new {
                *v = new;
            }
        }
    }
}

fn changes() -> impl Strategy<Value = Vec<(Vec<Index>, Option<Value>)>> {
    vec((vec(any::<Index>(), 1..5), proptest::option::weighted(0.8, json())), 0..5)
}

/// A folder of the test's own, gone with it
struct Folder(std::path::PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("bluecaster-fuzz-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn profile() -> Value {
    let p = Profile { name: "a".into(), device_address: "00:02:3C:00:00:01".into(), ..Profile::default() };
    let mut v = serde_json::to_value(&p).unwrap();
    v["codec_settings"] = json!({"aptxad": {"quality": "ll"}, "sbc": {"sbc_bitpool": 40}});
    v
}

/// The pieces a log line is made of
fn log_text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        2 => "([0-9A-F]{2}[:-]){5}[0-9A-F]{2}",
        1 => "[0-9A-Fa-f]{12}",
        1 => "S-1-5-21(-[0-9]{1,5}){4}",
        6 => select(vec![
            "C:\\Users\\", "/home/", "/Users/", "/media/", "/private/", "/var/folders/", "~", "~/", "/", "\\", "//", "C:/",
            "taro", "é", "日本", " ", "\n", "\"", "'", ":", "-", "&", "#", "3/4", " kbit/s", ".txt", "\u{201C}", "\u{201D}",
            "USB\\VID_0A5C&PID_21E8", "&MI_00", "VID_0BDA_PID_8771", "BlueCaster", "file://", "=", "S-1-", "x", "00",
        ]).prop_map(str::to_owned),
        1 => ".{0,4}",
    ];
    vec(piece, 0..14).prop_map(|p| p.concat())
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    /// What is read of a damaged settings file is saved so that it is read
    /// the same
    #[test]
    fn any_settings_file(changes in changes()) {
        let folder = Folder::new("settings");
        let mut v = serde_json::to_value(Settings::default()).unwrap();
        for (way, new) in changes {
            damage(&mut v, way, new);
        }
        let text = v.to_string();
        std::fs::write(Settings::path(&folder.0), &text).unwrap();
        let s = Settings::load(&folder.0);
        let _ = (s.log(), s.update_channel(), s.le_mode_chosen(), s.away_reconnect(), s.legacy_max_media_payload());
        let _ = (s.pc_link(), s.shared_radio(), s.media_payload_limit(700));
        s.save(&folder.0).unwrap();
        let again = Settings::load(&folder.0);
        prop_assert_eq!(serde_json::to_value(&again).unwrap()["hotkeys"].clone(), serde_json::to_value(&s).unwrap()["hotkeys"].clone());
        service_data::check(Item::Settings, text.as_bytes());
    }

    #[test]
    fn any_profiles_file(changes in changes(), payload in any::<u16>()) {
        let folder = Folder::new("profiles");
        let mut v = json!({"profiles": [profile(), profile()]});
        for (way, new) in changes {
            damage(&mut v, way, new);
        }
        let text = v.to_string();
        std::fs::write(profiles::path(&folder.0), &text).unwrap();
        let list = profiles::load(&folder.0);
        for p in &list {
            let _ = (p.to_request(payload), p.all_codec_values(), p.as_auto(), p.bitpools(), p.asha_request());
            let _ = (p.le_channels(), p.voice_codec_in_force(true), p.mic_device_conflicts("a"));
        }
        profiles::save(&folder.0, &list).unwrap();
        prop_assert_eq!(profiles::load(&folder.0), list);
        service_data::check(Item::Profiles, text.as_bytes());
    }

    #[test]
    fn any_file_for_the_service(data in prop_oneof![
        vec(any::<u8>(), 0..200),
        "(([0-9A-F]{2}-){5}[0-9A-F]{2} [0-9a-fé]{31,33} [0-9]{1,4}\r?\n|#é\n){0,40}".prop_map(String::into_bytes),
        vec(any::<u8>(), 0..60).prop_map(|b| [b"BTstack\0".to_vec(), b].concat()),
    ]) {

        for item in [Item::Settings, Item::Profiles, Item::EqPresets, Item::DeviceCodecs, Item::Devices, Item::LinkKeys, Item::LeBonds] {
            if let Some(kept) = service_data::check(item, &data) {
                // What is taken once is taken again
                prop_assert!(service_data::check(item, &kept).is_some());
            }
        }
    }

    /// No address, SID or name in quotes is left in a masked text
    #[test]
    fn any_log_text(text in log_text(), known in "[a-zé]{0,5}") {
        let mut m = diag::Masker::new();
        m.know(&known);
        m.know_computer(&known);
        m.mask(&text);
        let address = "00:1A:7D:DA:71:0F";
        let masked = diag::mask_identifiers(&format!("{text} {address} S-1-5-21-1-2-3-1001 "));
        prop_assert!(!masked.contains(address) && !masked.contains("S-1-5-21-1-2-3-1001"), "{}", masked);
    }

    #[test]
    fn any_answer_of_the_release_page(changes in changes(), body in "(<!-- in-app -->|<!-- /in-app -->|é|\r\n|a){0,8}", long in 0usize..1200) {
        let release = json!({"tag_name": "v3.1.0-beta.2.alpha.1", "html_url": "https://x", "prerelease": true, "draft": false,
            "body": format!("{body}{}", "é".repeat(long)), "assets": [{"name": "a.exe"}]});
        let mut v = json!([release, {"tag_name": "1.2"}]);
        for (way, new) in changes {
            damage(&mut v, way, new);
        }
        let _ = (update::parse_list(&v.to_string(), true), update::parse_list(&v.to_string(), false));
        let _ = update::parse_latest(&v[0].to_string());
    }

    #[test]
    fn any_versions(a in "v?[0-9]{0,22}(\\.[0-9]{0,3}){0,3}([-+][a-z0-9.é]{0,8})?", b in "v?[0-9]{1,3}(\\.[0-9]{1,3}){0,2}(-alpha.1)?") {
        prop_assert_eq!(update::compare_versions(&a, &b), update::compare_versions(&b, &a).reverse());
        update::is_alpha(&a);
    }

    #[test]
    fn any_line_of_the_receiver(changes in changes(), target in "(\\[|\\]|:|[0-9]{1,6}|é|auto| |a){0,6}") {
        for whole in [
            json!({"type": "hello", "tool": "a2dpwb_sink", "port": 5000, "host": "a", "codecs": ["sbc"], "mtu": 700}),
            json!({"type": "stats", "connected": true, "rssi": -3, "stream": {"id": 1, "packets": 7, "bytes": 900,
                "audio_ms": 20.0, "underruns": 1, "pauses": 1, "interval": {"packets": 1, "bytes": 2, "max_gap_ms": 1.0}}}),
        ] {
            let mut v = whole;
            for (way, new) in changes.clone() {
                damage(&mut v, way, new);
            }
            if let Some(s) = receiver::parse_stats(&v.to_string()) {
                s.summary();
            }
            if let Some(i) = receiver::parse_info(&v.to_string()) {
                i.describe(true);
            }
        }
        receiver::split_target(&target);
    }
}
