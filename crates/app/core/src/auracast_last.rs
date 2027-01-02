//! The last broadcast started (stream.start_broadcast's parameters), kept
//! across restarts so that the Auracast form shows it again.
//!
//! Two files: `auracast_last.json` holds the parameters without the
//! Broadcast_Code, and `pairing\auracast_code.bin` holds the code alone,
//! encrypted for the Windows user ([`os_api::secrets`]) as the link keys
//! are. A broadcast is usually started again with the same code (the
//! receivers that are not told by the assistant have it typed in), so it is
//! kept, but not as plain text and never in a diagnostic bundle.
//!
//! Beside the parameters, `auracast_last.json` keeps the source device's
//! stable ID (`stable_device_ids`, as a profile's), so that the broadcast
//! finds the device again after a driver update ([`Last::follow`]). Older
//! versions ignore that key. Keys of later versions are kept.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use ipc::Method;
use serde_json::{Map, Value};

use crate::paths;
use crate::profiles::{Followed, Output, follow_devices};

const STABLE_IDS: &str = "stable_device_ids";

/// The last broadcast started
#[derive(Debug, Clone, PartialEq)]
pub struct Last {
    /// stream.start_broadcast
    pub start: Method,
    /// The stable ID of the source's device, by its endpoint ID
    pub stable_device_ids: BTreeMap<String, String>,
    /// The file as it was read, for the keys this version does not know
    file: Map<String, Value>,
}

/// Where a broadcast's source device is listed
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceSide {
    Output,
    Input,
}

impl Last {
    pub fn new(start: Method) -> Last {
        Last { start, stable_device_ids: BTreeMap::new(), file: Map::new() }
    }

    /// The device the broadcast's source names: its side and endpoint ID;
    /// None for a source without one (System Loopback, the test tone, ...)
    pub fn device(&self) -> Option<(SourceSide, &str)> {
        let Method::StreamStartBroadcast { source, source_id: Some(id), .. } = &self.start else { return None };
        let side = match source.trim().to_ascii_lowercase().as_str() {
            "output" | "virtual" => SourceSide::Output,
            "input" => SourceSide::Input,
            _ => return None,
        };
        (!id.is_empty()).then_some((side, id.as_str()))
    }

    /// The source's device followed over a driver update, as the profiles'
    /// are ([`follow_devices`]). `devices`: every active one of the source's
    /// side ([`Last::device`]).
    pub fn follow(&mut self, devices: &[Output]) -> Followed {
        let has_device = self.device().is_some();
        let named = match &mut self.start {
            Method::StreamStartBroadcast { source_id: Some(id), source_name, .. } if has_device => {
                Some((id, source_name.as_mut()))
            }
            _ => None,
        };
        follow_devices(named, &mut self.stable_device_ids, devices)
    }
}

/// The last broadcast kept in `config`, with its Broadcast_Code when one
/// is kept and can be decrypted; None when there is none (or it is not a
/// stream.start_broadcast)
pub fn load(config: &Path) -> Option<Last> {
    let text = std::fs::read_to_string(paths::auracast_last_file(config)).ok()?;
    let not_read = |e: &serde_json::Error| tracing::warn!("Auracast: last broadcast not read ({e})");
    let file = serde_json::from_str::<Map<String, Value>>(&text).inspect_err(not_read).ok()?;
    let mut start = serde_json::from_value::<Method>(Value::Object(file.clone()))
        .inspect_err(not_read)
        .ok()
        .filter(|m| matches!(m, Method::StreamStartBroadcast { .. }))?;
    if let Method::StreamStartBroadcast { code, .. } = &mut start {
        *code = crate::os_hooks::os()
            .read_secret(&paths::auracast_code_file(config))
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .filter(|c| !c.is_empty());
    }
    let stable = file.get(STABLE_IDS).cloned().and_then(|v| serde_json::from_value(v).ok());
    Some(Last { start, stable_device_ids: stable.unwrap_or_default(), file })
}

/// Keeps `last` in `config`: its parameters as JSON, its Broadcast_Code
/// encrypted in a file of its own (removed when it has none)
pub fn save(config: &Path, last: &Last) -> io::Result<()> {
    let mut plain = last.start.clone();
    let code = match &mut plain {
        Method::StreamStartBroadcast { code, .. } => code.take().filter(|c| !c.is_empty()),
        _ => None,
    };
    let mut file = last.file.clone();
    if let Value::Object(known) = serde_json::to_value(&plain).map_err(io::Error::other)? {
        for (key, value) in known {
            match (file.get_mut(&key), value) {
                // The parameters: those of later versions stay
                (Some(Value::Object(old)), Value::Object(new)) => old.extend(new),
                (_, value) => {
                    file.insert(key, value);
                }
            }
        }
    }
    if last.stable_device_ids.is_empty() {
        file.remove(STABLE_IDS);
    } else {
        file.insert(STABLE_IDS.into(), serde_json::to_value(&last.stable_device_ids).map_err(io::Error::other)?);
    }
    let text = serde_json::to_string_pretty(&file).map_err(io::Error::other)?;
    std::fs::write(paths::auracast_last_file(config), text)?;
    let code_file = paths::auracast_code_file(config);
    match code {
        Some(code) => crate::os_hooks::os().write_secret(&code_file, code.as_bytes()),
        None => match std::fs::remove_file(&code_file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(code: Option<&str>) -> Method {
        Method::StreamStartBroadcast {
            name: "Room".into(),
            code: code.map(str::to_string),
            quality: "hq".into(),
            rear_quality: None,
            latency: None,
            mono: None,
            split: None,
            layout: Some("single_2_1".into()),
            source: "tone".into(),
            source_id: None,
            source_name: None,
            volume: None,
            follow_volume: Some(false),
            receivers: None,
            leave_receivers: None,
        }
    }

    fn started(dir: &Path) -> Option<Method> {
        load(dir).map(|l| l.start)
    }

    #[test]
    fn the_code_comes_back_but_is_not_in_a_file_as_plain_text() {
        let dir = std::env::temp_dir().join(format!("bc-auracast-last-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load(&dir), None);
        let with_code = Last::new(start(Some("secret-code-12")));
        save(&dir, &with_code).unwrap();
        // Neither file shows the code
        let json = std::fs::read_to_string(paths::auracast_last_file(&dir)).unwrap();
        assert!(!json.contains("secret-code-12"), "{json}");
        let blob = std::fs::read(paths::auracast_code_file(&dir)).unwrap();
        assert!(os_api::secrets::is_encrypted(&blob));
        assert!(!String::from_utf8_lossy(&blob).contains("secret-code-12"));
        // And it is restored with the rest
        assert_eq!(started(&dir), Some(with_code.start));
        // An open broadcast next: the code kept goes
        save(&dir, &Last::new(start(None))).unwrap();
        assert!(!paths::auracast_code_file(&dir).exists());
        assert_eq!(started(&dir), Some(start(None)));
        // The code's file lost or unreadable: the rest still comes back
        save(&dir, &Last::new(start(Some("secret-code-12")))).unwrap();
        std::fs::remove_file(paths::auracast_code_file(&dir)).unwrap();
        assert_eq!(started(&dir), Some(start(None)));
        // Another method is not a last broadcast
        std::fs::write(paths::auracast_last_file(&dir), r#"{"method":"stream.stop"}"#).unwrap();
        assert_eq!(load(&dir), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A folder with the last broadcast of `source` on "{old}" as an older
    /// version saved it
    fn saved_before(name: &str, source: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("bc-auracast-follow-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut old = start(None);
        if let Method::StreamStartBroadcast { source: s, source_id, source_name, .. } = &mut old {
            (*s, *source_id, *source_name) = (source.into(), Some("{old}".into()), Some("Cable".into()));
        }
        std::fs::write(paths::auracast_last_file(&dir), serde_json::to_string(&old).unwrap()).unwrap();
        dir
    }

    fn device(id: &str, name: &str, stable_id: Option<&str>) -> Output {
        Output { id: id.into(), name: name.into(), stable_id: stable_id.map(Into::into) }
    }

    fn source_of(last: &Last) -> (Option<&str>, Option<&str>) {
        match &last.start {
            Method::StreamStartBroadcast { source_id, source_name, .. } => {
                (source_id.as_deref(), source_name.as_deref())
            }
            m => panic!("{m:?}"),
        }
    }

    #[test]
    fn the_source_follows_its_device_to_a_new_id() {
        for (source, side) in
            [("output", SourceSide::Output), ("virtual", SourceSide::Output), ("input", SourceSide::Input)]
        {
            let dir = saved_before(source, source);
            let mut last = load(&dir).unwrap();
            assert_eq!(last.device(), Some((side, "{old}")));
            assert!(last.stable_device_ids.is_empty());
            let before = [device("{old}", "Cable", Some("s1")), device("{b}", "Other", Some("s2"))];
            assert_eq!(last.follow(&before), Followed { moved: 0, changed: 1 });
            assert_eq!(last.follow(&before), Followed::default());
            save(&dir, &last).unwrap();
            // An older version reads the file as before
            let text = std::fs::read_to_string(paths::auracast_last_file(&dir)).unwrap();
            assert_eq!(serde_json::from_str::<Method>(&text).unwrap(), last.start);
            let mut last = load(&dir).unwrap();
            let after = [device("{b}", "Other", Some("s2")), device("{new}", "Cable 2", Some("s1"))];
            assert_eq!(last.follow(&after), Followed { moved: 1, changed: 1 });
            assert_eq!(source_of(&last), (Some("{new}"), Some("Cable 2")));
            save(&dir, &last).unwrap();
            assert_eq!(load(&dir).unwrap().stable_device_ids, BTreeMap::from([("{new}".into(), "s1".into())]));
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn a_source_is_not_guessed() {
        let dir = saved_before("no-guess", "output");
        // No stable ID was kept: nothing to find the device by
        let mut last = load(&dir).unwrap();
        assert_eq!(last.follow(&[device("{new}", "Cable", Some("s1"))]), Followed::default());
        last.follow(&[device("{old}", "Cable", Some("s1"))]);
        let kept = last.clone();
        // Two with it, none with it, none listed, an ID that is still there
        for devices in [
            &[device("{x}", "Cable", Some("s1")), device("{y}", "Cable", Some("s1"))][..],
            &[device("{x}", "Cable", None)],
            &[],
            &[device("{x}", "Cable", Some("s1")), device("{old}", "Cable", None)],
        ] {
            assert_eq!(last.follow(devices), Followed::default());
            assert_eq!(last, kept);
        }
        // A source without a device
        let mut tone = Last::new(start(None));
        assert_eq!(tone.device(), None);
        assert_eq!(tone.follow(&[device("{x}", "Cable", Some("s1"))]), Followed::default());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn keys_of_later_versions_stay() {
        let dir = saved_before("later", "output");
        let file = paths::auracast_last_file(&dir);
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        v["later"] = 1.into();
        v["params"]["later_param"] = "x".into();
        // Never written so: it must not stay as plain text either
        v["params"]["code"] = "secret-code-12".into();
        std::fs::write(&file, v.to_string()).unwrap();
        let mut last = load(&dir).unwrap();
        last.follow(&[device("{old}", "Cable", Some("s1"))]);
        save(&dir, &last).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("secret-code-12"), "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!((&v["later"], &v["params"]["later_param"]), (&1.into(), &"x".into()));
        assert_eq!(v[STABLE_IDS]["{old}"], "s1");
        std::fs::remove_dir_all(&dir).ok();
    }
}
