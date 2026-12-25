//! `bluecaster-emu-scenario`: plays a scenario on running debug peers, or
//! sends one command (docs/debug-peer.md)

use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

use bluecaster_emu_test::peer::client::{COMMAND_LIMIT, Client};
use bluecaster_emu_test::peer::scenario::Scenario;
use serde_json::Value;

const USAGE: &str = "\
bluecaster-emu-scenario [--connect [NAME=]HOST:PORT]... FILE
bluecaster-emu-scenario [--connect HOST:PORT] --command JSON

  --connect [NAME=]HOST:PORT  a debug peer; one for each peer of the scenario (default 127.0.0.1:9021)
  --command JSON              send this command and print its result
  --token TOKEN               the token of the peers (default: the variable BLUECASTER_PEER_TOKEN)";

enum Work {
    Play(Scenario),
    Command(String, serde_json::Map<String, Value>),
}

struct Request {
    work: Work,
    targets: Vec<String>,
    token: String,
}

fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Request, String> {
    let (mut targets, mut token, mut file, mut command) = (Vec::new(), None, None, None);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
        match argument.as_str() {
            "--connect" => targets.push(value()?),
            "--token" => token = Some(value()?),
            "--command" => command = Some(value()?),
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            _ if file.is_some() => return Err("one scenario at a time".to_string()),
            _ => file = Some(argument),
        }
    }
    let work = match (file, command) {
        (Some(file), None) => Work::Play(Scenario::load(Path::new(&file))?),
        (None, Some(command)) => {
            let mut command = match serde_json::from_str(&command) {
                Ok(Value::Object(command)) => command,
                Ok(_) => return Err("--command needs a JSON object".to_string()),
                Err(e) => return Err(format!("--command: {e}")),
            };
            let name = command.remove("cmd").and_then(|n| Some(n.as_str()?.to_string()));
            Work::Command(name.ok_or("--command needs a \"cmd\"")?, command)
        }
        _ => return Err("give a scenario file or --command".to_string()),
    };
    if targets.is_empty() {
        targets.push("127.0.0.1:9021".to_string());
    }
    let token = token.or_else(|| std::env::var("BLUECASTER_PEER_TOKEN").ok()).unwrap_or_default();
    Ok(Request { work, targets, token })
}

/// The address of each peer: by the name in front of it, else in order
fn assign<'a>(peers: &'a [String], targets: &'a [String]) -> Result<BTreeMap<&'a str, &'a str>, String> {
    let pairs = peers.iter().zip(targets);
    let named = pairs.map(|(peer, target)| target.split_once('=').unwrap_or((peer, target)));
    let named: BTreeMap<_, _> = named.collect();
    if peers.len() != targets.len() || !peers.iter().all(|p| named.contains_key(p.as_str())) {
        return Err(format!("the scenario needs one --connect for each of: {}", peers.join(", ")));
    }
    Ok(named)
}

fn run(request: &Request) -> Result<(), String> {
    let one = ["peer".to_string()];
    let peers = match &request.work {
        Work::Play(scenario) => &scenario.peers[..],
        Work::Command(..) => &one,
    };
    let mut clients = BTreeMap::new();
    for (name, address) in assign(peers, &request.targets)? {
        clients.insert(name, Client::connect_with(address, &request.token)?);
    }
    match &request.work {
        Work::Play(scenario) => {
            scenario.run(&clients.iter().map(|(name, client)| (*name, client)).collect(), |line| println!("{line}"))?;
            println!("PASS");
        }
        Work::Command(name, arguments) => {
            let client = clients.values().next().ok_or("no peer")?;
            println!("{:#}", client.command(name, arguments.clone(), COMMAND_LIMIT)?);
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let request = match parse(std::env::args().skip(1)) {
        Ok(request) => request,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&request) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            println!("FAIL {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn peers_are_found_by_name_or_order() {
        let peers = strings(&["a", "b"]);
        let expected = BTreeMap::from([("a", "h:1"), ("b", "h:2")]);
        assert_eq!(assign(&peers, &strings(&["h:1", "h:2"])), Ok(expected.clone()));
        assert_eq!(assign(&peers, &strings(&["b=h:2", "a=h:1"])), Ok(expected));
        assert!(assign(&peers, &strings(&["h:1"])).is_err());
        assert!(assign(&peers, &strings(&["a=h:1", "a=h:2"])).is_err());
        assert!(assign(&peers, &strings(&["a=h:1", "c=h:2"])).is_err());
    }

    #[test]
    fn a_command_or_a_scenario_but_not_both() {
        let given = |words: &[&str]| parse(strings(words).into_iter());
        let request = given(&["--command", r#"{"cmd": "type", "text": "hi"}"#, "--token", "t"]).expect("a command");
        assert_eq!((request.targets, request.token.as_str()), (strings(&["127.0.0.1:9021"]), "t"));
        assert!(matches!(request.work, Work::Command(name, rest) if name == "type" && rest["text"] == "hi"));
        for wrong in [&[][..], &["--command"], &["--command", "[]"], &["--command", "{}"], &["--what"]] {
            assert!(given(wrong).is_err(), "{wrong:?}");
        }
        assert!(given(&["file.json", "--command", r#"{"cmd": "state"}"#]).is_err());
    }
}
