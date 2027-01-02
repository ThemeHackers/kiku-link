//! Virtual Bluetooth adapters on one virtual link, for tests without
//! hardware. A host stack connects to an adapter's TCP port and talks H4:
//! `bluecaster-core --cli --hci-tcp 127.0.0.1:9001`. On Linux, an adapter can
//! also be the system's own. Usage and commands:
//! docs/virtual-controller-dev.md

#![forbid(unsafe_code)]

mod args;
mod commands;
mod control;
mod emulator;
mod host;
mod impairment;
mod outlet;
mod ticker;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args = match args::parse(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{}", args::USAGE);
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}\n\n{}", args::USAGE);
            return ExitCode::from(2);
        }
    };
    match emulator::Emulator::start(args) {
        Ok(emulator) => {
            // A test waits for this line, and reads the ports from it
            println!("{}", emulator.ready_line());
            emulator.run();
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
