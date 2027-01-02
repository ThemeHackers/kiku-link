//! `audio-cable`: lists and changes BlueCaster's own virtual audio cables
//! (the library audio-cables; docs/virtual-audio-driver-dev.md, "Managing
//! cables"). VB-Audio's cables are the work of `remove-cable`.

use audio_cables::volume::{DECIBEL, SILENT};
use audio_cables::{Applied, Cable, Cables, Error, Format, State, Status};
use serde_json::{Value, json};

use crate::{error_json, exit};

#[derive(Debug, PartialEq)]
pub enum Command {
    List,
    Add { name: Option<String> },
    Remove { number: u32 },
    Rename { number: u32, name: String },
    RemoveAll,
}

/// The arguments after `audio-cable`. The errors do not repeat them: a
/// cable's name stays out of the log.
pub fn parse(args: &mut dyn Iterator<Item = String>) -> Result<Command, String> {
    let args: Vec<String> = args.collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let number = |text: &str| text.parse().map_err(|_| "the cable number must be a whole number".to_string());
    match args[..] {
        ["list"] => Ok(Command::List),
        ["add"] => Ok(Command::Add { name: None }),
        ["add", name] => Ok(Command::Add { name: Some(name.into()) }),
        ["remove", n] => Ok(Command::Remove { number: number(n)? }),
        ["rename", n, name] => Ok(Command::Rename { number: number(n)?, name: name.into() }),
        ["remove-all"] => Ok(Command::RemoveAll),
        ["add", ..] => Err("audio-cable add takes one name; put a name with spaces in quotes".into()),
        ["remove", ..] => Err("audio-cable remove needs the cable's number".into()),
        ["rename", ..] => {
            Err("audio-cable rename needs the cable's number and one name; put a name with spaces in quotes".into())
        }
        _ => Err("use audio-cable with list, add, remove, rename or remove-all".into()),
    }
}

impl Command {
    /// As the result names it
    fn name(&self) -> &'static str {
        match self {
            Command::List => "audio-cable list",
            Command::Add { .. } => "audio-cable add",
            Command::Remove { .. } => "audio-cable remove",
            Command::Rename { .. } => "audio-cable rename",
            Command::RemoveAll => "audio-cable remove-all",
        }
    }
}

pub fn run(command: &Command) -> (u8, Value) {
    let installed = win_sys::driver::package_installed(audio_cables::HARDWARE_ID);
    run_on(&Cables::default(), command, installed, win_sys::elevation::is_elevated())
}

/// `installed`: the driver store has the cables' driver; `elevated`: this
/// process has administrator rights
fn run_on(cables: &Cables, command: &Command, installed: bool, elevated: bool) -> (u8, Value) {
    let (code, mut result) = if !installed {
        failed(&Error::NoDriver)
    } else if *command != Command::List && !elevated {
        (exit::NOT_ELEVATED, error_json("not_elevated", &format!("{} needs administrator rights", command.name())))
    } else {
        change(cables, command).unwrap_or_else(|e| failed(&e))
    };
    result["command"] = json!(command.name());
    (code, result)
}

fn change(cables: &Cables, command: &Command) -> Result<(u8, Value), Error> {
    Ok(match command {
        Command::List => {
            let list: Vec<Value> = cables
                .list()?
                .iter()
                .map(|cable| {
                    let mut listed = cable_json(cable);
                    // null: the cable does not run, or its driver does not answer
                    let running = cable.state == State::Working;
                    let status = running.then(|| cables.status(cable.number).ok()).flatten();
                    listed["status"] = status.as_ref().map_or(Value::Null, status_json);
                    listed
                })
                .collect();
            (exit::OK, json!({ "ok": true, "cables": list }))
        }
        Command::Add { name } => {
            let (cable, applied) = cables.add(name.as_deref())?;
            done(applied, Some(json!({ "number": cable.number, "name": cable.name })))
        }
        Command::Remove { number } => done(cables.remove(*number)?, Some(json!({ "number": number }))),
        Command::Rename { number, name } => {
            let applied = cables.rename(*number, name)?;
            // As saved: without spaces around it
            done(applied, Some(json!({ "number": number, "name": name.trim() })))
        }
        Command::RemoveAll => done(cables.remove_all()?, None),
    })
}

/// Exit code 5 when the change only takes effect after a restart of Windows
fn done(applied: Applied, cable: Option<Value>) -> (u8, Value) {
    let now = applied == Applied::Now;
    let mut result = json!({ "ok": now, "reboot_required": !now });
    if let Some(cable) = cable {
        result["cable"] = cable;
    }
    (if now { exit::OK } else { exit::UNVERIFIED }, result)
}

fn cable_json(cable: &Cable) -> Value {
    let (state, problem) = match cable.state {
        State::Working => ("working", None),
        State::Problem(code) => ("problem", Some(code)),
        State::Absent => ("not_started", None),
    };
    json!({
        "number": cable.number,
        "name": cable.name,
        "state": state,
        "problem_code": problem,
        // null: every rate the driver has
        "sample_rate": cable.rate,
    })
}

/// What a cable does right now. Which programs play and record, Windows' audio
/// sessions tell.
fn status_json(s: &Status) -> Value {
    let format = |f: Option<Format>| f.map(|f| json!({ "sample_rate": f.sample_rate, "bits": f.valid_bits }));
    // null: silent
    let level = |level: i32| (level != SILENT).then(|| f64::from(level) / f64::from(DECIBEL));
    json!({
        "playing": format(s.speaker),
        "recording": format(s.microphone),
        "read_directly": s.reader,
        "copy_protected": s.protected,
        "volume_db": s.levels.map(level),
        "rate_ppm": f64::from(s.rate_ppb) / 1000.0,
        "waited_ms": s.held_ms,
        "late_frames": s.missed,
        "lost_frames": s.lost,
        "unread_frames": s.dropped,
    })
}

fn failed(e: &Error) -> (u8, Value) {
    let (code, kind) = match e {
        Error::NoSuchCable(_) => (exit::NO_DEVICE, "no_such_cable"),
        Error::BadName => (exit::USAGE, "bad_name"),
        Error::BadRate(_) => (exit::USAGE, "bad_rate"),
        Error::NeedsAdmin => (exit::NOT_ELEVATED, "not_elevated"),
        Error::NoDriver => (exit::FAILED, "driver_not_installed"),
        Error::Driver(_) => (exit::FAILED, "driver"),
        Error::Windows(..) => (exit::FAILED, "windows"),
    };
    (code, error_json(kind, &e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use audio_cables::Device;
    use audio_cables::fake::Fake;
    use audio_cables::package::{PackageStep, package_step};

    fn parsed(args: &[&str]) -> Result<Command, String> {
        parse(&mut args.iter().map(|a| a.to_string()))
    }

    /// Runs a command line as an elevated process, with the driver installed
    fn run_line(fake: &Fake, args: &[&str]) -> (u8, Value) {
        run_on(&Cables::new(fake), &parsed(args).unwrap(), true, true)
    }

    #[test]
    fn command_lines() {
        assert_eq!(parsed(&["list"]), Ok(Command::List));
        assert_eq!(parsed(&["add"]), Ok(Command::Add { name: None }));
        assert_eq!(parsed(&["add", "My music"]), Ok(Command::Add { name: Some("My music".into()) }));
        assert_eq!(parsed(&["remove", "12"]), Ok(Command::Remove { number: 12 }));
        assert_eq!(parsed(&["rename", "2", "Chat"]), Ok(Command::Rename { number: 2, name: "Chat".into() }));
        assert_eq!(parsed(&["remove-all"]), Ok(Command::RemoveAll));
        for wrong in [
            &[][..],
            &["play"],
            &["list", "1"],
            &["remove"],
            &["remove", "-1"],
            &["remove", "1", "2"],
            &["rename", "1"],
            &["remove-all", "1"],
        ] {
            assert!(parsed(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_wrong_command_line_does_not_put_a_name_into_the_log() {
        for args in [&["add", "Secret", "name"][..], &["rename", "Secret", "name"], &["rename", "1", "a", "Secret"]] {
            let message = parsed(args).unwrap_err();
            assert!(!message.contains("Secret") && !message.ends_with("name"), "{message}");
        }
    }

    #[test]
    fn every_command_reaches_the_cables() {
        let fake = Fake::default();
        assert_eq!(
            run_line(&fake, &["add"]),
            (
                exit::OK,
                json!({
                    "ok": true, "command": "audio-cable add", "reboot_required": false,
                    "cable": { "number": 1, "name": "BlueCaster Cable 1" },
                })
            )
        );
        assert_eq!(run_line(&fake, &["add", "Music"]).1["cable"], json!({ "number": 2, "name": "Music" }));
        let (code, renamed) = run_line(&fake, &["rename", "2", " Chat "]);
        assert_eq!((code, &renamed["cable"]), (exit::OK, &json!({ "number": 2, "name": "Chat" })));
        let (code, removed) = run_line(&fake, &["remove", "1"]);
        assert_eq!((code, &removed["cable"]), (exit::OK, &json!({ "number": 1 })));
        assert_eq!(
            run_line(&fake, &["list"]),
            (
                exit::OK,
                json!({
                    "ok": true, "command": "audio-cable list",
                    "cables": [{
                        "number": 2, "name": "Chat", "state": "working", "problem_code": null, "sample_rate": null,
                        "status": null,
                    }],
                })
            )
        );
        assert_eq!(run_line(&fake, &["remove-all"]).0, exit::OK);
        assert_eq!(run_line(&fake, &["list"]).1["cables"], json!([]));
    }

    #[test]
    fn the_list_tells_what_does_not_work() {
        let fake = Fake::default();
        let device = |id: &str, state, rate| Device { id: id.into(), name: None, state, rate };
        fake.devices.borrow_mut().extend([
            device(r"ROOT\BLUECASTERAUDIO\0001", State::Problem(52), Some(96_000)),
            device(r"ROOT\BLUECASTERAUDIO\0002", State::Absent, None),
        ]);
        let (_, list) = run_line(&fake, &["list"]);
        let shown = |i: usize| {
            let c = &list["cables"][i];
            (c["state"].clone(), c["problem_code"].clone(), c["sample_rate"].clone())
        };
        assert_eq!(shown(0), (json!("problem"), json!(52), json!(96_000)));
        assert_eq!(shown(1), (json!("not_started"), json!(null), json!(null)));
    }

    #[test]
    fn the_list_tells_what_each_cable_does() {
        let fake = Fake::default();
        run_line(&fake, &["add"]);
        run_line(&fake, &["add"]);
        let status = Status {
            speaker: Some(Format { sample_rate: 48_000, channels: 2, container_bits: 32, valid_bits: 24 }),
            reader: true,
            held_ms: 12,
            missed: 1,
            lost: 2,
            dropped: 3,
            levels: [-6 * DECIBEL - DECIBEL / 2, SILENT],
            rate_ppb: -12_500,
            ..Status::default()
        };
        fake.statuses.borrow_mut().push((2, status));
        // As any user
        let (code, list) = run_on(&Cables::new(&fake), &Command::List, true, false);
        assert_eq!((code, &list["cables"][0]["status"]), (exit::OK, &Value::Null));
        assert_eq!(
            list["cables"][1]["status"],
            json!({
                "playing": { "sample_rate": 48_000, "bits": 24 }, "recording": null,
                "read_directly": true, "copy_protected": false,
                "volume_db": [-6.5, null], "rate_ppm": -12.5, "waited_ms": 12,
                "late_frames": 1, "lost_frames": 2, "unread_frames": 3,
            })
        );
        // Nobody asks a cable that does not run
        fake.devices.borrow_mut()[1].state = State::Absent;
        assert_eq!(run_line(&fake, &["list"]).1["cables"][1]["status"], Value::Null);
    }

    #[test]
    fn a_cable_in_use_waits_for_the_restart() {
        let fake = Fake { in_use: vec![r"ROOT\BLUECASTERAUDIO\0001".into()], ..Default::default() };
        run_line(&fake, &["add"]);
        let (code, result) = run_line(&fake, &["remove", "1"]);
        assert_eq!((code, &result["ok"], &result["reboot_required"]), (exit::UNVERIFIED, &json!(false), &json!(true)));
    }

    #[test]
    fn without_the_driver_or_rights_nothing_changes() {
        let fake = Fake::default();
        run_line(&fake, &["add"]);
        let cables = Cables::new(&fake);
        for args in [&["list"][..], &["add"], &["remove", "1"], &["rename", "1", "x"], &["remove-all"]] {
            let command = parsed(args).unwrap();
            let (code, result) = run_on(&cables, &command, false, true);
            assert_eq!((code, &result["error"]["kind"]), (exit::FAILED, &json!("driver_not_installed")));
            assert_eq!(result["command"], command.name());
            let (code, result) = run_on(&cables, &command, true, false);
            if command == Command::List {
                assert_eq!(code, exit::OK);
            } else {
                assert_eq!((code, &result["error"]["kind"]), (exit::NOT_ELEVATED, &json!("not_elevated")));
            }
        }
        assert_eq!(cables.list().unwrap().len(), 1);
        assert!(fake.restarted.borrow().is_empty());
    }

    #[test]
    fn errors_have_a_kind_and_an_exit_code() {
        let id = r"ROOT\BLUECASTERAUDIO\0001";
        let fake = Fake { stuck: vec![(id.into(), "busy")], ..Default::default() };
        run_line(&fake, &["add"]);
        for (args, code, kind) in [
            (&["remove", "7"][..], exit::NO_DEVICE, "no_such_cable"),
            (&["rename", "7", "x"], exit::NO_DEVICE, "no_such_cable"),
            (&["rename", "1", " "], exit::USAGE, "bad_name"),
            (&["add", ""], exit::USAGE, "bad_name"),
            (&["remove", "1"], exit::FAILED, "windows"),
        ] {
            let (got, result) = run_line(&fake, args);
            assert_eq!((got, &result["error"]["kind"], &result["ok"]), (code, &json!(kind), &json!(false)), "{args:?}");
        }
        assert_eq!(failed(&Error::NeedsAdmin).0, exit::NOT_ELEVATED);
    }

    /// `run` looks for the driver by this ID
    #[test]
    fn the_package_is_found_by_its_hardware_id() {
        use win_sys::inf::{Inf, this_arch};
        let inx = include_str!("../../../../drivers/bluecaster-audio/bluecasteraudio.inx");
        let ids = Inf::parse(&inx.replace("$ARCH$", this_arch())).hardware_ids();
        assert!(ids.iter().any(|id| id.eq_ignore_ascii_case(audio_cables::HARDWARE_ID)), "{ids:?}");
    }

    /// The installers' rule with the app's `DriverVer`: the date counts first
    #[test]
    fn package_versions_compare_as_windows_ranks_them() {
        let ver = |text| win_sys::driver::DriverVer::parse(text).unwrap();
        let installed = ver("12/22/2026,0.2.0.0");
        assert_eq!(package_step(Some(installed), ver("01/15/2027,0.1.0.0")), PackageStep::Update);
        assert_eq!(package_step(Some(installed), ver("12/22/2026,0.1.9.0")), PackageStep::Keep);
        assert_eq!(package_step(Some(installed), installed), PackageStep::Keep);
    }
}
