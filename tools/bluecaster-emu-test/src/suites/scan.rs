//! The device scan: headphones are found soon, listed once and with their
//! name.

use std::time::Duration;

use super::codecs::{counterpart, strings};
use super::{Needs, Suite};
use crate::case::{After, Case, Check, Core, ExitCheck, Plan, ScanCheck, Steps, Until};

pub struct Row {
    pub name: &'static str,
    /// Options of the headphones (`headphones.rs`)
    pub sink: &'static [&'static str],
    /// Of `bluecaster-core`
    pub core: &'static [&'static str],
    pub check: ScanCheck,
}

pub const SECONDS: &str = "10";

pub const ROWS: &[Row] = &[
    // In the answer to the inquiry
    Row { name: "eir", sink: &["--dual-mode"], core: &[], check: ScanCheck { name_asked_for: false, le_audio: false } },
    // Asked for after the first inquiry
    Row {
        name: "name-request",
        sink: &["--dual-mode", "--no-eir-name"],
        core: &[],
        check: ScanCheck { name_asked_for: true, le_audio: false },
    },
    // Earbuds that advertise LE Audio, too (issue #86): both are listed, and
    // the LE one is found beside the inquiry, not after it
    Row {
        name: "le-audio",
        sink: &["--dual-mode", "--le-audio-adv"],
        core: &["--le-audio", "--mcp-dry-run"],
        check: ScanCheck { name_asked_for: false, le_audio: true },
    },
];

pub fn suite() -> Suite {
    Suite {
        name: "scan",
        title: "scan cases",
        one_at_a_time: false,
        needs: Needs { controllers: true, headset: true, ..Needs::default() },
        cases: ROWS.iter().map(case).collect(),
    }
}

fn case(row: &Row) -> Case {
    let args = ["--cli", "--hci-tcp", "127.0.0.1:{port}", "--scan", SECONDS, "--hci-capture-keep", "audio"]
        .iter()
        .chain(&["--hci-capture", "{out}/bluecaster.pklg"])
        .chain(row.core)
        .map(|a| a.to_string())
        .collect();
    let core = Core {
        name: "bluecaster",
        title: "BlueCaster",
        args,
        config: "config",
        own_instance: false,
        debug_log: true,
        client: None,
        until: Until::Ends(Duration::from_secs(70)),
        after: After::Stopped,
        exit: ExitCheck::Success,
    };
    let plan = Plan {
        counterpart: counterpart(row.name, strings(&[row.sink])),
        files: Vec::new(),
        cores: vec![core],
        agent_kill: None,
        system_sound: false,
        checks: vec![Check::Scan(row.check)],
    };
    Case { name: row.name, folder: format!("scan-{}", row.name), skip: None, steps: Steps::Plan(Box::new(plan)) }
}
