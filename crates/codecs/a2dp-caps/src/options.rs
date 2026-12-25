//! A codec's options: the settings a profile keeps for one codec, by the
//! key it has in profiles.json and over IPC ([`OptionDef`]), and the values
//! a stream is asked for with ([`CodecOptions`]).
//!
//! Each codec family declares its options ([`crate::Negotiate::options`]);
//! the core moves them between the profile, the UI's profile and the stream
//! request without knowing them. The ten options that were there before
//! the bridge keep their own typed fields in the profile and over IPC; a
//! new codec's option is a top-level `<prefix>_<name>` key of its own.
//! Read when a stream is set up, never per packet.

use std::collections::BTreeMap;

/// One option's value
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionValue {
    Bool(bool),
    Int(i64),
    Text(String),
}

impl OptionValue {
    /// The value as a profile writes it: false, 0 or "" are not written
    pub fn is_unset(&self) -> bool {
        match self {
            OptionValue::Bool(b) => !b,
            OptionValue::Int(n) => *n == 0,
            OptionValue::Text(t) => t.is_empty(),
        }
    }
}

/// The kind of value an option has
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionKind {
    Bool,
    Int,
    Text,
}

/// One option of a codec: its key and its kind. Not set, it is false, 0
/// or "" (each codec reads that as its Auto).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptionDef {
    /// The key in profiles.json and over IPC (`<prefix>_<name>`, as
    /// `lhdcv5_low_latency`)
    pub key: &'static str,
    pub kind: OptionKind,
}

/// The values of the options a stream is asked for, by key ([`OptionDef`]).
/// Not set: false, 0 or "", which are not kept (two requests alike compare
/// alike).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodecOptions(BTreeMap<&'static str, OptionValue>);

impl CodecOptions {
    pub const fn new() -> CodecOptions {
        CodecOptions(BTreeMap::new())
    }

    /// No options
    pub fn none() -> &'static CodecOptions {
        static NONE: CodecOptions = CodecOptions::new();
        &NONE
    }

    /// Sets `key`; false, 0 or "" clears it
    pub fn set(&mut self, key: &'static str, value: OptionValue) {
        if value.is_unset() {
            self.0.remove(key);
        } else {
            self.0.insert(key, value);
        }
    }

    pub fn set_bool(&mut self, key: &'static str, on: bool) {
        self.set(key, OptionValue::Bool(on));
    }

    pub fn set_u8(&mut self, key: &'static str, n: u8) {
        self.set(key, OptionValue::Int(i64::from(n)));
    }

    pub fn set_text(&mut self, key: &'static str, text: &str) {
        self.set(key, OptionValue::Text(text.into()));
    }

    pub fn get(&self, key: &str) -> Option<&OptionValue> {
        self.0.get(key)
    }

    /// The option as a switch: false when not set or not one
    pub fn bool(&self, key: &str) -> bool {
        matches!(self.get(key), Some(OptionValue::Bool(true)))
    }

    /// The option as a number up to 255: 0 when not set, not one or out of
    /// range
    pub fn u8(&self, key: &str) -> u8 {
        match self.get(key) {
            Some(OptionValue::Int(n)) => u8::try_from(*n).unwrap_or(0),
            _ => 0,
        }
    }

    /// The option as text: "" when not set or not text
    pub fn text(&self, key: &str) -> &str {
        match self.get(key) {
            Some(OptionValue::Text(t)) => t,
            _ => "",
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &OptionValue)> {
        self.0.iter().map(|(k, v)| (*k, v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_as_their_kind_and_unset_otherwise() {
        let mut o = CodecOptions::new();
        o.set_bool("a_on", true);
        o.set_u8("a_level", 40);
        o.set_text("a_mode", "snr");
        o.set("a_big", OptionValue::Int(300));
        assert!(o.bool("a_on") && !o.bool("a_level") && !o.bool("missing"));
        assert_eq!((o.u8("a_level"), o.u8("a_big"), o.u8("a_on"), o.u8("missing")), (40, 0, 0, 0));
        assert_eq!((o.text("a_mode"), o.text("a_on")), ("snr", ""));
        assert!(OptionValue::Bool(false).is_unset() && OptionValue::Int(0).is_unset());
        assert!(!OptionValue::Text("x".into()).is_unset());
        assert_eq!(CodecOptions::none(), &CodecOptions::default());
        // Unset values are not kept
        o.set_u8("a_level", 0);
        o.set_bool("a_on", false);
        o.set_text("a_mode", "");
        o.set("a_big", OptionValue::Int(0));
        assert_eq!(o, CodecOptions::new());
    }
}
