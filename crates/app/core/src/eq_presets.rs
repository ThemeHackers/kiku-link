//! The playback EQ's named presets (eq_presets.json): one list for every
//! device (issue #1053). A preset is only a curve, its points; applying one
//! puts them into a device's own EQ ([`crate::media_eq`]), which is saved
//! and heard as any other change of it.

use std::path::Path;
use std::sync::Mutex;

use dsp::EqBand;
use serde::{Deserialize, Serialize};

use crate::media_eq::MediaEq;

/// The longest name (UTF-16 units, as the window counts)
pub const MAX_NAME: usize = 64;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Preset {
    name: String,
    bands: Vec<EqBand>,
}

/// eq_presets.json
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct PresetFile {
    presets: Vec<Preset>,
}

/// One change at a time: each reads the file, changes it and writes it back
static CHANGE: Mutex<()> = Mutex::new(());

/// A missing file: no presets. One that is not valid is kept as .bad.
fn load(dir: &Path) -> std::io::Result<PresetFile> {
    let path = crate::paths::eq_presets_file(dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(PresetFile::default()),
        Err(e) => return Err(e),
    };
    serde_json::from_str(&text).or_else(|e| {
        tracing::warn!("EQ presets: the file is not valid ({e}), kept as .bad");
        std::fs::rename(&path, path.with_extension("json.bad"))?;
        Ok(PresetFile::default())
    })
}

fn save(dir: &Path, file: &PresetFile) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(file).map_err(std::io::Error::other)?;
    let path = crate::paths::eq_presets_file(dir);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

fn to_ipc(file: PresetFile) -> Vec<ipc::EqPreset> {
    file.presets
        .into_iter()
        .map(|p| ipc::EqPreset { name: p.name, bands: MediaEq { enabled: true, bands: p.bands }.to_ipc().bands })
        .collect()
}

/// Loads the presets, changes them and saves them -> the new list
fn change(dir: &Path, f: impl FnOnce(&mut Vec<Preset>)) -> std::io::Result<Vec<ipc::EqPreset>> {
    let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    let mut file = load(dir)?;
    f(&mut file.presets);
    save(dir, &file)?;
    Ok(to_ipc(file))
}

/// The saved presets, in the order they were first saved
pub fn list(dir: &Path) -> std::io::Result<Vec<ipc::EqPreset>> {
    let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    load(dir).map(to_ipc)
}

/// Saves `bands` as the preset `name`, in place of one of that name -> the
/// new list. The points are held to the EQ's ranges, as a device's are.
pub fn save_preset(dir: &Path, name: &str, bands: &[ipc::EqPoint]) -> std::io::Result<Vec<ipc::EqPreset>> {
    let name = name.trim();
    if name.is_empty() || name.encode_utf16().count() > MAX_NAME {
        return Err(std::io::Error::other("no name, or one too long"));
    }
    let bands = MediaEq::from_ipc(&ipc::MediaEq { enabled: true, bands: bands.to_vec() }).bands;
    if bands.is_empty() {
        return Err(std::io::Error::other("no points"));
    }
    change(dir, |presets| match presets.iter_mut().find(|p| p.name == name) {
        Some(p) => p.bands = bands,
        None => presets.push(Preset { name: name.into(), bands }),
    })
}

/// Deletes the preset `name` -> the new list
pub fn delete_preset(dir: &Path, name: &str) -> std::io::Result<Vec<ipc::EqPreset>> {
    change(dir, |presets| presets.retain(|p| p.name != name))
}

/// Whether `data` is an eq_presets.json (the move to the service's folder)
pub(crate) fn valid(data: &[u8]) -> bool {
    serde_json::from_slice::<PresetFile>(data).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ipc::{EqBandType, EqPoint};

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(name: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!("bc-eq-presets-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn peak(frequency: f32, gain: f32) -> EqPoint {
        EqPoint { frequency, gain, q: 1.41, band_type: EqBandType::Peaking }
    }

    fn names(list: &[ipc::EqPreset]) -> Vec<&str> {
        list.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn presets_are_saved_replaced_and_deleted_by_name() {
        let t = TempDir::new("list");
        assert!(list(&t.0).unwrap().is_empty());
        let music = [peak(105.0, 4.5), EqPoint { band_type: EqBandType::HighShelf, ..peak(9000.0, -2.3) }];
        save_preset(&t.0, " Music ", &music).unwrap();
        assert_eq!(names(&save_preset(&t.0, "Games", &[peak(3000.0, 6.0)]).unwrap()), ["Music", "Games"]);
        // Read back from the file, the points as they were
        let saved = list(&t.0).unwrap();
        assert_eq!((names(&saved), saved[0].bands.as_slice()), (vec!["Music", "Games"], &music[..]));
        // The same name: replaced where it is
        let again = save_preset(&t.0, "Music", &[peak(60.0, 1.0)]).unwrap();
        assert_eq!((names(&again), again[0].bands.as_slice()), (vec!["Music", "Games"], &[peak(60.0, 1.0)][..]));
        assert_eq!(names(&delete_preset(&t.0, "Music").unwrap()), ["Games"]);
        assert_eq!(names(&list(&t.0).unwrap()), ["Games"]);
        // One that is not there: nothing changes
        assert_eq!(names(&delete_preset(&t.0, "Music").unwrap()), ["Games"]);
    }

    /// The window finds the preset in use by its points, so a preset keeps
    /// them exactly as a device's EQ does
    #[test]
    fn a_preset_holds_its_points_as_a_devices_eq_does() {
        let t = TempDir::new("held");
        let wild = vec![peak(5.0, 40.0), peak(1250.5, 0.1)];
        let saved = save_preset(&t.0, "Wild", &wild).unwrap();
        let device = MediaEq::from_ipc(&ipc::MediaEq { enabled: true, bands: wild });
        assert_eq!(saved[0].bands, device.to_ipc().bands);
        let applied = ipc::MediaEq { enabled: true, bands: list(&t.0).unwrap()[0].bands.clone() };
        assert_eq!(MediaEq::from_ipc(&applied), device);
    }

    #[test]
    fn a_preset_needs_a_name_and_points() {
        let t = TempDir::new("refused");
        assert!(save_preset(&t.0, "  ", &[peak(60.0, 1.0)]).is_err());
        assert!(save_preset(&t.0, &"x".repeat(MAX_NAME + 1), &[peak(60.0, 1.0)]).is_err());
        assert!(save_preset(&t.0, "Empty", &[]).is_err());
        assert!(!crate::paths::eq_presets_file(&t.0).exists());
        assert!(save_preset(&t.0, &"x".repeat(MAX_NAME), &[peak(60.0, 1.0)]).is_ok());
    }

    #[test]
    fn a_file_that_is_not_valid_is_kept_aside() {
        let t = TempDir::new("bad");
        let path = crate::paths::eq_presets_file(&t.0);
        std::fs::write(&path, "{\"presets\": [").unwrap();
        assert!(list(&t.0).unwrap().is_empty());
        save_preset(&t.0, "Music", &[peak(60.0, 1.0)]).unwrap();
        assert_eq!(std::fs::read_to_string(path.with_extension("json.bad")).unwrap(), "{\"presets\": [");
        assert_eq!(names(&list(&t.0).unwrap()), ["Music"]);
        assert!(valid(&std::fs::read(&path).unwrap()) && !valid(b"[1"));
    }
}
