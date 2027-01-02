//! One stream of the test tone to emulated headphones (`bluecaster-emu-headset`): a case
//! per codec, and the cases of choosing one, of the makers' own protocols, of
//! LE keys and of the session agent. The cases are in
//! [`super::codec_table`].

use std::time::Duration;

use super::codec_table::{CONFIGS, ROWS, Row};
use super::{Needs, Suite, needs_windows};
use crate::SINK_ADDRESS;
use crate::args::Options;
use crate::case::{
    After, AgentKill, Case, Check, Core, Counterpart, ExitCheck, Headset, Plan, Steps, StreamCheck, Until,
};
use crate::headphones::describe;
use crate::pipewire;

/// Configurations whose audio is not decoded: the codecs have no open-source
/// decoder. Their frame headers are checked
pub const NOT_DECODED: &[&str] = &["ldac", "ldac-96k", "ldac-48k", "lhdcv5", "aptxad", "aptxad-r2", "aptxad-r2-96k"];
/// Audio that may be lost while a new agent opens the capture again
const AGENT_RESTART_S: f64 = 1.0;
/// The agent started by hand, before the core
const AGENT: &str = "agent";

pub fn suite(options: &Options) -> Suite {
    Suite {
        name: "codecs",
        title: "codecs",
        one_at_a_time: false,
        needs: Needs { decoder: true, controllers: true, headset: true, ..Needs::default() },
        cases: ROWS.iter().map(|row| case(options, row)).collect(),
    }
}

/// The value of an option in a list of arguments
fn value_of(args: &[String], option: &str) -> Option<u32> {
    args.get(args.iter().position(|a| a == option)? + 1)?.parse().ok()
}

pub fn strings(lists: &[&[&str]]) -> Vec<String> {
    lists.iter().flat_map(|l| l.iter().map(|a| a.to_string())).collect()
}

fn skip(row: &Row) -> Option<&'static str> {
    if row.system_sound {
        return pipewire::missing();
    }
    needs_windows(row.core.iter().flat_map(|l| l.iter().copied()))
}

fn case(options: &Options, row: &Row) -> Case {
    let own = strings(row.core);
    // --duration of the case: a limit, for the bit rate test
    let longest = value_of(&own, "--duration").unwrap_or_default().max(options.duration);
    let mut args: Vec<_> = ["--cli", "--hci-tcp", "127.0.0.1:{port}", "-d", SINK_ADDRESS, "-c", row.codec]
        .iter()
        .chain(&["--duration", "{duration}", "--hci-capture-keep", "audio", "--hci-capture", "{out}/bluecaster.pklg"])
        .map(|a| a.to_string())
        .collect();
    if !row.system_sound {
        args.push("--test-tone".to_string());
    }
    args.extend(own.iter().cloned());
    if let Some(size) = options.max_packet {
        args.extend(["--max-packet".to_string(), size.to_string()]);
    }
    let core = Core {
        name: "bluecaster",
        title: "BlueCaster",
        args,
        config: "config",
        own_instance: own.iter().any(|a| a == "--session-agent" || a == "--capture-agent"),
        debug_log: false,
        client: None,
        until: Until::Ends(Duration::from_secs(u64::from(longest) + 90)),
        after: After::Stopped,
        exit: if row.error.is_some() { ExitCheck::Failure } else { ExitCheck::Success },
    };
    let agent = Core {
        name: AGENT,
        title: "the agent started first",
        args: vec!["--agent".to_string()],
        until: Until::Says("session agent: waiting for a core", Duration::from_secs(10)),
        after: if row.agent_killed.is_some() { After::Stopped } else { After::Stays },
        ..core.clone()
    };
    let mut files = Vec::new();
    files.extend(row.settings.map(|json| ("config/settings.json", json.to_string())));
    files.extend(row.device_codecs.map(|json| ("config/devices/device_codecs.json", json.to_string())));
    let plan = Plan {
        counterpart: counterpart(row.name, strings(row.sink)),
        files,
        cores: if row.agent_first { vec![agent, core] } else { vec![core] },
        agent_kill: row.agent_killed.map(|share| AgentKill {
            after: Duration::from_secs_f64(share * f64::from(options.duration)),
            core: row.agent_first.then_some(AGENT),
        }),
        system_sound: row.system_sound,
        checks: checks(row, &own),
    };
    Case { name: row.name, folder: row.name.to_string(), skip: skip(row), steps: Steps::Plan(Box::new(plan)) }
}

/// Headphones with these options
pub fn counterpart(name: &str, args: Vec<String>) -> Counterpart {
    let what = describe(&args).unwrap_or_else(|e| panic!("{name}: {e}"));
    Counterpart::Headset(Box::new(Headset::new(what)))
}

fn checks(row: &Row, own_args: &[String]) -> Vec<Check> {
    if let Some(pattern) = row.error {
        return vec![Check::Refused(pattern)];
    }
    let mut checks: Vec<_> = row.logs.iter().flat_map(|l| l.iter().copied().map(Check::Log)).collect();
    if row.le_keys {
        checks.push(Check::LeKeys);
    }
    checks.extend(row.le_side.map(|(saved, look)| Check::LeSide { saved, look }));
    checks.push(Check::Stream(StreamCheck {
        streams: value_of(own_args, "--sessions").unwrap_or(1) as usize,
        decoded: !NOT_DECODED.contains(&row.expected),
        eq: row.eq,
        may_lose_s: if row.agent_killed.is_some() { AGENT_RESTART_S } else { 0.0 },
        ..StreamCheck::of(config(row.expected))
    }));
    checks
}

pub fn config(name: &str) -> &'static str {
    let found = CONFIGS.iter().find(|(n, _)| *n == name);
    found.unwrap_or_else(|| panic!("{name}: no such configuration in the table")).1
}
