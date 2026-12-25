//! Scenario files: steps for one or more debug peers (docs/debug-peer.md).
//! The format is that of `tools/emu/peer/scenario.py`. A step is one of
//!
//! ```json
//! {"do": "<command>", ..., "expect": {...}, "expect_error": "...", "save": "<name>", "timeout": 60}
//! {"wait": "<event>", "match": {...}, "save": "<name>", "timeout": 10}
//! {"sleep": 0.5}
//! ```
//!
//! and may name the peer it is for (`"peer"`; the first one otherwise).
//! `${name.field}` in a value stands for a field of a result saved before.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value};

use super::client::{Client, matches};
use crate::regex;

/// The kinds of steps, and the keys each may have. A command also has its
/// own arguments
const STEP_KEYS: [(&str, &[&str]); 3] = [
    ("do", &["do", "peer", "expect", "expect_error", "save", "timeout", "comment"]),
    ("wait", &["wait", "peer", "match", "save", "timeout", "comment"]),
    ("sleep", &["sleep", "comment"]),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Scenario {
    pub peers: Vec<String>,
    steps: Vec<Map<String, Value>>,
}

/// The kind of a step and its keys
fn kind(step: &Map<String, Value>) -> Option<(&'static str, &'static [&'static str])> {
    let mut kinds = STEP_KEYS.iter().filter(|(name, _)| step.contains_key(*name));
    let found = kinds.next()?;
    kinds.next().is_none().then_some(*found)
}

impl Scenario {
    pub fn load(path: &Path) -> Result<Scenario, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        Scenario::parse(&value).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(value: &Value) -> Result<Scenario, String> {
        let steps = value["steps"].as_array().ok_or("a scenario is an object with a list of \"steps\"")?;
        let peers: Vec<_> = match &value["peers"] {
            Value::Null => vec!["peer".to_string()],
            peers => peers.as_array().into_iter().flatten().filter_map(|p| Some(p.as_str()?.to_string())).collect(),
        };
        let first = peers.first().ok_or("\"peers\" is a list of names")?;
        let mut checked = Vec::new();
        for (step, number) in steps.iter().zip(1..) {
            let step = step.as_object();
            let (step, (name, keys)) = step
                .and_then(|s| Some((s, kind(s)?)))
                .ok_or(format!("step {number}: needs exactly one of do, wait and sleep"))?;
            let unknown: Vec<_> = step.keys().map(String::as_str).filter(|k| !keys.contains(k)).collect();
            if name != "do" && !unknown.is_empty() {
                return Err(format!("step {number}: unknown {}", unknown.join(", ")));
            }
            let peer = step.get("peer").map_or(Some(first.as_str()), Value::as_str);
            if !peer.is_some_and(|p| peers.iter().any(|known| known == p)) {
                return Err(format!("step {number}: no peer {} in \"peers\"", step["peer"]));
            }
            checked.push(step.clone());
        }
        Ok(Scenario { peers, steps: checked })
    }

    /// Runs the steps with a client per peer, up to the first one that fails.
    /// `say` gets a line for each
    pub fn run(&self, clients: &BTreeMap<&str, &Client>, mut say: impl FnMut(&str)) -> Result<(), String> {
        let mut saved = Map::new();
        for (step, number) in self.steps.iter().zip(1..) {
            let peer = step.get("peer").and_then(Value::as_str).unwrap_or(&self.peers[0]);
            let client = clients.get(peer).ok_or(format!("step {number}: no connection to the peer {peer}"))?;
            let step = fill(&Value::Object(step.clone()), &saved)?;
            let name = step["do"].as_str().or(step["wait"].as_str()).unwrap_or("sleep");
            let what = format!("step {number} ({name})");
            if let Some(result) = run_step(client, &step, &what, &mut say)? {
                say(&format!("{what}: {result}"));
                if let Some(name) = step["save"].as_str() {
                    saved.insert(name.to_string(), result);
                }
            }
        }
        Ok(())
    }
}

fn seconds(value: &Value, default: u64) -> Duration {
    let given = value.as_f64().and_then(|s| Duration::try_from_secs_f64(s).ok());
    given.unwrap_or(Duration::from_secs(default))
}

/// Runs one step; None without a result to compare or save
fn run_step(client: &Client, step: &Value, what: &str, say: &mut impl FnMut(&str)) -> Result<Option<Value>, String> {
    let nothing = Value::Object(Map::new());
    let result = if let Some(event) = step["wait"].as_str() {
        client.wait(event, step.get("match").unwrap_or(&nothing), seconds(&step["timeout"], 10))
    } else if let Some(command) = step["do"].as_str() {
        let own = |k: &str| !STEP_KEYS[0].1.contains(&k);
        let arguments = step.as_object().into_iter().flatten().filter(|(k, _)| own(k));
        let arguments = arguments.map(|(k, v)| (k.clone(), v.clone())).collect();
        client.command(command, arguments, seconds(&step["timeout"], 60))
    } else {
        std::thread::sleep(seconds(&step["sleep"], 0));
        return Ok(None);
    };
    match (result, step["expect_error"].as_str()) {
        (Ok(_), Some(_)) => Err(format!("{what}: worked, expected an error")),
        (Err(e), Some(expected)) if e.contains(expected) => {
            say(&format!("{what}: failed as expected"));
            Ok(None)
        }
        (Err(e), _) => Err(format!("{what}: {e}")),
        (Ok(result), None) => match step.get("expect") {
            Some(expected) if !matches(expected, &result) => Err(format!("{what}: got {result}, expected {expected}")),
            _ => Ok(Some(result)),
        },
    }
}

/// A value with its `${...}` references replaced. One that is only a
/// reference gets the type of what it stands for
fn fill(value: &Value, saved: &Map<String, Value>) -> Result<Value, String> {
    let look_up = |path: &str| {
        let mut parts = path.split('.');
        let found = parts.next().and_then(|name| saved.get(name));
        let found = parts.fold(found, |found, part| match found? {
            Value::Array(list) => list.get(part.parse::<usize>().ok()?),
            other => other.get(part),
        });
        found.ok_or(format!("nothing saved as ${{{path}}}"))
    };
    Ok(match value {
        Value::Object(map) => {
            Value::Object(map.iter().map(|(k, v)| Ok((k.clone(), fill(v, saved)?))).collect::<Result<_, String>>()?)
        }
        Value::Array(list) => Value::Array(list.iter().map(|v| fill(v, saved)).collect::<Result<_, _>>()?),
        Value::String(text) => {
            let reference = regex(r"\$\{([^}]+)\}");
            let (mut out, mut rest) = (String::new(), 0);
            for found in reference.captures_iter(text) {
                let stands_for = look_up(&found[1])?;
                let whole = found.get_match();
                if whole.len() == text.len() {
                    return Ok(stands_for.clone());
                }
                out += &text[rest..whole.start()];
                out += &stands_for.as_str().map_or_else(|| stands_for.to_string(), str::to_string);
                rest = whole.end();
            }
            Value::String(out + &text[rest..])
        }
        other => other.clone(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn references_are_replaced() {
        let saved = json!({"a": {"n": 5, "list": [{"x": "y"}]}});
        let saved = saved.as_object().expect("an object");
        assert_eq!(
            fill(&json!({"v": "${a.n}", "w": "n=${a.n}!", "z": ["${a.list.0.x}"]}), saved),
            Ok(json!({"v": 5, "w": "n=5!", "z": ["y"]}))
        );
        assert_eq!(fill(&json!("${b}"), saved), Err("nothing saved as ${b}".to_string()));
        assert_eq!(fill(&json!("${a.list.1}"), saved), Err("nothing saved as ${a.list.1}".to_string()));
    }

    #[test]
    fn a_wrong_form_is_refused() {
        for step in [
            json!({}),
            json!({"do": "x", "sleep": 1}),
            json!({"wait": "x", "mtach": {}}),
            json!({"do": "x", "peer": "b"}),
            json!(3),
        ] {
            assert!(Scenario::parse(&json!({"steps": [step]})).is_err(), "{step}");
        }
        assert!(Scenario::parse(&json!({"steps": [{"do": "x", "any": 1}], "peers": ["a", "b"]})).is_ok());
        assert!(Scenario::parse(&json!([])).is_err());
    }

    #[test]
    fn the_scenarios_of_the_repository_load() {
        let folder = crate::args::Options::default().python_folder.join("peer").join("scenarios");
        let files = std::fs::read_dir(folder).expect("the folder of the scenarios");
        let loaded: Vec<_> = files.map(|f| Scenario::load(&f.expect("a file").path()).expect("a scenario")).collect();
        assert!(loaded.len() >= 7);
    }
}
