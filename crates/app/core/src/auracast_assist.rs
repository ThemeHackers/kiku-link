//! The devices an Auracast assistant can tell: the saved ones, from the
//! core's records ([`candidates`]). The assistant itself is the `auracast`
//! crate's ([`auracast::assistant`]), used at its old path here.

pub use auracast::assistant::*;

/// A saved LE Audio device an assistant can tell
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub address: String,
    pub name: String,
    /// BASS among the GATT services kept at its last connection; None:
    /// none kept (never connected)
    pub bass: Option<bool>,
}

/// The saved LE Audio devices (le_audio_devices.txt), and the classic ones
/// whose LE side has BASS without LE Audio streaming (an Auracast receiver
/// only, [`crate::le_gatt_check::Outcome::BroadcastSink`]), each with
/// whether it has BASS as far as known: those with first, then not known,
/// then without; by name within each
pub fn candidates(config_dir: &std::path::Path) -> Vec<Candidate> {
    let cache = crate::paths::pairing_dir(config_dir).join(bt_store::le_gatt_cache::FILE_NAME);
    const BASS: &str = "0000184f-0000-1000-8000-00805f9b34fb";
    let mut list: Vec<Candidate> = crate::devices::load_le(config_dir)
        .into_iter()
        .map(|d| {
            let bass = bt_store::le_gatt_cache::service_uuids(&cache, &d.address).map(|u| u.iter().any(|s| s == BASS));
            Candidate { address: d.address, name: d.name, bass }
        })
        .collect();
    let codecs = crate::devices::load_codecs(config_dir);
    for d in crate::devices::load(config_dir) {
        // BASS as the codec record tells it, or among the GATT services kept
        // at its last LE connection (a BASS-only speaker such as the
        // Avantree Harmony has only the latter)
        let sink = codecs.get(&d.address.to_uppercase()).and_then(|k| k.le_gatt).and_then(|r| r.bass) == Some(true)
            || bt_store::le_gatt_cache::service_uuids(&cache, &d.address).is_some_and(|u| u.iter().any(|s| s == BASS));
        if sink && !list.iter().any(|c| c.address.eq_ignore_ascii_case(&d.address)) {
            list.push(Candidate { address: d.address, name: d.name, bass: Some(true) });
        }
    }
    let rank = |b: Option<bool>| match b {
        Some(true) => 0,
        None => 1,
        Some(false) => 2,
    };
    list.sort_by(|a, b| {
        rank(a.bass).cmp(&rank(b.bass)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_classic_device_with_bass_only_is_a_candidate() {
        let dir = std::env::temp_dir().join(format!("bluecaster-bass-sink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::devices::save(&dir, "00:11:22:33:44:01", "Speaker").unwrap();
        crate::devices::save(&dir, "00:11:22:33:44:02", "Headphones").unwrap();
        let mut codecs = std::collections::BTreeMap::new();
        let sink = crate::le_gatt_check::Record::after(None, 1, crate::le_gatt_check::Outcome::BroadcastSink);
        let none = crate::le_gatt_check::Record::after(None, 1, crate::le_gatt_check::Outcome::NoLeAudio);
        codecs.insert(
            "00:11:22:33:44:01".to_string(),
            crate::stream::KnownCodecs { le_gatt: sink, ..Default::default() },
        );
        codecs.insert(
            "00:11:22:33:44:02".to_string(),
            crate::stream::KnownCodecs { le_gatt: none, ..Default::default() },
        );
        crate::devices::save_codecs(&dir, &codecs).unwrap();
        let list = candidates(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(list, [Candidate { address: "00:11:22:33:44:01".into(), name: "Speaker".into(), bass: Some(true) }]);
    }
}
