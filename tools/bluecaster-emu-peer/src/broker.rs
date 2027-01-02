//! What BlueCaster's trace of the shared adapter says: which way how many
//! packets went, who was told of a link, and what its virtual controller
//! left unanswered or refused.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};

/// Connection Complete, Connection Request, Disconnection Complete,
/// Encryption Change, Synchronous Connection Complete
const LINK_EVENTS: [&str; 5] = ["0x03", "0x04", "0x05", "0x08", "0x2c"];

type Counts = BTreeMap<String, u64>;

fn text<'a>(entry: &'a Value, field: &str) -> &'a str {
    entry[field].as_str().unwrap_or("")
}

fn outputs(entry: &Value) -> impl Iterator<Item = &Value> {
    entry["out"].as_array().into_iter().flatten()
}

/// The whole lines of the trace after number `since`, each with its number
/// as `seq`
pub fn read(trace: &Path, since: u64) -> Result<Vec<Value>, String> {
    let text = std::fs::read_to_string(trace).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "BlueCaster has written no trace yet".to_string(),
        _ => format!("the trace cannot be read: {e}"),
    })?;
    // The last line may still be written
    let whole = text.rfind('\n').map_or("", |end| &text[..end]);
    let lines = (1..).zip(whole.lines()).filter(|(number, _)| *number > since);
    lines
        .map(|(number, line)| {
            let mut entry: Value =
                serde_json::from_str(line).map_err(|e| format!("line {number} of the trace: {e}"))?;
            entry["seq"] = number.into();
            Ok(entry)
        })
        .collect()
}

/// Whether an entry, or a packet made from it, is the wanted one
pub fn matches(entry: &Value, source: Option<&str>, opcode: Option<&str>) -> bool {
    let has = |e: &Value| opcode.is_none_or(|o| text(e, "opcode") == o);
    source.is_none_or(|s| text(entry, "from") == s) && (has(entry) || outputs(entry).any(has))
}

pub fn summary(entries: &[Value]) -> Value {
    let (mut ways, mut unanswered, mut refused) = (Counts::new(), Counts::new(), Counts::new());
    let mut events: BTreeMap<&str, Counts> = BTreeMap::new();
    let count = |table: &mut Counts, key: String| *table.entry(key).or_default() += 1;
    for entry in entries {
        let from = text(entry, "from");
        for out in outputs(entry) {
            let (to, event) = (text(out, "to"), text(out, "event"));
            count(&mut ways, format!("{from} -> {to}"));
            if from == "controller" && LINK_EVENTS.contains(&event) {
                let nobody = || Counts::from(["bluecaster", "windows"].map(|to| (to.to_string(), 0)));
                count(events.entry(event).or_insert_with(nobody), to.into());
            }
            let status = out["status"].as_str().unwrap_or("0x00");
            if to == "windows" && from == "windows" && status != "0x00" {
                count(&mut refused, format!("{} status {status}", text(entry, "opcode")));
            }
        }
        if text(entry, "virtual_controller") == "no answer" {
            let code = ["subevent", "opcode", "event"].map(|f| text(entry, f)).into_iter().find(|c| !c.is_empty());
            let name = format!("{} {}", text(entry, "kind"), code.unwrap_or(""));
            count(&mut unanswered, name.trim().into());
        }
    }
    json!({
        "packets": entries.len(),
        "ways": ways,
        "events": events,
        "unanswered_count": unanswered.values().sum::<u64>(),
        "unanswered": unanswered,
        "refused": refused,
    })
}

/// How many packets went out with all these fields, each by name
pub fn told(entries: &[Value], fields: &[(&str, String)]) -> usize {
    let fits = |out: &&Value| fields.iter().all(|(name, value)| text(out, name) == value);
    entries.iter().flat_map(outputs).filter(fits).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_are_counted() {
        let refused = json!({"to": "windows", "kind": "event", "event": "0x0f", "opcode": "0x0405", "status": "0x0c"});
        let entries = [
            json!({"from": "windows", "kind": "command", "opcode": "0x0405", "out": [refused]}),
            json!({"from": "windows", "kind": "command", "opcode": "0x2017", "out": [],
                   "virtual_controller": "no answer"}),
            json!({"from": "controller", "kind": "event", "event": "0x04",
                   "out": [{"to": "bluecaster", "kind": "event", "event": "0x04"}]}),
        ];
        let expected = json!({
            "packets": 3,
            "ways": {"windows -> windows": 1, "controller -> bluecaster": 1},
            "events": {"0x04": {"bluecaster": 1, "windows": 0}},
            "unanswered": {"command 0x2017": 1},
            "unanswered_count": 1,
            "refused": {"0x0405 status 0x0c": 1},
        });
        assert_eq!(summary(&entries), expected);
        assert_eq!(["bluecaster", "windows"].map(|to| told(&entries, &[("to", to.into())])), [1, 1]);
        assert_eq!(told(&entries, &[("to", "windows".into()), ("status", "0x0d".into())]), 0);
        assert!(matches(&entries[0], Some("windows"), Some("0x0405")));
        assert!(!matches(&entries[0], Some("controller"), None));
        assert!(!matches(&entries[2], None, Some("0x0405")));
    }

    #[test]
    fn a_line_being_written_waits() {
        let path = std::env::temp_dir().join(format!("bluecaster-emu-peer-trace-{}.jsonl", std::process::id()));
        std::fs::write(&path, "{\"from\": \"a\"}\n{\"from\": \"b\"}\n{\"from\": ").unwrap();
        assert_eq!(read(&path, 1), Ok(vec![json!({"from": "b", "seq": 2})]));
        std::fs::remove_file(&path).unwrap();
        assert!(read(&path, 0).is_err());
    }
}
