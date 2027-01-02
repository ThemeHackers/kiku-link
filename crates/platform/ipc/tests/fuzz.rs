//! Any bytes a client may send: a message is read or refused, and one that
//! was read is written so that it is read the same

use ipc::{ClientMessage, FrameReader, MAX_FRAME, Method, ServerMessage};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::{Index, select};
use serde_json::{Value, json};

/// Texts and names that mean something in a message
const TEXTS: &[&str] = &[
    "",
    "auto",
    "off",
    "on",
    "sbc",
    "ldac",
    "00:02:3C:00:00:01",
    "name",
    "id",
    "address",
    "enabled",
    "bands",
    "profile",
    "mode",
    "value",
    "text",
    "kind",
    "freq_hz",
    "gain_db",
    "q",
    "type",
    "params",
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

/// The names of the requests, from the protocol's source
fn methods() -> Vec<String> {
    let source = include_str!("../src/protocol.rs");
    let names = source.lines().filter_map(|l| l.trim().strip_prefix("#[serde(rename = \"")?.strip_suffix("\")]"));
    names.filter(|n| n.contains('.')).map(str::to_owned).collect()
}

/// The names of the requests' parameters
fn parameters() -> Vec<String> {
    let source = include_str!("../src/protocol.rs");
    let fields = source.lines().filter_map(|l| l.strip_prefix("        ")?.split_once(": ").map(|(name, _)| name));
    let mut names: Vec<String> = fields
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
        .map(str::to_owned)
        .collect();
    names.sort();
    names.dedup();
    names
}

fn request() -> impl Strategy<Value = Value> {
    (select(methods()), vec((select(parameters()), json()), 0..6), any::<u64>()).prop_map(|(method, params, id)| {
        let params: serde_json::Map<String, Value> = params.into_iter().collect();
        json!({"type": "request", "id": id, "method": method, "params": params})
    })
}

fn whole() -> Vec<Value> {
    let bands = json!([{"freq_hz": 100, "gain_db": 3.5, "q": 1.0}]);
    vec![
        json!({"type": "hello", "protocol": 1, "client": "x/3.0.0"}),
        json!({"type": "request", "id": 7, "method": "stream.start", "params": {"profile": "WH"}}),
        json!({"type": "request", "id": 7, "method": "hotkey.press", "params": {"action": "mic_mute"}}),
        json!({"type": "request", "id": 7, "method": "media_eq.preset_save", "params": {"name": "a", "bands": bands}}),
        json!({"type": "response", "id": 7, "result": {"a": [1, 2]}}),
        json!({"type": "event", "event": "profiles", "data": {"profiles": [{"name": "a", "device_address": "b"}]}}),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_message(message in prop_oneof![request(), select(whole())], changes in changes()) {
        let mut v = message;
        for (way, new) in changes {
            damage(&mut v, way, new);
        }
        let text = serde_json::to_string(&v).unwrap();
        if let Ok(m) = serde_json::from_str::<ClientMessage>(&text) {
            let again = serde_json::from_str::<ClientMessage>(&serde_json::to_string(&m).unwrap()).unwrap();
            prop_assert_eq!(again, m);
        }
        if let Ok(m) = serde_json::from_str::<Method>(&text) {
            let again = serde_json::from_str::<Method>(&serde_json::to_string(&m).unwrap()).unwrap();
            prop_assert_eq!(again, m);
        }
        if let Ok(m) = serde_json::from_str::<ServerMessage>(&text) {
            let again = serde_json::from_str::<ServerMessage>(&serde_json::to_string(&m).unwrap()).unwrap();
            prop_assert_eq!(again, m);
        }
    }

    /// Frames in any parts, some of them lying about their length
    #[test]
    fn any_frames(
        frames in vec((proptest::option::weighted(0.1, any::<u32>()), prop_oneof![
            select(whole()).prop_map(|v| v.to_string().into_bytes()),
            vec(any::<u8>(), 0..40),
        ]), 0..5),
        room in 1usize..64,
    ) {
        let mut bytes = Vec::new();
        for (told, body) in &frames {
            bytes.extend(told.unwrap_or(body.len() as u32).to_le_bytes());
            bytes.extend(body);
        }
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let read = runtime.block_on(async {
            let (mut a, b) = tokio::io::duplex(room);
            let write = async move {
                use tokio::io::AsyncWriteExt;
                // The reader may have gone at a bad frame
                let _ = a.write_all(&bytes).await;
            };
            let read = async move {
                let mut r = FrameReader::new(b);
                let mut n = 0;
                loop {
                    match r.read::<Value>().await {
                        Ok(Some(_)) | Err(ipc::FrameError::Json(_)) => n += 1,
                        Ok(None) | Err(_) => return n,
                    }
                }
            };
            tokio::join!(write, read).1
        });
        if frames.iter().all(|(told, _)| told.is_none()) {
            prop_assert_eq!(read, frames.len());
        } else if frames.iter().all(|(told, _)| told.is_some_and(|n| n as usize > MAX_FRAME)) {
            prop_assert_eq!(read, 0);
        }
    }

    #[test]
    fn any_versions(texts in proptest::array::uniform3("v?[0-9]{0,22}(\\.[0-9]{1,3}){0,3}(-(alpha|beta|[0-9]{1,22}|é)?(\\.[0-9a-z]{0,3}){0,3})?(\\+x)?")) {
        use ipc::service_state::{client_version, compare_versions};
        let [a, b, c] = &texts;
        client_version(a);
        let less = |x: &str, y: &str| compare_versions(x, y).map(|o| o.is_lt());
        prop_assert_eq!(compare_versions(a, b), compare_versions(b, a).map(std::cmp::Ordering::reverse));
        if less(a, b) == Some(true) && less(b, c) == Some(true) {
            prop_assert_eq!(less(a, c), Some(true));
        }
    }
}
