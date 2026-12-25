//! The arguments of a command.

use serde_json::{Map, Value};

/// Taken one by one; what is left at the end was not expected. `null` is the
/// same as leaving an argument out.
pub struct Arguments(Map<String, Value>);

impl Arguments {
    pub fn new(mut values: Map<String, Value>) -> Arguments {
        values.retain(|_, value| !value.is_null());
        Arguments(values)
    }

    pub fn value(&mut self, name: &str) -> Option<Value> {
        self.0.remove(name)
    }

    fn take<T>(&mut self, name: &str, what: &str, read: impl Fn(&Value) -> Option<T>) -> Result<Option<T>, String> {
        let Some(value) = self.0.remove(name) else { return Ok(None) };
        read(&value).map(Some).ok_or_else(|| format!("{name} must be {what}, not {value}"))
    }

    pub fn text(&mut self, name: &str) -> Result<Option<String>, String> {
        self.take(name, "a text", |v| v.as_str().map(str::to_string))
    }

    pub fn whole(&mut self, name: &str) -> Result<Option<i64>, String> {
        self.take(name, "a whole number", Value::as_i64)
    }

    /// A size or a count
    pub fn count(&mut self, name: &str) -> Result<Option<usize>, String> {
        self.take(name, "a whole number, 0 or more", |v| v.as_u64()?.try_into().ok())
    }

    pub fn seconds(&mut self, name: &str) -> Result<Option<std::time::Duration>, String> {
        const MOST: f64 = 86_400.0;
        self.take(name, "seconds, from 0 to 86400", |v| {
            v.as_f64().filter(|s| (0.0..=MOST).contains(s)).map(std::time::Duration::from_secs_f64)
        })
    }

    pub fn flag(&mut self, name: &str) -> Result<Option<bool>, String> {
        self.take(name, "true or false", Value::as_bool)
    }

    pub fn list(&mut self, name: &str) -> Result<Option<Vec<Value>>, String> {
        self.take(name, "a list", |v| v.as_array().cloned())
    }

    pub fn required<T>(value: Result<Option<T>, String>, name: &str) -> Result<T, String> {
        value?.ok_or_else(|| format!("the argument {name:?} is missing"))
    }

    /// Nothing may be left. Of several, the first by name is told, whatever
    /// order the map keeps (serde_json's depends on a feature other crates
    /// of the workspace turn on).
    pub fn end(self) -> Result<(), String> {
        match self.0.keys().min() {
            None => Ok(()),
            Some(name) => Err(format!("unexpected argument {name:?}")),
        }
    }
}

/// Bytes written in hex, with or without spaces
pub fn parse_hex(text: &str) -> Result<Vec<u8>, String> {
    let digits: Option<Vec<u32>> = text.chars().filter(|c| !c.is_whitespace()).map(|c| c.to_digit(16)).collect();
    let digits = digits.filter(|d| d.len() % 2 == 0).ok_or_else(|| format!("not bytes in hex: {text:?}"))?;
    let (pairs, _) = digits.as_chunks::<2>();
    Ok(pairs.iter().map(|[a, b]| (a << 4 | b) as u8).collect())
}

/// Bytes written in Base64 (RFC 4648, 4)
pub fn parse_base64(text: &str) -> Result<Vec<u8>, String> {
    let wrong = || "not Base64".to_string();
    let content = text.trim_end_matches('=');
    if !text.len().is_multiple_of(4) || text.len() - content.len() > 2 {
        return Err(wrong());
    }
    let mut bytes = Vec::new();
    let (mut bits, mut count) = (0_u32, 0);
    for c in content.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(wrong()),
        };
        (bits, count) = (bits << 6 | u32::from(value), count + 6);
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn arguments_are_checked() {
        let Value::Object(values) = json!({"a": "x", "b": 2, "c": null, "d": 0.5}) else { unreachable!() };
        let mut arguments = Arguments::new(values.clone());
        assert_eq!(arguments.text("a"), Ok(Some("x".into())));
        assert_eq!(arguments.whole("b"), Ok(Some(2)));
        assert_eq!(arguments.text("c"), Ok(None));
        assert_eq!(arguments.seconds("d"), Ok(Some(std::time::Duration::from_millis(500))));
        assert!(arguments.end().is_ok());
        let mut arguments = Arguments::new(values);
        assert!(arguments.whole("a").is_err());
        assert!(arguments.end().unwrap_err().contains("\"b\""));
    }

    #[test]
    fn bytes_are_read() {
        assert_eq!(parse_hex("01 fF00"), Ok(vec![1, 255, 0]));
        assert!(parse_hex("0").is_err() && parse_hex("0g").is_err());
        assert_eq!(parse_base64(""), Ok(vec![]));
        assert_eq!(parse_base64("aGVsbG8="), Ok(b"hello".to_vec()));
        assert_eq!(parse_base64("+/8A"), Ok(vec![0xFB, 0xFF, 0]));
        for wrong in ["aGVsbG8", "a===", "aGV!"] {
            assert!(parse_base64(wrong).is_err(), "{wrong}");
        }
    }
}
