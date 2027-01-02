//! The command-line tool for cables (../README.md, "Managing cables").

use std::process::ExitCode;

use audio_cables::volume::{DECIBEL, SILENT};
use audio_cables::{Applied, Cables, Error, Format, State};

const USAGE: &str = "audio-cable list
audio-cable add [<name>]
audio-cable remove <number>
audio-cable rename <number> <name>
audio-cable rate <number> <Hz>|all
audio-cable status <number>
audio-cable remove-all";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match run(&args) {
        Some(Ok(())) => ExitCode::SUCCESS,
        Some(Err(e)) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
        None => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// None if the arguments make no sense
fn run(args: &[&str]) -> Option<Result<(), Error>> {
    let cables = Cables::default();
    Some(match *args {
        ["list"] => list(&cables),
        ["add"] => add(&cables, None),
        ["add", name] => add(&cables, Some(name)),
        ["remove", number] => cables.remove(number.parse().ok()?).map(done),
        ["rename", number, name] => cables.rename(number.parse().ok()?, name).map(done),
        ["rate", number, "all"] => cables.set_rate(number.parse().ok()?, None).map(done),
        ["rate", number, rate] => cables.set_rate(number.parse().ok()?, Some(rate.parse().ok()?)).map(done),
        ["status", number] => status(&cables, number.parse().ok()?),
        ["remove-all"] => cables.remove_all().map(done),
        _ => return None,
    })
}

fn done(applied: Applied) {
    match applied {
        Applied::Now => println!("Done."),
        Applied::AfterRestart => println!("Restart Windows to finish the change."),
    }
}

fn list(cables: &Cables) -> Result<(), Error> {
    let cables = cables.list()?;
    if cables.is_empty() {
        println!("No cables.");
    }
    for c in cables {
        let state = match c.state {
            State::Working => String::new(),
            State::Problem(code) => format!(", not working (code {code})"),
            State::Absent => ", not started".into(),
        };
        let rate = c.rate.map_or_else(|| "all sample rates".into(), |rate| format!("{rate} Hz"));
        println!("{}: {} ({rate}{state})", c.number, c.name);
    }
    Ok(())
}

fn add(cables: &Cables, name: Option<&str>) -> Result<(), Error> {
    let (cable, applied) = cables.add(name)?;
    println!("Added cable {}: {}", cable.number, cable.name);
    if applied == Applied::AfterRestart {
        done(applied);
    }
    Ok(())
}

fn status(cables: &Cables, number: u32) -> Result<(), Error> {
    let s = cables.status(number)?;
    let format = |f: Option<Format>| {
        f.map_or_else(|| "nothing".into(), |f| format!("{} Hz, {} bit", f.sample_rate, f.valid_bits))
    };
    println!("Playing:   {}", format(s.speaker));
    println!("Recording: {}", format(s.microphone));
    if s.rates_differ() {
        println!("The sample rates differ, so the recording is silent.");
    }
    if s.protected {
        println!("The audio is copy-protected, so recordings are silent.");
    }
    let level = |level: i32| {
        if level == SILENT { "silent".into() } else { format!("{:.1} dB", f64::from(level) / f64::from(DECIBEL)) }
    };
    println!("Volume:    left {}, right {}", level(s.levels[0]), level(s.levels[1]));
    println!("Read directly by a program: {}", if s.reader { "yes" } else { "no" });
    println!("Frames written too late: {}, lost: {}, not read in time: {}", s.missed, s.lost, s.dropped);
    println!("Speed:     {:+.1} ppm against the PC's clock", f64::from(s.rate_ppb) / 1000.0);
    println!("Waited for late programs: {:.1} s", f64::from(s.held_ms) / 1000.0);
    Ok(())
}
