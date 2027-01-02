//! BlueCaster's own Bluetooth stack against emulated headphones: the example
//! `host_smoke` of `bt-stack-host` streams the test tone as SBC through
//! `bt_api::Host`, in the order the core makes its calls.
//!
//! Also the chip tools, which `bluecaster-core` runs in place of the stack
//! it has on this system.

use std::time::Duration;

use super::codecs::{config, strings};
use super::{Needs, Suite};
use crate::args::Options;
use crate::case::{
    After, Case, Check, Core, Count, Counterpart, ExitCheck, Headset, LogCheck, PatternCheck, Plan, Steps, StreamCheck,
    Until,
};
use crate::headphones::describe;
use crate::process::{Command, Running};
use crate::stage::{Outcome, Stage};
use crate::{SINK_ADDRESS, checks};

const LOG: &str = "source.log";

#[derive(Debug, Clone, Copy)]
pub struct Row {
    name: &'static str,
    /// Options of the headphones ([`describe`])
    headphones: &'static [&'static str],
    /// How often the example connects and streams
    rounds: u32,
    /// The headphones forget the PC whenever it disconnects
    forget: bool,
    /// How often the stack finds its link key refused
    refused: Option<LogCheck>,
    /// The PC's adapter is a Realtek one, and the streams are ones that take
    /// most of the radio time
    busy: bool,
}

const fn row(name: &'static str, headphones: &'static [&'static str]) -> Row {
    Row { name, headphones, rounds: 1, forget: false, refused: None, busy: false }
}

const fn said(text: &'static str, times: usize) -> Option<LogCheck> {
    Some(LogCheck { file: LOG, text, count: Count::Times(times) })
}

const ROWS: &[Row] = &[
    row("stack-plain", &[]),
    row("stack-seps18", &["--extra-seps", "8"]),
    row("stack-ssp", &["--l2cap-after-encryption"]),
    row("stack-stray-reject", &["--stray-reject"]),
    row("stack-delay-report", &["--delay-report", "150"]),
    row("stack-opens-during-sdp", &["--opens-a2dp-during-sdp", "0.001"]),
    row("stack-crossed", &["--crossed-page"]),
    row("stack-unconfigured", &["--leave-channel-unconfigured"]),
    // The second round goes by the key of the first
    Row {
        rounds: 2,
        refused: said("authentication failed", 0),
        ..row("stack-reconnect", &["--l2cap-after-encryption"])
    },
    // The headphones refuse the first round's key in the second: it has to be
    // dropped, and paired again
    Row {
        rounds: 2,
        forget: true,
        refused: said("authentication failed, dropping the stored link key", 1),
        ..row("stack-stale-key", &[])
    },
    Row { rounds: 2, busy: true, ..row("stack-busy", &[]) },
];

/// What each busy stream says in the log, once
const BUSY: [&str; 3] = ["page scan off", "page scan on again", "poll interval of 7.5 ms accepted"];

pub fn suite(options: &Options) -> Suite {
    let there = options.stack_example.exists();
    let skip = (!there).then_some("needs the example: cargo build --release -p bt-stack-host --example host_smoke");
    let case =
        |row: &'static Row| Case { name: row.name, folder: row.name.to_string(), skip, steps: Steps::Stack(row) };
    Suite {
        name: "stack",
        title: "cases of the own Bluetooth stack",
        one_at_a_time: false,
        needs: Needs { controllers: true, headset: there, decoder: there, ..Needs::default() },
        cases: ROWS.iter().map(case).chain(chip_tools()).collect(),
    }
}

const CORE_LOG: &str = "bluecaster.log";

/// Reads, waits for an event that does not come, and never gets to its last
/// line
const SCRIPT: &str = "# a chip script\nhci 1001\nwait 20\nhci 0c14\nexpect ff timeout=300\nhci 1009\n";

/// A virtual adapter answers the HCI commands and has no USB side
fn chip_tools() -> [Case; 2] {
    let has = |pattern| Check::Pattern(PatternCheck { file: CORE_LOG, pattern, present: true });
    let hasnt = |pattern| Check::Pattern(PatternCheck { file: CORE_LOG, pattern, present: false });
    let probe = vec![
        has(r"Read Local Version Information +\d+ ms  0e0c01011000"),
        has(r"LE Read Buffer Size +\d+ ms  0e0401022001"),
        has("USB device descriptor +\\d+ ms  failed: not a USB transport"),
        has("8 of 9 requests answered"),
        // Nothing else was sent: no stack came up
        hasnt("HCI ready"),
    ];
    let script = vec![
        has(r"line 2: hci 1001  \d+ ms  0e0c01011000"),
        has(r"line 3: wait 20  \d+ ms  ok"),
        has(r"line 4: hci 0c14  \d+ ms  0efc01140c00"),
        has("Stopped at line 5: "),
        hasnt("line 6: "),
        hasnt("HCI ready"),
    ];
    [
        chip_tool("chip-probe", &["--probe"], Vec::new(), ExitCheck::Success, probe),
        chip_tool(
            "chip-script",
            &["--script", "{out}/script.txt"],
            vec![("script.txt", SCRIPT.to_string())],
            ExitCheck::Failure,
            script,
        ),
    ]
}

fn chip_tool(
    name: &'static str,
    args: &[&str],
    files: Vec<(&'static str, String)>,
    exit: ExitCheck,
    checks: Vec<Check>,
) -> Case {
    let core = Core {
        name: "bluecaster",
        title: "BlueCaster",
        args: ["--cli", "--hci-tcp", "127.0.0.1:{port}"].iter().chain(args).map(|a| a.to_string()).collect(),
        config: "config",
        own_instance: false,
        debug_log: true,
        client: None,
        until: Until::Ends(Duration::from_secs(40)),
        after: After::Stopped,
        exit,
    };
    let plan = Plan {
        counterpart: Counterpart::Controllers(&[crate::BLUECASTER_ADDRESS]),
        files,
        cores: vec![core],
        agent_kill: None,
        system_sound: false,
        checks,
    };
    Case { name, folder: name.to_string(), skip: None, steps: Steps::Plan(Box::new(plan)) }
}

pub fn run(stage: &Stage, row: &Row) -> Result<Outcome, String> {
    let mut what = describe(&strings(&[row.headphones]))?;
    what.links.forgets_the_pc = row.forget;
    let mut headset = Headset::new(what);
    if row.busy {
        headset.adapter = "--company 0x005D";
    }
    let (mut devices, ports) = stage.headphones(&headset)?;
    let duration = stage.options.duration;
    let command = Command::new(&stage.options.stack_example)
        .args([format!("127.0.0.1:{}", ports[0]), SINK_ADDRESS.to_string()])
        .args([stage.out.join("bluecaster.pklg")])
        .args([duration.to_string(), row.rounds.to_string()])
        .args(row.busy.then_some("busy"))
        .env("NO_COLOR", "1");
    let limit = Duration::from_secs(u64::from(60 + 2 * row.rounds * duration));
    let exit = stage.programs.start(&command, &stage.out.join(LOG))?.finish(limit);
    devices.iter_mut().for_each(Running::stop);
    let mut outcome = Outcome::default();
    if !exit.ok() {
        outcome.failures.push(format!("the example exited with {exit} (see {LOG})"));
    }
    outcome.failures.extend(row.refused.and_then(|check| checks::log(&stage.out, &check)));
    if row.busy {
        let times = Count::Times(row.rounds as usize);
        let said = |&text: &&'static str| checks::log(&stage.out, &LogCheck { file: LOG, text, count: times });
        outcome.failures.extend(BUSY.iter().filter_map(said));
    }
    let check = StreamCheck { streams: row.rounds as usize, ..StreamCheck::of(config("sbc")) };
    checks::stream(stage, &check, &mut outcome);
    Ok(outcome)
}
