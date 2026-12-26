//! Runs cases, one or several at a time, and prints what came of them, as
//! `tools/emu/run_test.py` does.

use std::collections::BTreeSet;
use std::net::TcpListener;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::args::Options;
use crate::case::Case;
use crate::stage::{self, Outcome};
use crate::suites::Suite;

/// How many ports are tried from the one asked for
pub const PORTS_TRIED: u16 = 50;

/// Ports of the cases that run now
static PORTS_TAKEN: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());

/// `port` or one of the next ones: one that nobody listens on and that no
/// other case has
pub(crate) fn take_port(port: u16) -> Option<u16> {
    let mut taken = PORTS_TAKEN.lock().unwrap_or_else(|e| e.into_inner());
    let free = (port..port.saturating_add(PORTS_TRIED))
        .find(|p| !taken.contains(p) && TcpListener::bind(("127.0.0.1", *p)).is_ok())?;
    taken.insert(free);
    Some(free)
}

pub(crate) fn give_back_ports(ports: &[u16]) {
    PORTS_TAKEN.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| !ports.contains(p));
}

/// Where a case prints: at once when it runs alone, otherwise in one piece
/// when it ends
#[derive(Default)]
pub struct Console(Option<Mutex<String>>);

impl Console {
    pub fn direct() -> Console {
        Console(None)
    }

    pub fn buffered() -> Console {
        Console(Some(Mutex::default()))
    }

    pub fn say(&self, line: &str) {
        match &self.0 {
            None => println!("{line}"),
            Some(text) => {
                let mut text = text.lock().unwrap_or_else(|e| e.into_inner());
                text.push_str(line);
                text.push('\n');
            }
        }
    }

    fn print(self) {
        if let Some(text) = self.0 {
            print!("{}", text.into_inner().unwrap_or_else(|e| e.into_inner()));
        }
    }
}

/// The results of a suite
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Results {
    pub passed: Vec<&'static str>,
    pub failed: Vec<&'static str>,
    pub skipped: Vec<&'static str>,
    /// Passed, but only when run again
    pub flaky: Vec<&'static str>,
}

/// Runs the cases, `jobs` at a time. With more than one job, a failed case
/// runs once more on its own after the others: the load of the cases beside
/// it can hold up BlueCaster's threads for tens of milliseconds. The first
/// try's output folder is kept as `<folder>-try1`
pub fn run(cases: &[Case], jobs: usize, out: &Path, body: impl Fn(&Case, &Console) -> Outcome + Sync) -> Results {
    let jobs = jobs.min(cases.len());
    let mut outcomes: Vec<Option<Outcome>>;
    let mut flaky = Vec::new();
    if jobs <= 1 {
        outcomes = cases.iter().map(|case| one(case, Console::direct(), &body)).collect();
    } else {
        outcomes = in_parallel(cases, jobs, &body);
        let failed = |o: &Option<Outcome>| o.as_ref().is_some_and(|o| !o.failures.is_empty());
        let again: Vec<usize> = (0..cases.len()).filter(|&i| failed(&outcomes[i])).collect();
        if !again.is_empty() {
            println!("\n{} failed case(s) run once more, one at a time:", again.len());
        }
        for i in again {
            keep_first_try(out, &cases[i].folder);
            outcomes[i] = one(&cases[i], Console::direct(), &body);
            if !failed(&outcomes[i]) {
                flaky.push(cases[i].name);
            }
        }
    }
    let mut results = Results { flaky, ..Results::default() };
    for (case, outcome) in cases.iter().zip(&outcomes) {
        let list = match outcome {
            None => &mut results.skipped,
            Some(o) if o.failures.is_empty() => &mut results.passed,
            Some(_) => &mut results.failed,
        };
        list.push(case.name);
    }
    results
}

fn in_parallel(
    cases: &[Case],
    jobs: usize,
    body: &(impl Fn(&Case, &Console) -> Outcome + Sync),
) -> Vec<Option<Outcome>> {
    let outcomes: Vec<_> = cases.iter().map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(case) = cases.get(i) else { break };
                    let outcome = one(case, Console::buffered(), body);
                    *outcomes[i].lock().unwrap_or_else(|e| e.into_inner()) = outcome;
                }
            });
        }
    });
    outcomes.into_iter().map(|o| o.into_inner().unwrap_or_else(|e| e.into_inner())).collect()
}

/// Runs one case and prints its result; None if it cannot run here
fn one(case: &Case, console: Console, body: &impl Fn(&Case, &Console) -> Outcome) -> Option<Outcome> {
    console.say(&format!("--- {} ...", case.name));
    let run = || {
        // A mistake in one case must not end the others
        catch_unwind(AssertUnwindSafe(|| body(case, &console))).unwrap_or_else(|panic| {
            let text = panic.downcast_ref::<String>().map(String::as_str);
            let text = text.or_else(|| panic.downcast_ref::<&str>().copied()).unwrap_or("panicked");
            Outcome { failures: vec![format!("the test itself failed: {text}")], ..Outcome::default() }
        })
    };
    let outcome = match case.skip {
        Some(_) => Outcome { skipped: case.skip, ..Outcome::default() },
        None => run(),
    };
    if let Some(reason) = outcome.skipped {
        console.say(&format!("    SKIP  {reason}"));
    } else {
        let result = if outcome.failures.is_empty() { "PASS" } else { "FAIL" };
        console.say(&format!("    {result}  {}", outcome.detail));
        for failure in &outcome.failures {
            console.say(&format!("      - {failure}"));
        }
    }
    console.print();
    outcome.skipped.is_none().then_some(outcome)
}

pub(crate) fn keep_first_try(out: &Path, folder: &str) {
    let kept = out.join(format!("{folder}-try1"));
    let _ = std::fs::remove_dir_all(&kept);
    let _ = std::fs::rename(out.join(folder), kept);
}

/// Runs the chosen cases of a suite and prints its summary; whether every
/// case passed
pub fn run_suite(options: &Options, suite: &Suite, cases: &[Case]) -> bool {
    let jobs = if suite.one_at_a_time { 1 } else { options.jobs };
    let results = run(cases, jobs, &options.out, |case, console| stage::run(options, case, console));
    for line in summary(&results, suite.title, &options.out) {
        println!("{line}");
    }
    results.failed.is_empty()
}

fn summary(results: &Results, title: &str, out: &Path) -> Vec<String> {
    let mut lines = Vec::new();
    if !results.failed.is_empty() {
        lines.push(format!("\nFailed: {}", results.failed.join(" ")));
    }
    if !results.flaky.is_empty() {
        let names = results.flaky.join(" ");
        lines.push(format!("Passed only when run again: {names}"));
        // On GitHub Actions also an annotation of the run, as the step passes
        if std::env::var("GITHUB_ACTIONS").is_ok_and(|v| v == "true") {
            lines.push(format!("::warning title=Emulator {title}::Passed only when run again: {names}"));
        }
    }
    if !results.skipped.is_empty() {
        lines.push(format!("\nSkipped: {} {title}", results.skipped.len()));
    }
    let passed = results.passed.len();
    lines.push(format!("\n{passed}/{} {title} passed. Details: {}", passed + results.failed.len(), out.display()));
    lines
}
