//! Which services each paired source has seen. A source keeps what it read
//! before and does not look again by itself: if the probe looks different
//! now, it has to be told.

use std::io;
use std::path::{Path, PathBuf};

use bluecaster_emu_host::Address;
use serde_json::Value;

use crate::keys::{name_of, read_object, write_private};

/// Another one makes every known source look again. The first version, whose
/// handles were others, had v1 and v2
const VERSION: &str = "v3";

pub struct LayoutFile {
    path: PathBuf,
    now: String,
}

impl LayoutFile {
    /// Next to the file of the keys
    pub fn beside(keys: &Path, profile: &str, microphone: bool) -> LayoutFile {
        let mut name = keys.file_stem().unwrap_or_default().to_owned();
        name.push("_gatt.json");
        let microphone = if microphone { "mic" } else { "no-mic" };
        LayoutFile { path: keys.with_file_name(name), now: format!("{VERSION}|{profile}|{microphone}") }
    }

    /// What the source gets to see this time
    pub fn now(&self) -> &str {
        &self.now
    }

    /// Notes that a source sees the services as they are now. Returns how it
    /// knows them, if that was different
    pub fn seen_by(&self, source: Address) -> io::Result<Option<String>> {
        // One that cannot be read says nothing
        let mut sources = read_object(&self.path).unwrap_or_default();
        let before = sources.insert(name_of(source), self.now.clone().into());
        if before.as_ref().and_then(Value::as_str) == Some(&self.now) {
            return Ok(None);
        }
        write_private(&self.path, &format!("{:#}\n", Value::Object(sources)))?;
        Ok(before.and_then(|before| before.as_str().map(str::to_owned)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::tests::{PC, file};

    #[test]
    fn a_change_is_noticed_once() {
        let keys = file("layout", None);
        let layout = |microphone| LayoutFile::beside(&keys, "x", microphone);
        assert!(layout(true).path.to_str().unwrap().ends_with("_gatt.json"));
        assert_eq!(layout(true).seen_by(PC).unwrap(), None);
        assert_eq!(layout(true).seen_by(PC).unwrap(), None);
        assert_eq!(layout(false).seen_by(PC).unwrap().as_deref(), Some("v3|x|mic"));
        assert_eq!(layout(false).seen_by(PC).unwrap(), None);
        // As the first version left it
        std::fs::write(&layout(true).path, r#"{"00:A2:D0:00:00:01/P": "v2|x|mic"}"#).unwrap();
        assert_eq!(layout(true).seen_by(PC).unwrap().as_deref(), Some("v2|x|mic"));
        std::fs::remove_file(layout(true).path).unwrap();
    }
}
