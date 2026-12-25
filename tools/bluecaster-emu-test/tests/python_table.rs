//! The table of cases is the same as in `tools/emu/run_test.py`, for as long
//! as both exist: a case added or changed in one belongs in the other.

use std::process::Command;

use bluecaster_emu_test::args::Options;
use bluecaster_emu_test::case::Count;
use bluecaster_emu_test::pairing::Look;
use bluecaster_emu_test::suites::codec_table::{Args, CONFIGS, ROWS, Row};
use bluecaster_emu_test::suites::codecs::NOT_DECODED;
use serde_json::{Map, Value, json};

/// Prints the tables of run_test.py. Without its other suites, some of which
/// need Bumble, it needs only the standard library
const DUMP: &str = r#"
import json, sys, unittest.mock
for other in "multi_tests", "sink_tests":
    sys.modules[other] = unittest.mock.MagicMock()
import run_test as rt
print(json.dumps([{
    'name': name, 'codec': codec, 'sink': sink, 'expected': expected or '', 'core': core,
    'settings': rt.DEV_SETTINGS.get(name), 'device_codecs': rt.SEED_CODECS.get(name),
    'logs': rt.LOG_CHECKS.get(name, []), 'error': rt.EXPECT_ERROR.get(name),
    'eq': rt.EQ_POINTS.get(name, []), 'le_keys': name in rt.CTKD_CASES, 'le_side': rt.LE_GATT_FILES.get(name),
    'agent_first': name in rt.AGENT_FIRST, 'agent_killed': rt.AGENT_KILL.get(name),
    'system_sound': name in rt.SYSTEM_SOUND, 'config': rt.CONFIG_PATTERN.get(expected),
    'decoded': expected not in rt.NO_DECODER,
} for name in rt.CODECS + list(rt.NEGOTIATION)
  for codec, sink, expected, core in [rt.NEGOTIATION.get(name, (name, [], name, []))]]))
"#;

/// The Python of the emulated devices, or the system's
fn python_table() -> Vec<Value> {
    let options = Options::default();
    let own = options.python.exists().then(|| options.python.into_os_string());
    let candidates = own.into_iter().chain(["python3".into(), "python".into()]);
    for python in candidates {
        let mut command = Command::new(&python);
        command.args(["-B", "-c", DUMP]).current_dir(&options.python_folder).env("PYTHONUTF8", "1");
        // Windows' stand-in for a Python that is not installed fails, too
        let Ok(output) = command.output() else { continue };
        if output.status.success() {
            return serde_json::from_slice(&output.stdout).expect("the tables as JSON");
        }
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!said.contains("Traceback"), "run_test.py does not load:\n{said}");
    }
    panic!("no Python to read tools/emu/run_test.py with");
}

fn joined(args: Args) -> Vec<&'static str> {
    args.iter().flat_map(|l| l.iter().copied()).collect()
}

fn parsed(json: Option<&str>) -> Value {
    json.map_or(Value::Null, |text| serde_json::from_str(text).expect("the JSON of a row"))
}

fn rust_table() -> Vec<Value> {
    let row = |row: &Row| {
        let logs = row.logs.iter().flat_map(|l| l.iter()).map(|check| {
            let count = match check.count {
                Count::Present => json!(true),
                Count::Absent => json!(false),
                Count::Times(n) => json!(n),
            };
            json!([check.file, check.text, count])
        });
        let look = |look| if look == Look::Done { "done" } else { "tried" };
        json!({
            "name": row.name, "codec": row.codec, "sink": joined(row.sink), "expected": row.expected,
            "core": joined(row.core), "settings": parsed(row.settings), "device_codecs": parsed(row.device_codecs),
            "logs": logs.collect::<Vec<_>>(), "error": row.error, "eq": row.eq, "le_keys": row.le_keys,
            "le_side": row.le_side.map(|(saved, l)| json!([saved, look(l)])), "agent_first": row.agent_first,
            "agent_killed": row.agent_killed, "system_sound": row.system_sound,
            "config": CONFIGS.iter().find(|(name, _)| *name == row.expected).map(|(_, pattern)| pattern),
            "decoded": !NOT_DECODED.contains(&row.expected),
        })
    };
    ROWS.iter().map(row).collect()
}

#[test]
fn the_table_is_that_of_run_test_py() {
    let (python, rust) = (python_table(), rust_table());
    let by_name = |table: &[Value]| -> Map<String, Value> {
        table.iter().map(|row| (row["name"].as_str().unwrap_or_default().to_string(), row.clone())).collect()
    };
    let (python, rust) = (by_name(&python), by_name(&rust));
    assert!(python.len() >= 199, "{} cases read", python.len());
    let mut wrong = Vec::new();
    for name in python.keys().chain(rust.keys().filter(|n| !python.contains_key(*n))) {
        if python.get(name) != rust.get(name) {
            wrong.push(format!("{name}:\n  Python {:?}\n  Rust   {:?}", python.get(name), rust.get(name)));
        }
    }
    assert!(wrong.is_empty(), "codec_table.rs and run_test.py differ in:\n{}", wrong.join("\n"));
}
