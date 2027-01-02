//! How long each pair of headphones has played without trouble, per codec
//! and adapter model: once a combination has proven itself, Home asks
//! whether it works well and offers a prefilled device report.
//!
//! Nothing leaves the PC from here. The record is `play_record.json` beside
//! the saved devices (backed up and reset with them); what goes into a
//! report is only what [`WorksReport`] holds, without the address, and the
//! user sends it in the browser.
//!
//! The sampler calls [`PlayRecord::second`] once a second. A combination has
//! proven itself after [`PROVEN_SECS`] of playing on two different days.
//! Trouble starts it over: packets lost as the link quality's "poor", or a
//! link that dropped and came back by itself within a minute. A link that
//! stays away is not trouble: the headphones were turned off or carried
//! away. Nor is one lost around the PC's sleep.
//!
//! An answer holds for that combination for good; the same headphones'
//! other codecs wait [`ASK_AGAIN_DAYS`], other headphones do not. With
//! Settings > "Ask for a report" off nothing is asked or recorded, and what
//! was recorded towards a question is dropped.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use bluecaster_core::adapter::Which;
use bluecaster_core::paths;
use ipc::{RateTestPhase, Snapshot, StreamState, WorksCodec, WorksReport};
use serde::{Deserialize, Serialize};

/// Playing without trouble that proves a combination
const PROVEN_SECS: u32 = 30 * 60;
/// Days between an answer and the next question about the same headphones
const ASK_AGAIN_DAYS: i32 = 30;
/// Packets lost within [`LOST_WINDOW`] seconds that are trouble (as the
/// link quality's "poor")
const LOST_MAX: u64 = 5;
const LOST_WINDOW: usize = 10;
/// A lost link that plays again within this many seconds was a dropout
const DROPOUT_SECS: u32 = 60;
/// Playing between two saves of the file
const SAVE_SECS: u32 = 60;

/// The adapter key versions before had for every adapter that is no USB
/// device
const NO_MODEL: &str = "0000:0000";

/// A combination: the headphones' address, the codec's name, the adapter's
/// "VID:PID" (one that is no USB device: its instance ID)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Key {
    device: String,
    codec: String,
    #[serde(default)]
    le_audio: bool,
    adapter: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    #[serde(flatten)]
    key: Key,
    /// Played without trouble
    #[serde(default)]
    secs: u32,
    /// The first and the last day of `secs` (Julian day numbers)
    #[serde(default)]
    first_day: i32,
    #[serde(default)]
    last_day: i32,
    /// The day it was reported or dismissed: never asked about again
    #[serde(default)]
    answered: Option<i32>,
}

impl Entry {
    fn proven(&self) -> bool {
        self.secs >= PROVEN_SECS && self.last_day != self.first_day
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    entries: Vec<Entry>,
}

/// What the stream does in one second
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Second {
    now: Now,
    /// The cumulative counters
    packets: u64,
    lost: u64,
    /// Today's Julian day number
    day: i32,
    /// The sampler stood still before this second: the PC slept
    slept: bool,
    /// The saved devices' addresses
    devices: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Now {
    Plays {
        key: Key,
        /// The headphones' name, to show
        name: String,
    },
    /// Streams, but nothing that counts (the test tone, changed settings)
    Other,
    /// The link was lost
    Lost,
    /// Connecting again, or in an error
    Between,
    Idle,
    /// The user does not want to be asked
    Off,
}

impl Second {
    pub fn of(snap: &Snapshot, packets: u64, lost: u64, day: i32, slept: bool) -> Second {
        let devices = snap.profiles.iter().map(|p| p.device_address.to_ascii_uppercase()).collect();
        Second { now: now(snap), packets, lost, day, slept, devices }
    }
}

fn now(snap: &Snapshot) -> Now {
    let s = &snap.stream;
    if !snap.settings.ask_device_report {
        return Now::Off;
    }
    match s.state {
        StreamState::Idle => Now::Idle,
        StreamState::Reconnecting if s.message.key == "status.connection_lost" => Now::Lost,
        StreamState::Reconnecting | StreamState::Connecting | StreamState::Error => Now::Between,
        StreamState::Streaming => playing(snap).unwrap_or(Now::Other),
    }
}

/// The combination that plays, where it tells how BlueCaster works as others
/// run it: not a broadcast, not the test tone or a source that waits, not a
/// call, not with developer mode's overrides or the bit rate test
fn playing(snap: &Snapshot) -> Option<Now> {
    let s = &snap.stream;
    let info = s.info.as_ref()?;
    let set = &snap.settings;
    if s.broadcast.is_some()
        || s.voice.is_some()
        || info.source.as_ref().is_some_and(|src| src.waiting || src.kind == "tone")
        || (set.developer_mode && set.dev_overrides != ipc::DevOverrides::default())
        || snap.rate_test.as_ref().is_some_and(|t| matches!(t.phase, RateTestPhase::Sweep | RateTestPhase::Long))
    {
        return None;
    }
    let name = s.profile.as_deref()?;
    let profile = snap.profiles.iter().find(|p| p.name == name)?;
    let adapter = snap.adapter.active.as_ref()?;
    let instance_id = snap.adapter.active_instance.as_deref().unwrap_or_default();
    let adapter = Which { vid: adapter.vid, pid: adapter.pid, instance_id }.model_key();
    if adapter.is_empty() {
        return None;
    }
    Some(Now::Plays {
        key: Key {
            device: profile.device_address.to_ascii_uppercase(),
            codec: info.codec.clone(),
            le_audio: info.le.is_some(),
            adapter,
        },
        name: profile.device_name.clone(),
    })
}

/// Today's Julian day number, local time
pub fn today() -> i32 {
    time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc()).date().to_julian_day()
}

pub struct PlayRecord {
    file: PathBuf,
    saved: Saved,
    /// The combination that played last, and the counters then
    last: Option<Key>,
    counters: Option<(u64, u64)>,
    /// Packets lost in each of the last seconds
    lost: VecDeque<u64>,
    /// Seconds since the link was lost
    away: Option<u32>,
    unsaved: u32,
    /// The combinations asked about now
    asked: Vec<Key>,
}

impl PlayRecord {
    pub fn load(config: &Path) -> PlayRecord {
        let file = paths::play_record_file(config);
        // Missing or unreadable: starts over
        let mut saved: Saved =
            std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        // Any of several adapters may have played these. An answer stays: it
        // still holds off the next question about the headphones.
        saved.entries.retain(|e| e.key.adapter != NO_MODEL || e.answered.is_some());
        PlayRecord {
            file,
            saved,
            last: None,
            counters: None,
            lost: VecDeque::new(),
            away: None,
            unsaved: 0,
            asked: Vec::new(),
        }
    }

    /// One second of the stream -> what to ask about now
    pub fn second(&mut self, s: Second) -> Option<WorksReport> {
        if s.slept {
            self.away = None;
            self.counters = None;
        }
        self.asked.clear();
        match &s.now {
            Now::Plays { key, name } => {
                self.plays(key, &s);
                self.question(key, name, s.day)
            }
            now => {
                self.counters = None;
                self.lost.clear();
                if *now == Now::Off && self.saved.entries.iter().any(|e| e.answered.is_none()) {
                    self.saved.entries.retain(|e| e.answered.is_some());
                    self.save();
                }
                match now {
                    Now::Lost if self.away.is_none() && !s.slept && self.last.is_some() => self.away = Some(0),
                    Now::Lost | Now::Between => self.away = self.away.map(|n| n.saturating_add(1)),
                    _ => {
                        self.away = None;
                        self.last = None;
                    }
                }
                None
            }
        }
    }

    fn plays(&mut self, key: &Key, s: &Second) {
        let (packets, lost, day) = (s.packets, s.lost, s.day);
        let dropout = self.away.take().is_some_and(|n| n <= DROPOUT_SECS);
        if let Some(last) = self.last.clone().filter(|_| dropout) {
            self.start_over(&last);
        }
        if self.last.as_ref() != Some(key) {
            self.counters = None;
            self.lost.clear();
            self.last = Some(key.clone());
        }
        let Some((packets_before, lost_before)) = self.counters.replace((packets, lost)) else { return };
        self.lost.push_back(lost.saturating_sub(lost_before));
        if self.lost.len() > LOST_WINDOW {
            self.lost.pop_front();
        }
        if self.lost.iter().sum::<u64>() > LOST_MAX {
            self.lost.clear();
            self.start_over(key);
            return;
        }
        // Nothing was sent: nothing was heard
        if packets <= packets_before {
            return;
        }
        let entry = match self.saved.entries.iter().position(|e| e.key == *key) {
            Some(i) => &mut self.saved.entries[i],
            None => {
                self.saved.entries.push(Entry {
                    key: key.clone(),
                    secs: 0,
                    first_day: day,
                    last_day: day,
                    answered: None,
                });
                self.saved.entries.last_mut().expect("just added")
            }
        };
        if entry.answered.is_some() {
            return;
        }
        if entry.secs == 0 {
            entry.first_day = day;
        }
        entry.secs = entry.secs.saturating_add(1);
        entry.last_day = day;
        self.unsaved += 1;
        if self.unsaved >= SAVE_SECS {
            // Devices removed since leave the record too
            self.saved.entries.retain(|e| s.devices.contains(&e.key.device));
            self.save();
        }
    }

    fn start_over(&mut self, key: &Key) {
        if let Some(e) = self.saved.entries.iter_mut().find(|e| e.key == *key && e.answered.is_none() && e.secs > 0) {
            e.secs = 0;
            self.save();
        }
    }

    /// The combination that plays, with the device's other codecs proven on
    /// this adapter; None: nothing to ask, or asked about these headphones
    /// not long ago
    fn question(&mut self, key: &Key, name: &str, day: i32) -> Option<WorksReport> {
        // A clock set back does not silence the question for good
        let recent = |e: &Entry| e.answered.is_some_and(|d| (0..ASK_AGAIN_DAYS).contains(&(day - d)));
        if self.saved.entries.iter().any(|e| e.key.device == key.device && recent(e)) {
            return None;
        }
        let open = |e: &&Entry| {
            e.proven() && e.answered.is_none() && e.key.device == key.device && e.key.adapter == key.adapter
        };
        let mut found: Vec<&Entry> = self.saved.entries.iter().filter(open).collect();
        // The one that plays first
        let at = found.iter().position(|e| e.key == *key)?;
        found.swap(0, at);
        self.asked = found.iter().map(|e| e.key.clone()).collect();
        let codecs = found
            .iter()
            .map(|e| WorksCodec { codec: e.key.codec.clone(), le_audio: e.key.le_audio, minutes: e.secs / 60 })
            .collect();
        Some(WorksReport { device: name.to_owned(), codecs })
    }

    /// The question was answered or dismissed
    pub fn answered(&mut self, day: i32) {
        if self.asked.is_empty() {
            return;
        }
        for e in self.saved.entries.iter_mut().filter(|e| self.asked.contains(&e.key)) {
            e.answered = Some(day);
        }
        self.asked.clear();
        self.save();
    }

    fn save(&mut self) {
        self.unsaved = 0;
        let written = serde_json::to_string_pretty(&self.saved).map_err(std::io::Error::other).and_then(|text| {
            if let Some(dir) = self.file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            // Never half written
            let tmp = self.file.with_extension("json.tmp");
            std::fs::write(&tmp, text)?;
            std::fs::rename(&tmp, &self.file)
        });
        if let Err(e) = written {
            tracing::warn!("play record not saved: {:?}", e.kind());
        }
    }
}

#[cfg(test)]
#[path = "play_record_tests.rs"]
mod tests;
