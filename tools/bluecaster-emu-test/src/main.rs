//! `bluecaster-emu-test`: see the library, and docs/virtual-controller-dev.md

use std::process::ExitCode;

use bluecaster_emu_test::args::{self, Options, Request};
use bluecaster_emu_test::runner;
use bluecaster_emu_test::suites::{self, Chosen};

fn main() -> ExitCode {
    let request = args::parse(std::env::args().skip(1)).map_err(|e| format!("{e}\n\n{}", args::USAGE));
    match request.and_then(run) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

/// Whether every case passed
fn run(request: Request) -> Result<bool, String> {
    match request {
        Request::Help => println!("{}", args::USAGE),
        Request::List => {
            for suite in suites::all(&Options::default()) {
                println!("{}: {} {}", suite.name, suite.cases.len(), suite.title);
                for case in &suite.cases {
                    println!("  {}{}", case.name, case.skip.map(|why| format!("  ({why})")).unwrap_or_default());
                }
            }
        }
        Request::Run(options, names) => {
            let chosen = suites::choose(suites::all(&options), &names, &options.except)?;
            check_programs(&options, &chosen)?;
            // Every suite runs, also after a failure
            let failed = chosen.iter().filter(|c| !runner::run_suite(&options, &c.suite, &c.cases)).count();
            return Ok(failed == 0);
        }
    }
    Ok(true)
}

/// The programs the chosen cases need are there
fn check_programs(options: &Options, chosen: &[Chosen]) -> Result<(), String> {
    let used = |f: fn(&suites::Needs) -> bool| chosen.iter().any(|c| f(&c.suite.needs));
    let programs = [
        (true, &options.bluecaster, "cargo build --release -p bluecaster-core-exe"),
        (used(|n| n.controllers), &options.controllers, "cargo build --release -p bluecaster-emu"),
        (used(|n| n.peer), &options.peer, "cargo build --release -p bluecaster-emu-peer"),
        (used(|n| n.headset), &options.headset, "cargo build --release -p bluecaster-emu-headset"),
        (used(|n| n.phone), &options.phone, "cargo build --release -p bluecaster-emu-headset"),
        (used(|n| n.hearing_aid), &options.hearing_aid, "cargo build --release -p bluecaster-emu-hearing-aid"),
        (used(|n| n.le_headset), &options.le_headset, "cargo build --release -p bluecaster-emu-le-headset"),
        (used(|n| n.le_probe), &options.le_probe, "cargo build --release -p bluecaster-lea-probe"),
        (used(|n| n.broadcast_sink), &options.broadcast_sink, "cargo build --release -p bluecaster-emu-broadcast-sink"),
        (used(|n| n.receiver), &options.receiver, "cargo build --release -p bluecaster-sink"),
        (used(|n| n.hci_open), &options.hci_open, "cargo build --release -p bluecaster-hci-open"),
        (used(|n| n.decoder), &options.decoder, "cmake -S tools/a2dp_decode -B build/a2dp_decode, then --build"),
    ];
    match programs.iter().find(|(needed, path, _)| *needed && !path.exists()) {
        Some((_, path, how)) => Err(format!("Missing {} (build it with: {how})", path.display())),
        None => Ok(()),
    }
}
