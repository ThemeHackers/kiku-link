//! What the virtual adapters tell of BlueCaster's own adapter during a case,
//! and what a real adapter would not have forgiven.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use bluecaster_emu_host::control::Control;
use serde_json::Value;

use crate::stage::{Outcome, Stage};

/// How a late SDU is told. A case with only these runs once more
const LATE: &str = "reached the controller after their SDU interval began";

/// By connection handle: how many SDUs came too late, and the seconds of the
/// worst
#[derive(Debug, Clone, Default)]
pub struct Late(BTreeMap<u64, (u64, f64)>);

impl Late {
    pub fn add(&mut self, handle: u64, by: f64) {
        let (count, worst) = self.0.entry(handle).or_default();
        *count += 1;
        *worst = worst.max(by);
    }

    pub fn failures(&self) -> Vec<String> {
        let failure = |(handle, (count, worst)): (&u64, &(u64, f64))| {
            format!(
                "stream 0x{handle:X}: {count} SDU(s) {LATE} (worst {:.1} ms; the queue of a real controller would have \
                 run empty)",
                worst * 1000.0
            )
        };
        self.0.iter().map(failure).collect()
    }
}

/// A broadcast group that BlueCaster asked its adapter for
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub number: u64,
    pub streams: u64,
    pub sdu_interval_us: u64,
    pub max_sdu: u64,
    pub retransmissions: u64,
    pub encrypted: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Noted {
    pub late: Late,
    pub groups: Vec<Group>,
}

impl Noted {
    fn take(&mut self, event: &Value) {
        // BlueCaster's adapter is the first one
        if event["controller"] != 0 {
            return;
        }
        let number = |name: &str| event[name].as_u64().unwrap_or(u64::MAX);
        let seconds = |name: &str| event[name].as_f64().unwrap_or_default();
        match event["event"].as_str() {
            Some("le_sdu_late") => self.late.add(number("handle"), seconds("by")),
            Some("big_created") => self.groups.push(Group {
                number: number("big"),
                streams: number("streams"),
                sdu_interval_us: (seconds("sdu_interval") * 1e6).round() as u64,
                max_sdu: number("max_sdu"),
                retransmissions: number("retransmissions"),
                encrypted: event["encrypted"] == true,
            }),
            _ => {}
        }
    }
}

/// Takes notes until it is dropped
pub struct Watch {
    pub control: Control,
    noted: Arc<Mutex<Noted>>,
}

impl Watch {
    /// `control`: the address of the adapters' control channel
    pub fn start(control: &str) -> Result<Watch, String> {
        let noted = Arc::new(Mutex::new(Noted::default()));
        let taking = noted.clone();
        let take = move |event: &Value| taking.lock().unwrap_or_else(|e| e.into_inner()).take(event);
        Ok(Watch { control: Control::connect(control, take)?, noted })
    }

    pub fn noted(&self) -> Noted {
        self.noted.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

fn only_late(failures: &[String]) -> bool {
    !failures.is_empty() && failures.iter().all(|f| f.contains(LATE))
}

/// Runs a case, and once more if nothing but late SDUs was wrong
pub fn again_if_late(stage: &Stage, once: impl Fn() -> Result<Outcome, String>) -> Result<Outcome, String> {
    let first = once()?;
    if stage.options.jobs > 1 || !only_late(&first.failures) {
        return Ok(first);
    }
    // The machine held BlueCaster up for a few milliseconds. With more than
    // one job, every failed case runs again anyway
    let folder = stage.out.file_name().unwrap_or_default().to_string_lossy().into_owned();
    crate::runner::keep_first_try(&stage.options.out, &folder);
    std::fs::create_dir_all(&stage.out).map_err(|e| format!("{}: {e}", stage.out.display()))?;
    let mut again = once()?;
    again.detail.push_str(" | second try, the first one had only late SDUs");
    Ok(again)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn notes_of_the_first_adapter_are_kept() {
        let mut noted = Noted::default();
        let late =
            |controller: u8, by: f64| json!({"event": "le_sdu_late", "controller": controller, "handle": 5, "by": by});
        [late(0, 0.001), late(0, 0.0025), late(1, 1.0)].iter().for_each(|e| noted.take(e));
        let failures = noted.late.failures();
        assert!(failures.len() == 1 && failures[0].starts_with("stream 0x5: 2 SDU(s)"), "{failures:?}");
        assert!(failures[0].contains("worst 2.5 ms"));
        assert!(only_late(&failures));
        assert!(!only_late(&[failures[0].clone(), "another".into()]) && !only_late(&[]));
        noted.take(&json!({"event": "big_created", "controller": 0, "big": 1, "set": 1, "streams": 2,
            "sdu_interval": 0.01, "max_sdu": 120, "retransmissions": 4, "encrypted": false}));
        let group = Group {
            number: 1,
            streams: 2,
            sdu_interval_us: 10_000,
            max_sdu: 120,
            retransmissions: 4,
            encrypted: false,
        };
        assert_eq!(noted.groups, [group]);
    }
}
