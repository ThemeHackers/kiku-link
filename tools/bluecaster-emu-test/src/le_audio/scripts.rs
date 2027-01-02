//! What the headphones do as a client of BlueCaster's services for media
//! players and calls: from the options in the table of cases to the
//! steps of `bluecaster-emu-le-headset`, and its lines back.

use std::fmt::Write;

use crate::regex;

/// The Generic Media Control Service (MCS 1.0) and its characteristics
pub mod media {
    pub const SERVICE: u16 = 0x1849;
    pub const PLAYER: u16 = 0x2B93;
    pub const TRACK_CHANGED: u16 = 0x2B96;
    pub const TITLE: u16 = 0x2B97;
    pub const DURATION: u16 = 0x2B98;
    pub const POSITION: u16 = 0x2B99;
    pub const PLAYBACK_SPEED: u16 = 0x2B9A;
    pub const SEEKING_SPEED: u16 = 0x2B9B;
    pub const STATE: u16 = 0x2BA3;
    pub const CONTROL_POINT: u16 = 0x2BA4;
    pub const OPERATIONS: u16 = 0x2BA5;
    pub const CONTROL_ID: u16 = 0x2BBA;
}

/// The Generic Telephone Bearer Service (TBS 1.0) and its characteristics
pub mod calls {
    pub const SERVICE: u16 = 0x184C;
    pub const PROVIDER: u16 = 0x2BB3;
    pub const UCI: u16 = 0x2BB4;
    pub const TECHNOLOGY: u16 = 0x2BB5;
    pub const SCHEMES: u16 = 0x2BB6;
    pub const SIGNAL: u16 = 0x2BB7;
    pub const SIGNAL_INTERVAL: u16 = 0x2BB8;
    pub const LIST: u16 = 0x2BB9;
    pub const CONTROL_ID: u16 = 0x2BBA;
    pub const STATUS: u16 = 0x2BBB;
    pub const TARGET: u16 = 0x2BBC;
    pub const STATE: u16 = 0x2BBD;
    pub const CONTROL_POINT: u16 = 0x2BBE;
    pub const OPERATIONS: u16 = 0x2BBF;
    pub const TERMINATION: u16 = 0x2BC0;
    pub const INCOMING: u16 = 0x2BC1;
    pub const FRIENDLY_NAME: u16 = 0x2BC2;
}

/// Play, Next Track and Previous Track
const PLAY: u8 = 0x01;
const NEXT: u8 = 0x31;
const PREVIOUS: u8 = 0x30;

/// `--mcp-client` and what goes with it
#[derive(Debug, Default)]
pub struct Media<'a> {
    pub operations: &'a str,
    /// Play before it asked for notifications
    pub unsubscribed: bool,
    pub race: bool,
    pub hash: bool,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn bytes(digits: &str) -> Option<Vec<u8>> {
    let byte = |i| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok();
    (0..digits.len()).step_by(2).map(byte).collect()
}

/// An operation of `--mcp-ops`, and whether it wants a response
fn operation(text: &str) -> Result<(Vec<u8>, bool), String> {
    let (text, response) = text.strip_suffix('!').map_or((text, false), |text| (text, true));
    let wrong = || format!("{text}: no operation of a media player");
    if let Some(raw) = text.strip_prefix("raw:") {
        return Ok((bytes(raw).ok_or_else(wrong)?, response));
    }
    let (name, argument) = text.split_once(':').map_or((text, None), |(name, argument)| (name, Some(argument)));
    let opcode = match name {
        "play" => PLAY,
        "pause" => 0x02,
        "fast-rewind" => 0x03,
        "fast-forward" => 0x04,
        "prev-segment" => 0x20,
        "stop" => 0x05,
        "move-relative" => 0x10,
        "first-segment" => 0x22,
        "prev" => PREVIOUS,
        "next" => NEXT,
        "goto-track" => 0x34,
        _ => name.strip_prefix("0x").and_then(|n| u8::from_str_radix(n, 16).ok()).ok_or_else(wrong)?,
    };
    let mut value = vec![opcode];
    if let Some(argument) = argument {
        value.extend(argument.parse::<i32>().map_err(|_| wrong())?.to_le_bytes());
    }
    Ok((value, response))
}

impl Media<'_> {
    pub fn script(&self) -> Result<String, String> {
        use media::*;
        let ask = |step: &str, value: &[u8]| format!("{step}:{CONTROL_POINT:04x}:{}", hex(value));
        // The player may be in the session agent, which starts together with
        // BlueCaster
        let mut steps = vec!["sleep:1.5".to_string()];
        steps.extend(self.hash.then(|| "hash".into()));
        steps.push("read".into());
        steps.extend(self.unsubscribed.then(|| ask("write", &[PLAY])));
        steps.push("subscribe".into());
        if self.race {
            steps.push(format!("race:{TITLE:04x}:{CONTROL_POINT:04x}:{NEXT:02x}"));
            steps.push(ask("ask", &[PREVIOUS]));
        }
        for text in self.operations.split(',').filter(|text| !text.is_empty()) {
            let (value, response) = operation(text)?;
            steps.push(ask(if response { "ask" } else { "tell" }, &value));
            // For the notifications that follow
            steps.push("sleep:0.3".into());
        }
        steps.extend([POSITION, STATE, TITLE].map(|value| format!("read:{value:04x}")));
        Ok(format!("{SERVICE:04x}/{}", steps.join(",")))
    }
}

/// On a later link: the notifications come without being asked for again
pub fn media_again() -> String {
    use media::*;
    let ask = |opcode| format!("ask:{CONTROL_POINT:04x}:{opcode}");
    format!("{SERVICE:04x}/sleep:0.5,{},await:{STATE:04x},{}", ask("01"), ask("02"))
}

/// `--ccp-ops`. "The call" of the steps is the last that came in or went out;
/// BlueCaster numbers them from 1
pub fn call_script(operations: &str) -> Result<String, String> {
    use calls::*;
    let mut steps = vec!["read".to_string(), format!("subscribe:{STATE:04x}")];
    let mut calls = 0;
    let read = |value: u16| format!("read:{value:04x}");
    let ask = |value: &[u8]| format!("ask:{CONTROL_POINT:04x}:{}", hex(value));
    for step in operations.split(',').filter(|step| !step.is_empty()) {
        let wrong = || format!("{step}: no step of a call client");
        let (name, argument) = step.split_once(':').map_or((step, None), |(name, argument)| (name, Some(argument)));
        let call = argument.map_or(Ok(calls), str::parse::<u8>).map_err(|_| wrong());
        match (name, argument) {
            ("wait-incoming", None) => {
                calls += 1;
                steps.push(format!("await:{INCOMING:04x}"));
            }
            ("accept", _) => steps.push(ask(&[0, call?])),
            ("terminate", _) => steps.push(ask(&[1, call?])),
            ("hold", _) => steps.push(ask(&[2, call?])),
            ("retrieve", _) => steps.push(ask(&[3, call?])),
            ("originate", Some(uri)) => {
                // The others are refused
                calls += u8::from(uri.starts_with("tel:") || uri.starts_with("sip:"));
                steps.push(ask(&[&[4], uri.as_bytes()].concat()));
            }
            ("raw", Some(raw)) => steps.push(ask(&bytes(raw).ok_or_else(wrong)?)),
            ("wait-end", None) => steps.push(format!("await:{TERMINATION:04x}")),
            ("read-calls", None) => steps.extend([STATE, LIST, INCOMING, TARGET, FRIENDLY_NAME].map(read)),
            ("read-race", None) => {
                steps.push(format!("race:{LIST:04x}:{CONTROL_POINT:04x}:{}", hex(&[2, calls])));
            }
            ("interval", Some(seconds)) => {
                let seconds = seconds.parse().map_err(|_| wrong())?;
                steps.push(format!("write:{SIGNAL_INTERVAL:04x}:{}", hex(&[seconds])));
                steps.push(read(SIGNAL_INTERVAL));
            }
            ("sleep", Some(seconds)) => steps.push(format!("sleep:{seconds}")),
            _ => return Err(wrong()),
        }
    }
    steps.extend([STATE, LIST].map(read));
    Ok(format!("{SERVICE:04x}/{}", steps.join(",")))
}

/// A value, or what came instead of it
pub type Answer = Result<Vec<u8>, String>;

/// What the client on one link said
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Mtu(u16),
    Found {
        value: u16,
        properties: u8,
    },
    Hashes {
        given: String,
        made: String,
    },
    Read(u16, Answer),
    Subscribed,
    Wrote(u16, Vec<u8>, String),
    Asked(u16, Vec<u8>, Answer),
    Awaited(u16, Vec<u8>),
    /// The rest of a long value whose start was read before a change
    ReadOn(u16, String),
    Told(u16, Vec<u8>),
    Failed(String),
    Done,
}

/// The lines of the client on this link. `link`: its number
pub fn lines(log: &str, link: u32) -> Vec<Line> {
    let prefix = format!(": client {link}: ");
    log.lines().filter_map(|line| line.split_once(&prefix)).filter_map(|(_, line)| parse(line.trim_end())).collect()
}

fn parse(line: &str) -> Option<Line> {
    let uuid = |text: &str| u16::from_str_radix(text, 16).ok();
    let answer = |text: &str| match text.is_empty() {
        true => Ok(Vec::new()),
        false => bytes(text).ok_or_else(|| text.to_string()),
    };
    if let Some(why) = line.strip_prefix("failed: ") {
        return Some(Line::Failed(why.into()));
    }
    let (asked, result) = line.split_once(" ->").map_or((line, ""), |(asked, result)| (asked, result.trim_start()));
    Some(match asked.split(' ').collect::<Vec<_>>()[..] {
        ["MTU", mtu] => Line::Mtu(mtu.parse().ok()?),
        ["found", value, "with", "properties", properties] => {
            Line::Found { value: uuid(value)?, properties: u8::from_str_radix(properties, 16).ok()? }
        }
        ["database", "hash", given, "computed", made] => {
            Line::Hashes { given: given.trim_end_matches(',').into(), made: made.into() }
        }
        ["read", value] => Line::Read(uuid(value)?, answer(result)),
        ["read", "on", value] => Line::ReadOn(uuid(value)?, result.into()),
        ["subscribed"] => Line::Subscribed,
        ["wrote", value, data] => Line::Wrote(uuid(value)?, bytes(data)?, result.into()),
        ["asked", value, data] => Line::Asked(uuid(value)?, bytes(data)?, answer(result)),
        ["awaited", value] => Line::Awaited(uuid(value)?, bytes(result)?),
        ["told", value, data] => Line::Told(uuid(value)?, bytes(data)?),
        // An empty value leaves nothing behind its name
        ["told", value] => Line::Told(uuid(value)?, Vec::new()),
        ["done"] => Line::Done,
        _ => return None,
    })
}

/// None: it did everything
pub fn unfinished(lines: &[Line]) -> Option<String> {
    let failed = lines.iter().find_map(|line| if let Line::Failed(why) = line { Some(why) } else { None });
    match failed {
        Some(why) => Some(format!("the client of BlueCaster's service failed: {why}")),
        None if lines.contains(&Line::Done) => None,
        None => Some("the client of BlueCaster's service did not finish".into()),
    }
}

pub fn text(value: &[u8]) -> String {
    String::from_utf8_lossy(value).into_owned()
}

/// The first of these lines that are missing, each looked for after the one
/// before
pub fn missing_in_order(log: &str, patterns: &[String], place: &str) -> Vec<String> {
    let (mut from, mut failures) = (0, Vec::new());
    for pattern in patterns {
        match regex(pattern).find_at(log, from) {
            Some(found) => from = found.end(),
            None => failures.push(format!("{place}: missing (in order) \"{pattern}\"")),
        }
    }
    failures
}

/// A call: its number, its state and its flags
fn call([number, state, flags]: [u8; 3]) -> String {
    const STATES: [&str; 7] =
        ["Incoming", "Dialing", "Alerting", "Active", "Locally Held", "Remotely Held", "Locally and Remotely Held"];
    let state = STATES.get(usize::from(state)).copied().unwrap_or("?");
    format!("{number} {state} flags 0x{flags:02x}")
}

fn call_list(value: &[u8]) -> String {
    let (mut calls, mut left) = (Vec::new(), value);
    while let [length, rest @ ..] = left {
        let Some((item, after)) = rest.split_at_checked((*length).into()) else {
            calls.push("truncated item".into());
            break;
        };
        let Some((head, uri)) = item.split_first_chunk() else {
            calls.push("malformed item".into());
            break;
        };
        calls.push(format!("{} {}", call(*head), text(uri)));
        left = after;
    }
    calls.join(", ")
}

/// A value of the service for calls, as people read it
pub fn show_call_value(uuid: u16, value: &[u8]) -> String {
    use calls::*;
    const OPERATION: [&str; 6] = ["Accept", "Terminate", "Local Hold", "Local Retrieve", "Originate", "Join"];
    const RESULT: [&str; 7] = [
        "Success",
        "Opcode Not Supported",
        "Operation Not Possible",
        "Invalid Call Index",
        "State Mismatch",
        "Lack Of Resources",
        "Invalid Outgoing URI",
    ];
    let named = |names: &[&str], n: u8, other: &str| {
        names.get(usize::from(n)).map_or_else(|| format!("{other}0x{n:02x}"), |name| name.to_string())
    };
    match (uuid, value) {
        (PROVIDER | UCI | SCHEMES, _) => format!("'{}'", text(value)),
        (TECHNOLOGY | SIGNAL | SIGNAL_INTERVAL | CONTROL_ID, [n]) => format!("0x{n:02x}"),
        (STATUS | OPERATIONS, [low, high]) => format!("0x{high:02x}{low:02x}"),
        (LIST, _) => format!("[{}]", call_list(value)),
        (STATE, _) => format!("[{}]", value.as_chunks().0.iter().map(|c| call(*c)).collect::<Vec<_>>().join(", ")),
        (TARGET | INCOMING | FRIENDLY_NAME, []) => "none".into(),
        (TARGET | INCOMING | FRIENDLY_NAME, [number, rest @ ..]) => format!("call {number} '{}'", text(rest)),
        (TERMINATION, [number, reason]) => format!("call {number} reason 0x{reason:02x}"),
        (CONTROL_POINT, [opcode, number, result]) => {
            format!("{} call {number} -> {}", named(&OPERATION, *opcode, "opcode "), named(&RESULT, *result, ""))
        }
        _ => hex(value),
    }
}

pub fn call_value_name(uuid: u16) -> &'static str {
    use calls::*;
    match uuid {
        PROVIDER => "Bearer Provider Name",
        UCI => "Bearer UCI",
        TECHNOLOGY => "Bearer Technology",
        SCHEMES => "Bearer URI Schemes Supported List",
        SIGNAL => "Bearer Signal Strength",
        SIGNAL_INTERVAL => "Bearer Signal Strength Reporting Interval",
        LIST => "Bearer List Current Calls",
        CONTROL_ID => "Content Control ID",
        STATUS => "Status Flags",
        TARGET => "Incoming Call Target Bearer URI",
        STATE => "Call State",
        CONTROL_POINT => "Call Control Point",
        OPERATIONS => "Call Control Point Optional Opcodes",
        TERMINATION => "Termination Reason",
        INCOMING => "Incoming Call",
        FRIENDLY_NAME => "Call Friendly Name",
        _ => "another value",
    }
}

/// The lines of the client of the service for calls, as people read them
pub fn show_calls(lines: &[Line]) -> String {
    let mut out = String::new();
    for line in lines {
        let shown = |uuid: u16, value: &Answer| match value {
            Ok(value) => format!("{} ({} bytes)", show_call_value(uuid, value), value.len()),
            Err(error) => error.clone(),
        };
        let line = match line {
            Line::Read(uuid, value) => format!("read {} = {}", call_value_name(*uuid), shown(*uuid, value)),
            Line::ReadOn(uuid, result) => format!("read on {} -> {result}", call_value_name(*uuid)),
            Line::Subscribed => "subscribed".into(),
            Line::Wrote(uuid, value, result) => format!("wrote {} {} -> {result}", call_value_name(*uuid), hex(value)),
            Line::Asked(uuid, value, answer) => {
                format!("asked {} -> {}", hex(value), shown(*uuid, answer))
            }
            Line::Awaited(uuid, value) => {
                format!("awaited {} {}", call_value_name(*uuid), show_call_value(*uuid, value))
            }
            Line::Told(uuid, value) => {
                format!("notify {} {}", call_value_name(*uuid), shown(*uuid, &Ok(value.clone())))
            }
            Line::Done => "done".into(),
            Line::Mtu(_) | Line::Found { .. } | Line::Hashes { .. } | Line::Failed(_) => continue,
        };
        let _ = writeln!(out, "{line}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_become_steps() {
        let media = Media { operations: "play,pause!,move-relative:1500,raw:0101", ..Media::default() };
        assert_eq!(
            media.script().unwrap(),
            "1849/sleep:1.5,read,subscribe,tell:2ba4:01,sleep:0.3,ask:2ba4:02,sleep:0.3,tell:2ba4:10dc050000,\
             sleep:0.3,tell:2ba4:0101,sleep:0.3,read:2b99,read:2ba3,read:2b97"
        );
        assert!(Media { operations: "rewind", ..Media::default() }.script().is_err());
        assert_eq!(
            call_script("wait-incoming,accept,terminate:9,originate:x:1,hold,originate:tel:1,hold,interval:5").unwrap(),
            "184c/read,subscribe:2bbd,await:2bc1,ask:2bbe:0001,ask:2bbe:0109,ask:2bbe:04783a31,ask:2bbe:0201,\
             ask:2bbe:0474656c3a31,ask:2bbe:0202,write:2bb8:05,read:2bb8,read:2bbd,read:2bb9"
        );
        for wrong in ["accept:x", "wait", "raw:0", "interval"] {
            assert!(call_script(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn lines_are_read() {
        let log = "\
BlueCaster LE: client 1: MTU 64
BlueCaster LE: client 1: found 2ba4 with properties 1c
BlueCaster LE: client 1: database hash 00ff, computed 00ff
BlueCaster LE: client 1: read 2bbd ->
BlueCaster LE: client 1: read 2b97 -> error 80
BlueCaster LE: client 1: told 2bbd
BlueCaster LE: client 1: asked 2ba4 01 -> 0101
BlueCaster LE: client 1: asked 2ba4 02 -> nothing
BlueCaster LE: client 1: read on 2b97 -> error 80
BlueCaster LE: client 2: done
";
        let first = lines(log, 1);
        let expected = [
            Line::Mtu(64),
            Line::Found { value: 0x2BA4, properties: 0x1C },
            Line::Hashes { given: "00ff".into(), made: "00ff".into() },
            Line::Read(0x2BBD, Ok(vec![])),
            Line::Read(0x2B97, Err("error 80".into())),
            Line::Told(0x2BBD, vec![]),
            Line::Asked(0x2BA4, vec![1], Ok(vec![1, 1])),
            Line::Asked(0x2BA4, vec![2], Err("nothing".into())),
            Line::ReadOn(0x2B97, "error 80".into()),
        ];
        assert_eq!(first, expected);
        assert!(unfinished(&first).is_some() && unfinished(&lines(log, 2)).is_none());
        assert!(unfinished(&[Line::Done, Line::Failed("x".into())]).is_some());
    }

    #[test]
    fn calls_are_shown() {
        for (uuid, value, shown) in [
            (calls::LIST, &b"\x09\x01\x03\x00tel:12"[..], "[1 Active flags 0x00 tel:12]"),
            (calls::LIST, b"\x08\x01\x03\x00tel:1\x09\x02", "[1 Active flags 0x00 tel:1, truncated item]"),
            (calls::STATE, &[1, 4, 1], "[1 Locally Held flags 0x01]"),
            (calls::CONTROL_POINT, &[5, 0, 1], "Join call 0 -> Opcode Not Supported"),
            (calls::CONTROL_POINT, &[7, 0, 1], "opcode 0x07 call 0 -> Opcode Not Supported"),
            (calls::INCOMING, b"\x01tel:1", "call 1 'tel:1'"),
            (calls::INCOMING, b"", "none"),
            (calls::STATUS, &[2, 1], "0x0102"),
        ] {
            assert_eq!(show_call_value(uuid, value), shown);
        }
    }

    #[test]
    fn the_order_counts() {
        let patterns = ["a", "b"].map(String::from);
        assert!(missing_in_order("a\nb", &patterns, "log").is_empty());
        assert_eq!(missing_in_order("b\na", &patterns, "log").len(), 1);
    }
}
