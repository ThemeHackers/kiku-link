//! Everything the peer sent, received and noticed, with times.

use std::collections::VecDeque;
use std::sync::mpsc::Sender;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

const LIMIT: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Sent,
    Received,
    /// Neither: something happened
    Event,
}

impl Direction {
    fn name(self) -> &'static str {
        match self {
            Direction::Sent => "sent",
            Direction::Received => "received",
            Direction::Event => "event",
        }
    }
}

#[derive(Default)]
pub struct Record {
    entries: VecDeque<Map<String, Value>>,
    last: u64,
    /// Get the events as well, one JSON object each
    listeners: Vec<(u64, Sender<String>)>,
    last_listener: u64,
}

impl Record {
    /// Returns a number for [`Record::stop_listening`]
    pub fn listen(&mut self, listener: Sender<String>) -> u64 {
        self.last_listener += 1;
        self.listeners.push((self.last_listener, listener));
        self.last_listener
    }

    pub fn stop_listening(&mut self, number: u64) {
        self.listeners.retain(|(n, _)| *n != number);
    }

    /// The number of the last entry
    pub fn last(&self) -> u64 {
        self.last
    }

    /// Notes something without telling the listeners. `fields`: a JSON object.
    pub fn add(&mut self, direction: Direction, kind: &str, fields: Value) {
        self.last += 1;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64();
        let mut entry = Map::new();
        entry.insert("seq".into(), self.last.into());
        entry.insert("time".into(), json!((now * 1e4).round() / 1e4));
        entry.insert("dir".into(), direction.name().into());
        entry.insert("kind".into(), kind.into());
        if let Value::Object(fields) = fields {
            entry.extend(fields);
        }
        self.entries.push_back(entry);
        if self.entries.len() > LIMIT {
            self.entries.pop_front();
        }
    }

    pub fn event(&mut self, direction: Direction, kind: &str, fields: Value) {
        self.add(direction, kind, fields);
        let mut message = self.entries.back().cloned().unwrap_or_default();
        message.remove("dir");
        message.remove("kind");
        message.insert("event".into(), kind.into());
        let message = Value::Object(message).to_string();
        self.listeners.retain(|(_, l)| l.send(message.clone()).is_ok());
    }

    /// The entries after number `since`, of one direction and kind if given;
    /// with `limit`, the last ones of them
    pub fn select(&self, since: u64, direction: Option<&str>, kind: Option<&str>, limit: Option<usize>) -> Vec<Value> {
        let wanted = |e: &&Map<String, Value>| {
            let is = |field: &str, value: Option<&str>| value.is_none_or(|v| e[field] == v);
            e["seq"].as_u64() > Some(since) && is("dir", direction) && is("kind", kind)
        };
        let found: Vec<Value> = self.entries.iter().filter(wanted).cloned().map(Value::Object).collect();
        // 0 means all, as it does without a limit
        let skip = limit.filter(|l| *l != 0).map_or(0, |l| found.len().saturating_sub(l));
        found.into_iter().skip(skip).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_chosen() {
        let mut record = Record::default();
        let (listener, heard) = std::sync::mpsc::channel();
        record.listen(listener);
        record.add(Direction::Sent, "input_report", json!({"hex": "01"}));
        record.event(Direction::Event, "connected", json!({"address": "x"}));
        record.event(Direction::Received, "output_report", json!({}));
        let kinds = |found: Vec<Value>| -> Vec<String> {
            found.iter().map(|e| e["kind"].as_str().unwrap().to_string()).collect()
        };
        assert_eq!(kinds(record.select(0, None, None, None)), ["input_report", "connected", "output_report"]);
        assert_eq!(kinds(record.select(1, None, None, None)), ["connected", "output_report"]);
        assert_eq!(kinds(record.select(0, Some("received"), None, None)), ["output_report"]);
        assert_eq!(kinds(record.select(0, None, Some("connected"), None)), ["connected"]);
        assert_eq!(kinds(record.select(0, None, None, Some(1))), ["output_report"]);
        let first: Value = serde_json::from_str(&heard.try_recv().unwrap()).unwrap();
        assert_eq!((&first["event"], &first["seq"], &first["address"]), (&json!("connected"), &json!(2), &json!("x")));
        assert!(first.get("kind").is_none() && first.get("dir").is_none());
    }
}
