//! The headphones use services of BlueCaster: the one for media players (MCP)
//! and the one for calls (CCP). Players and calls are simulated.

use super::Left;
use super::scripts::{Line, calls, lines, media, missing_in_order, show_calls, text, unfinished};
use crate::regex;

/// What the client of the media player did
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    /// It read everything
    Read,
    /// It played, paused and changed the track
    Control,
    /// It fast forwarded and rewound
    Seek,
    /// It asked for what BlueCaster does not do
    Unsupported,
    /// The title changed while it read it
    LongRead,
    /// It went on after a lost link without asking for notifications again
    Resume,
    /// The simulated player is in the session agent
    Agent,
}

/// What the client of the calls did
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Calls {
    Read,
    /// It accepted a call, and the far end hung up
    Accept,
    /// Two calls that it ended
    Terminate,
    Invalid,
}

/// Of the GATT service, not the player's
const SERVER_FEATURES: u16 = 0x2B3A;
const PLAYER: &str = "BlueCaster test player";
/// Of the simulated track, in 10 ms
const TRACK_LENGTH: i32 = 18000;
/// Play, Pause, Fast Rewind, Fast Forward, Stop, Move Relative, Previous
/// Track and Next Track
const OPERATIONS: u32 = 0x183F;
/// BlueCaster's number for the media player
const CONTENT: u8 = 1;
const PLAYING: u8 = 1;
const PAUSED: u8 = 2;
const SEEKING: u8 = 3;
const SUCCESS: u8 = 1;
const NOT_SUPPORTED: u8 = 2;
const CANNOT_COMPLETE: u8 = 4;
const CHANGED_MEANWHILE: &str = "error 80";
/// The packets of the cases that need long values
const SHORT_MTU: u16 = 64;

fn number(value: &[u8]) -> Option<i32> {
    value.try_into().ok().map(i32::from_le_bytes)
}

/// The values the client read, in order
fn reads(lines: &[Line], uuid: u16) -> Vec<&[u8]> {
    let read = |line| match line {
        &Line::Read(at, Ok(ref value)) if at == uuid => Some(value.as_slice()),
        _ => None,
    };
    lines.iter().filter_map(read).collect()
}

/// The values the client was told
fn told(lines: &[Line], uuid: u16) -> Vec<&[u8]> {
    let told = |line| match line {
        &Line::Told(at, ref value) if at == uuid => Some(value.as_slice()),
        _ => None,
    };
    lines.iter().filter_map(told).collect()
}

/// Each operation and its result; none if it got no proper answer
fn results(lines: &[Line]) -> Vec<(&[u8], Option<u8>)> {
    let result = |line| match line {
        &Line::Asked(media::CONTROL_POINT, ref value, ref answer) => {
            let result = match answer.as_deref() {
                Ok(&[opcode, result]) if value.first() == Some(&opcode) => Some(result),
                _ => None,
            };
            Some((value.as_slice(), result))
        }
        _ => None,
    };
    lines.iter().filter_map(result).collect()
}

/// The commands that reached the simulated player
fn commands(log: &str) -> Vec<String> {
    let line = regex(r"MCP: dry run: ([A-Z_]+(?: -?\d+)?) \(nothing sent to Windows\)");
    line.captures_iter(log).map(|c| c[1].to_string()).collect()
}

/// Every endpoint was enabled for media, with the number of the player
fn check_content(left: &Left) -> Vec<String> {
    let line = regex(r"ASE (\d+) metadata ([0-9a-f]*)");
    let mut failures = Vec::new();
    for (i, sink) in left.sinks.iter().enumerate() {
        let mut enabled = 0;
        for c in line.captures_iter(sink) {
            enabled += 1;
            // Streaming Audio Contexts: Media; CCID List: the player
            let (contexts, content) = ("03020400", format!("0205{CONTENT:02x}"));
            if !c[2].contains(contexts) || !c[2].contains(&content) {
                let name = &left.addresses[i];
                failures.push(format!("{name} ASE {}: enabled with {}, not for media of player 1", &c[1], &c[2]));
            }
        }
        if enabled == 0 {
            failures.push(format!("{}: no ASE was enabled", left.addresses[i]));
        }
    }
    if !left.bluecaster.contains(&format!("Enable metadata: contexts 0x0004, CCID list {CONTENT}")) {
        failures.push("BlueCaster did not log the CCID List of the Enable".into());
    }
    failures
}

fn check_read(lines: &[Line]) -> Vec<String> {
    use media::*;
    let mut failures = Vec::new();
    for (uuid, name, expected) in [
        (PLAYER, "Media Player Name", self::PLAYER.as_bytes().to_vec()),
        (DURATION, "Track Duration", TRACK_LENGTH.to_le_bytes().into()),
        (POSITION, "Track Position", vec![0; 4]),
        (PLAYBACK_SPEED, "Playback Speed", vec![0]),
        (SEEKING_SPEED, "Seeking Speed", vec![0]),
        (STATE, "Media State", vec![PAUSED]),
        (media::OPERATIONS, "Opcodes Supported", self::OPERATIONS.to_le_bytes().into()),
        (CONTROL_ID, "Content Control ID", vec![CONTENT]),
        (SERVER_FEATURES, "Server Supported Features", vec![0]),
    ] {
        let value = reads(lines, uuid).first().copied();
        if value != Some(&expected) {
            failures.push(format!("{name} is {value:02x?}, expected {expected:02x?}"));
        }
    }
    let title = reads(lines, TITLE).first().map(|t| text(t));
    if !title.as_ref().is_some_and(|t| t.starts_with("Test track 1")) {
        failures.push(format!("Track Title is {title:?}"));
    }
    for (uuid, name) in [(TRACK_CHANGED, "Track Changed"), (CONTROL_POINT, "Media Control Point")] {
        if !lines.iter().any(|line| matches!(line, Line::Found { value, .. } if *value == uuid)) {
            failures.push(format!("there is no {name}"));
        }
    }
    let hashes = lines.iter().find_map(|line| match line {
        Line::Hashes { given, made } => Some((given, made)),
        _ => None,
    });
    if hashes.is_none_or(|(given, made)| given != made) {
        failures.push(format!("Database Hash of BlueCaster's GATT server, given and computed: {hashes:?}"));
    }
    failures
}

/// A title of the simulated player without its number
fn tail(title: &str) -> &str {
    title.strip_prefix("Test track ").map_or(title, |t| t.trim_start_matches(|c: char| c.is_ascii_digit()))
}

fn mtu(lines: &[Line]) -> u16 {
    lines.iter().find_map(|line| if let Line::Mtu(mtu) = line { Some(*mtu) } else { None }).unwrap_or_default()
}

fn check_control(log: &str, lines: &[Line]) -> Vec<String> {
    use media::*;
    let mut failures = Vec::new();
    let move_by_15_s: &[u8] = &[0x10, 0xDC, 5, 0, 0];
    let wanted = [&[0x01][..], &[0x02], &[0x31], &[0x30], move_by_15_s, &[0x05]].map(|value| (value, Some(SUCCESS)));
    let results = results(lines);
    if results != wanted {
        failures.push(format!("the player answered {results:02x?}, expected {wanted:02x?}"));
    }
    let commands = commands(log);
    if commands != ["PLAY", "PAUSE", "NEXT_TRACK", "PREVIOUS_TRACK", "MOVE_RELATIVE 1500", "STOP"] {
        failures.push(format!("commands in BlueCaster's log: {commands:?}"));
    }
    if log.contains("media key") || regex(r#"MCP: \w+ -> ""#).is_match(log) {
        failures.push("BlueCaster sent a command to Windows in a dry run".into());
    }
    for (uuid, name, value) in [
        (STATE, "Media State: playing", vec![PLAYING]),
        (STATE, "Media State: paused", vec![PAUSED]),
        (TRACK_CHANGED, "Track Changed", Vec::new()),
        (POSITION, "Track Position: 15 s", 1500_i32.to_le_bytes().into()),
        (POSITION, "Track Position: the start", vec![0; 4]),
        (DURATION, "Track Duration", TRACK_LENGTH.to_le_bytes().into()),
    ] {
        if !told(lines, uuid).contains(&value.as_slice()) {
            failures.push(format!("the client was not told of {name}"));
        }
    }
    if mtu(lines) != SHORT_MTU {
        failures.push(format!("ATT MTU {}, expected {SHORT_MTU}", mtu(lines)));
    }
    let titles = told(lines, TITLE);
    if !titles.iter().any(|title| title.starts_with(b"Test track 2")) {
        failures.push("the client was not told the title of track 2".into());
    }
    let full = reads(lines, TITLE).first().map(|t| text(t)).unwrap_or_default();
    if full.len() < SHORT_MTU.into() {
        failures.push(format!("the title is not a long value: \"{full}\""));
    }
    for title in titles {
        // Cut to what fits, but not within a character
        let fits = title.len() <= usize::from(SHORT_MTU) - 3;
        let whole = std::str::from_utf8(title).is_ok_and(|t| tail(&full).starts_with(tail(t)));
        if !fits || !whole {
            failures.push(format!(
                "title not cut to the packet at a character: {} ({} bytes)",
                text(title),
                title.len()
            ));
        }
    }
    let last = |uuid| reads(lines, uuid).last().copied();
    let title = last(TITLE).map(text).unwrap_or_default();
    let end = (last(STATE), last(POSITION).and_then(number));
    if end != (Some(&[PAUSED]), Some(0)) || !title.starts_with("Test track 1") {
        failures.push(format!("at the end {end:?} \"{title}\", expected paused at the start of track 1"));
    }
    failures
}

/// Fast forward, then back, then Play: each speed told, and none at the end
fn check_seek(log: &str, lines: &[Line]) -> Vec<String> {
    use media::*;
    let mut failures = Vec::new();
    let wanted = [&[0x01][..], &[0x04], &[0x03], &[0x01]].map(|value| (value, Some(SUCCESS)));
    let results = results(lines);
    if results != wanted {
        failures.push(format!("the player answered {results:02x?}, expected {wanted:02x?}"));
    }
    let commands = commands(log);
    if commands != ["PLAY", "FAST_FORWARD", "FAST_REWIND", "PLAY"] {
        failures.push(format!("commands in BlueCaster's log: {commands:?}"));
    }
    for (uuid, name, wanted) in [
        (SEEKING_SPEED, "Seeking Speed", vec![[2], [0xFE], [0]]),
        (STATE, "Media State", vec![[PLAYING], [SEEKING], [PLAYING]]),
    ] {
        let told = told(lines, uuid);
        if told != wanted {
            failures.push(format!("{name} told as {told:02x?}, expected {wanted:02x?}"));
        }
        let last = reads(lines, uuid).last().copied();
        if last != wanted.last().map(|v| &v[..]) {
            failures.push(format!("{name} is {last:02x?} at the end"));
        }
    }
    failures
}

fn check_unsupported(log: &str, lines: &[Line]) -> Vec<String> {
    let mut failures = Vec::new();
    let early = Line::Wrote(media::CONTROL_POINT, vec![0x01], "done".into());
    let subscribed = lines.iter().position(|line| *line == Line::Subscribed);
    if lines.iter().position(|line| *line == early).is_none_or(|at| subscribed.is_none_or(|s| at > s)) {
        failures.push("a write before asking for notifications was refused".into());
    }
    // Its result may still be notified, for the client asks for that right
    // after it
    if !log.contains("MCP: control point PLAY (0x01) -> Success") {
        failures.push("BlueCaster did not carry out the Play written before asking for notifications".into());
    }
    let wanted = [
        (&[0x20][..], Some(NOT_SUPPORTED)),
        (&[0x22], Some(NOT_SUPPORTED)),
        (&[0x77], Some(NOT_SUPPORTED)),
        (&[0x34], Some(NOT_SUPPORTED)),
        (&[0x01, 0x01], Some(CANNOT_COMPLETE)),
    ];
    let results = results(lines);
    if results != wanted {
        failures.push(format!("the player answered {results:02x?}, expected {wanted:02x?}"));
    }
    let commands = commands(log);
    if commands != ["PLAY"] {
        failures.push(format!("BlueCaster carried out {commands:?}, expected only the first Play"));
    }
    failures
}

fn check_resume(left: &Left) -> Vec<String> {
    use media::*;
    let mut failures = Vec::new();
    let (first, second) = (lines(&left.sinks[0], 1), lines(&left.sinks[0], 2));
    if !first.contains(&Line::Subscribed) {
        failures.push("the client did not ask for notifications on the first link".into());
    }
    if second.contains(&Line::Subscribed) {
        failures.push("the client asked for notifications again".into());
    }
    failures.extend(unfinished(&second).map(|why| format!("second link: {why}")));
    if results(&second).first() != Some(&(&[0x01][..], Some(SUCCESS))) {
        failures.push("no result on the new link without asking for notifications again".into());
    }
    if !second.contains(&Line::Awaited(STATE, vec![PLAYING])) {
        failures.push("no Media State on the new link without asking for notifications again".into());
    }
    if !left.bluecaster.contains("LE Audio stream restored") {
        failures.push("the stream was not set up again after the link loss".into());
    }
    failures
}

/// The simulated player ran in the session agent, not in the core
fn check_agent(log: &str) -> Vec<String> {
    let mut failures = Vec::new();
    for (line, why) in [
        (
            "MCP: watching the media session through the session agent (agent 1)",
            "the core did not watch the media session through the agent",
        ),
        (
            "[agent] media: watching the media session (dry run true)",
            "the agent did not watch the media session as a dry run",
        ),
        ("[agent] MCP: dry run: simulated player", "the simulated player did not start in the agent"),
    ] {
        if !log.contains(line) {
            failures.push(why.into());
        }
    }
    let own = |line: &str| line.split_once("MCP: dry run: ").is_some_and(|(before, _)| !before.ends_with("[agent] "));
    if log.lines().any(own) {
        failures.push("the core ran a simulated player itself".into());
    }
    failures
}

pub(super) fn check_media(did: &[Media], left: &Left) -> Vec<String> {
    let log = &left.bluecaster;
    let mut failures = Vec::new();
    if !log.contains(&format!("MCP: GMCS on the PC (CCID {CONTENT}), dry run")) {
        failures.push("BlueCaster did not set up its media player service as a dry run".into());
    }
    failures.extend(check_content(left));
    let lines = lines(&left.sinks[0], 1);
    let whole = [Media::Read, Media::Control, Media::Seek, Media::Unsupported, Media::LongRead];
    if did.iter().any(|what| whole.contains(what)) {
        failures.extend(unfinished(&lines));
        if !lines.contains(&Line::Subscribed) {
            failures.push("the client could not ask for notifications".into());
        }
    }
    for what in did {
        failures.extend(match what {
            Media::Read => check_read(&lines),
            Media::Control => check_control(log, &lines),
            Media::Seek => check_seek(log, &lines),
            Media::Unsupported => check_unsupported(log, &lines),
            Media::LongRead => {
                let mut failures = Vec::new();
                if !lines.contains(&Line::ReadOn(media::TITLE, CHANGED_MEANWHILE.into())) {
                    failures.push("reading on after the title changed did not fail with 80".into());
                }
                if !regex(r"MCP: 0x[0-9a-f]{4} changed during a long read by").is_match(log) {
                    failures.push("BlueCaster did not log the change during the long read".into());
                }
                failures
            }
            Media::Resume => check_resume(left),
            Media::Agent => check_agent(log),
        });
    }
    failures
}

/// The characteristics of the service for calls, and the properties each must
/// have
const CALL_VALUES: [(u16, u8); 16] = {
    use bluecaster_emu_host::gatt_server::property::{NOTIFY as N, READ as R, WRITE as W, WRITE_WITHOUT_RESPONSE as C};
    use calls::*;
    [
        (PROVIDER, R | N),
        (UCI, R),
        (TECHNOLOGY, R | N),
        (SCHEMES, R),
        (SIGNAL, R | N),
        (SIGNAL_INTERVAL, R | W | C),
        (LIST, R | N),
        (CONTROL_ID, R),
        (STATUS, R | N),
        (TARGET, R | N),
        (STATE, R | N),
        (CONTROL_POINT, W | C | N),
        (calls::OPERATIONS, R),
        (TERMINATION, N),
        (INCOMING, R | N),
        (FRIENDLY_NAME, R | N),
    ]
};

const CALLER: &str = r"tel:\+15551234567";
const CALLER_NAME: &str = "BlueCaster test caller with a friendly name longer than one ATT PDU";
const TARGET: &str = r"sip:bluecaster@pc\.example";
const SECOND: &str = r"sip:second\.caller\.with\.a\.long\.address@bluecaster\.example";

/// What the client reads before it does anything
const AT_FIRST: &[&str] = &[
    "read Bearer Provider Name = 'BlueCaster'",
    "read Bearer UCI = 'un000'",
    "read Bearer Technology = 0x04",
    "read Bearer URI Schemes Supported List = 'tel,sip'",
    "read Bearer Signal Strength = 0xff",
    r"read Bearer List Current Calls = \[\] \(0 bytes\)",
    "read Content Control ID = 0x02",
    "read Status Flags = 0x0000",
    r"read Call State = \[\] \(0 bytes\)",
    "read Call Control Point Optional Opcodes = 0x0001",
    "read Incoming Call = none",
    "(?m)^subscribed$",
];
const AT_THE_END: &[&str] = &[r"read Call State = \[\]", r"read Bearer List Current Calls = \[\]", "(?m)^done$"];

impl Calls {
    /// What the client says in order, after what it reads at first
    fn steps(self) -> Vec<String> {
        let cut = &CALLER_NAME[..60];
        let steps: Vec<String> = match self {
            Calls::Read => vec!["read Bearer Signal Strength Reporting Interval = 0x05".into()],
            Calls::Accept => vec![
                // The state before the characteristics of the incoming call
                r"notify Call State \[1 Incoming flags 0x00\]".into(),
                format!("notify Incoming Call Target Bearer URI call 1 '{TARGET}'"),
                // Cut to the packet: the number of the call and 60 bytes
                format!(r"notify Call Friendly Name call 1 '{cut}' \(61 bytes\)"),
                format!("notify Incoming Call call 1 '{CALLER}'"),
                format!("awaited Incoming Call call 1 '{CALLER}'"),
                format!(r"read Bearer List Current Calls = \[1 Incoming flags 0x00 {CALLER}\]"),
                format!("read Incoming Call Target Bearer URI = call 1 '{TARGET}'"),
                format!(r"read Call Friendly Name = call 1 '{CALLER_NAME}' \(68 bytes\)"),
                // After a request: the new state, then the result
                r"notify Call State \[1 Active flags 0x00\]".into(),
                "notify Call Control Point Accept call 1 -> Success".into(),
                r"notify Call State \[1 Locally Held flags 0x00\]".into(),
                "notify Call Control Point Local Hold call 1 -> Success".into(),
                r"notify Call State \[1 Active flags 0x00\]".into(),
                "notify Call Control Point Local Retrieve call 1 -> Success".into(),
                // The far end hangs up
                r"notify Call State \[\]".into(),
                "notify Termination Reason call 1 reason 0x02".into(),
            ],
            Calls::Terminate => vec![
                "awaited Incoming Call call 1".into(),
                "notify Call Control Point Accept call 1 -> Success".into(),
                "awaited Incoming Call call 2".into(),
                format!(
                    r"read Bearer List Current Calls = \[1 Active flags 0x00 {CALLER}, 2 Incoming flags 0x00 {SECOND}\] \(80 bytes\)"
                ),
                format!("read on Bearer List Current Calls -> {CHANGED_MEANWHILE}"),
                "notify Termination Reason call 2 reason 0x06".into(),
                "notify Call Control Point Terminate call 2 -> Success".into(),
                "notify Termination Reason call 1 reason 0x06".into(),
                "notify Call Control Point Terminate call 1 -> Success".into(),
            ],
            Calls::Invalid => [
                "notify Call Control Point Accept call 9 -> Invalid Call Index",
                "notify Call Control Point Terminate call 0 -> Invalid Call Index",
                "notify Call Control Point opcode 0x07 call 0 -> Opcode Not Supported",
                "notify Call Control Point Join call 0 -> Opcode Not Supported",
                "asked 00 -> error 0d",
                "notify Call Control Point Originate call 0 -> Invalid Outgoing URI",
                "notify Call Control Point Originate call 0 -> Invalid Outgoing URI",
                r"notify Call State \[1 Dialing flags 0x01\]",
                "notify Call Control Point Originate call 1 -> Success",
                "notify Call Control Point Accept call 1 -> State Mismatch",
                "notify Call Control Point Local Retrieve call 1 -> State Mismatch",
                r"notify Call State \[1 Alerting flags 0x01\]",
                r"notify Call State \[1 Active flags 0x01\]",
                "notify Call Control Point Local Hold call 1 -> Success",
                "notify Call Control Point Local Retrieve call 1 -> Success",
                "notify Termination Reason call 1 reason 0x06",
                "notify Call Control Point Terminate call 1 -> Success",
                "awaited Termination Reason call 1 reason 0x06",
            ]
            .map(String::from)
            .into(),
        };
        steps
    }

    /// What BlueCaster's log says in order
    fn log(self) -> &'static [&'static str] {
        match self {
            Calls::Accept => &[
                "LE Audio: CCP: client 0x[0-9a-f]{4} subscribed to Call State, simulation starts",
                "LE Audio: CCP: incoming call 1 from",
                r"LE Audio: CCP: call 1 ended \(reason 0x02\)",
            ],
            Calls::Terminate => &["LE Audio: CCP: 0x[0-9a-f]{4} changed during a long read"],
            Calls::Read | Calls::Invalid => &[],
        }
    }
}

pub(super) fn check_calls(did: Calls, left: &Left) -> Vec<String> {
    let lines = lines(&left.sinks[0], 1);
    let mut failures: Vec<String> = unfinished(&lines).into_iter().collect();
    for (uuid, needed) in CALL_VALUES {
        let found = lines.iter().find_map(|line| match line {
            Line::Found { value, properties } if *value == uuid => Some(*properties),
            _ => None,
        });
        if found.is_none_or(|properties| properties & needed != needed) {
            failures.push(format!("characteristic {uuid:04x}: properties {found:02x?}, expected {needed:02x}"));
        }
    }
    let shown = show_calls(&lines);
    let mut order: Vec<String> = AT_FIRST.iter().map(|line| line.to_string()).collect();
    order.extend(did.steps());
    order.extend(AT_THE_END.iter().map(|line| line.to_string()));
    failures.extend(missing_in_order(&shown, &order, "sink.log"));
    if matches!(did, Calls::Accept | Calls::Terminate) && mtu(&lines) != SHORT_MTU {
        failures.push(format!("ATT MTU {}, expected {SHORT_MTU}", mtu(&lines)));
    }
    // The list of two calls has 80 bytes, a packet 61
    let cut =
        format!(r"notify Bearer List Current Calls \[1 Active flags 0x00 {CALLER}, truncated item\] \(61 bytes\)");
    if did == Calls::Terminate && !regex(&cut).is_match(&shown) {
        failures.push("the client was not told the start of the long list of calls".into());
    }
    let order: Vec<String> = did.log().iter().map(|line| line.to_string()).collect();
    failures.extend(missing_in_order(&left.bluecaster, &order, "bluecaster.log"));
    let failed = |line: &&str| line.contains("LE Audio: CCP: simulation") && line.contains("failed");
    failures.extend(left.bluecaster.lines().filter(failed).map(|line| format!("bluecaster.log: {line}")));
    failures
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::Late;

    const MEDIA: &str = include_str!("fixtures/mcp-control.txt");
    const CALLS: &str = include_str!("fixtures/ccp-terminate.txt");

    fn left(bluecaster: &str, sink: &str) -> Left {
        let addresses = vec!["00:A2:D0:00:00:12".into()];
        Left { bluecaster: bluecaster.into(), sinks: vec![sink.into()], addresses, late: Late::default() }
    }

    fn media_log() -> String {
        let commands = ["PLAY", "PAUSE", "NEXT_TRACK", "PREVIOUS_TRACK", "MOVE_RELATIVE 1500", "STOP"];
        let commands = commands.map(|c| format!("MCP: dry run: {c} (nothing sent to Windows)\n")).concat();
        format!("MCP: GMCS on the PC (CCID 1), dry run\nEnable metadata: contexts 0x0004, CCID list 1\n{commands}")
    }

    fn media(did: &[Media], log: &str, sink: &str) -> Vec<String> {
        check_media(did, &left(log, sink))
    }

    #[test]
    fn a_player_that_does_something_else_fails() {
        // A checkout on Windows may have other line ends
        let good = MEDIA.replace("\r\n", "\n");
        let control = |sink: &str| media(&[Media::Control], &media_log(), sink);
        assert_eq!(control(MEDIA), Vec::<String>::new());
        for (from, to, failures) in [
            // A command that failed, or reached nobody
            ("asked 2ba4 31 -> 3101", "asked 2ba4 31 -> 3104", 1),
            ("asked 2ba4 02 -> 0201", "asked 2ba4 02 -> nothing", 1),
            ("told 2ba3 01", "told 2ba3 02", 1),
            ("told 2b96", "told 2b95", 1),
            ("told 2b99 dc050000", "told 2b99 dc060000", 1),
            // Half a character at the end of both titles
            ("c39c6e\n", "c39c6ec3\n", 2),
            ("MTU 64", "MTU 247", 1),
            ("client 1: done", "client 1: failed: the link is gone", 1),
            ("client 1: subscribed", "", 1),
            // Enabled for something else, or without the player. It is told twice
            ("03020400020501", "03020200020501", 2),
            ("03020400020501", "03020400", 2),
        ] {
            assert!(good.contains(from), "{from}");
            let found = control(&good.replace(from, to));
            assert_eq!(found.len(), failures, "{from}: {found:?}");
        }
        for (from, to) in [("PLAY ", "STOP "), ("dry run: STOP", "media key STOP"), ("CCID list 1", "CCID list 2")] {
            let log = media_log().replacen(from, to, 1);
            assert!(!media(&[Media::Control], &log, MEDIA).is_empty(), "{from}");
        }
    }

    #[test]
    fn a_player_that_seeks_at_no_speed_fails() {
        let log = "MCP: GMCS on the PC (CCID 1), dry run\nEnable metadata: contexts 0x0004, CCID list 1\n\
                   MCP: dry run: PLAY (nothing sent to Windows)\nMCP: dry run: FAST_FORWARD (nothing sent to Windows)\n\
                   MCP: dry run: FAST_REWIND (nothing sent to Windows)\nMCP: dry run: PLAY (nothing sent to Windows)\n";
        let steps = [
            "subscribed",
            "asked 2ba4 01 -> 0101",
            "told 2ba3 01",
            "asked 2ba4 04 -> 0401",
            "told 2ba3 03",
            "told 2b9b 02",
            "asked 2ba4 03 -> 0301",
            "told 2b9b fe",
            "asked 2ba4 01 -> 0101",
            "told 2ba3 01",
            "told 2b9b 00",
            "read 2ba3 -> 01",
            "read 2b9b -> 00",
            "done",
        ];
        let sink = steps.map(|step| format!("x: client 1: {step}\n")).concat() + "x: ASE 1 metadata 03020400020501\n";
        let seek = |sink: &str| media(&[Media::Seek], log, sink);
        assert_eq!(seek(&sink), Vec::<String>::new());
        for (from, to) in [
            ("told 2b9b fe", "told 2b9b 02"),
            ("told 2ba3 03", "told 2ba3 01"),
            ("read 2b9b -> 00", "read 2b9b -> fe"),
            ("-> 0301", "-> 0302"),
        ] {
            assert_eq!(seek(&sink.replace(from, to)).len(), 1, "{from}");
        }
    }

    #[test]
    fn the_values_of_the_player_are_compared() {
        let features = format!("{MEDIA}x: client 1: read 2b3a -> 00\n");
        let sink = format!("{features}x: client 1: database hash 01, computed 01\n");
        let read = |sink: &str| media(&[Media::Read], &media_log(), sink);
        assert_eq!(read(&sink), Vec::<String>::new());
        assert_eq!(read(&features).len(), 1, "no hash");
        for (from, to) in [
            ("computed 01", "computed 02"),
            ("read 2b98 -> 50460000", "read 2b98 -> ffffffff"),
            ("read 2ba5 -> 3f180000", "read 2ba5 -> 33180000"),
            ("read 2bba -> 01", "read 2bba -> error 0e"),
            ("read 2b3a -> 00", "read 2b3b -> 00"),
            ("found 2b96", "found 2b95"),
        ] {
            assert!(sink.contains(from), "{from}");
            assert_eq!(read(&sink.replace(from, to)).len(), 1, "{from}");
        }
    }

    #[test]
    fn no_case_of_the_player_passes_for_another() {
        for did in [Media::Read, Media::Seek, Media::Unsupported, Media::LongRead, Media::Resume, Media::Agent] {
            assert!(!media(&[did], &media_log(), MEDIA).is_empty(), "{did:?}");
        }
        let race = "x: client 1: subscribed\nx: client 1: read on 2b97 -> error 80\nx: client 1: done\n\
                    x: ASE 1 metadata 03020400020501\n";
        let log = format!("{}MCP: 0x0012 changed during a long read by 0x0001", media_log());
        assert_eq!(media(&[Media::LongRead], &log, race), Vec::<String>::new());
        assert_eq!(media(&[Media::LongRead], &log, &race.replace("error 80", "40 bytes")).len(), 1);
    }

    #[test]
    fn the_headphones_keep_their_notifications() {
        let sink = "x: ASE 1 metadata 03020400020501\nx: client 1: subscribed\nx: client 2: asked 2ba4 01 -> 0101\n\
                    x: client 2: awaited 2ba3 -> 01\nx: client 2: done\n";
        let log = format!("{}LE Audio stream restored", media_log());
        let resume = |sink: &str| media(&[Media::Resume], &log, sink);
        assert_eq!(resume(sink), Vec::<String>::new());
        assert_eq!(resume(&sink.replace("-> 0101", "-> nothing")).len(), 1);
        assert_eq!(resume(&sink.replace("awaited 2ba3 -> 01", "")).len(), 1);
        assert_eq!(resume(&format!("{sink}x: client 2: subscribed\n")).len(), 1);
    }

    #[test]
    fn a_player_in_the_core_is_not_one_in_the_agent() {
        let log = "MCP: watching the media session through the session agent (agent 1)\n\
                   [agent] media: watching the media session (dry run true)\n[agent] MCP: dry run: simulated player";
        assert_eq!(check_agent(log), Vec::<String>::new());
        assert_eq!(check_agent(&format!("{log}\nINFO MCP: dry run: PLAY")).len(), 1);
        assert_eq!(check_agent(&log.replace("(agent 1)", "")).len(), 1);
    }

    #[test]
    fn a_call_that_goes_another_way_fails() {
        let log = "LE Audio: CCP: 0x0040 changed during a long read";
        let calls = |sink: &str| check_calls(Calls::Terminate, &left(log, sink));
        assert_eq!(calls(CALLS), Vec::<String>::new());
        for (from, to) in [
            ("found 2bc0 with properties 10", "found 2bc0 with properties 02"),
            ("read on 2bb9 -> error 80", "read on 2bb9 -> 20 bytes"),
            // The far end hung up, not the headphones
            ("told 2bc0 0106", "told 2bc0 0102"),
            ("told 2bbe 010100", "told 2bbe 010104"),
            ("read 2bbf -> 0100", "read 2bbf -> 0000"),
            ("client 1: MTU 64", "client 1: MTU 247"),
            ("client 1: done", "client 1: failed: no notification of 2bc0"),
        ] {
            assert!(CALLS.contains(from), "{from}");
            assert!(!calls(&CALLS.replace(from, to)).is_empty(), "{from}");
        }
        assert_eq!(check_calls(Calls::Terminate, &left("", CALLS)).len(), 1);
        for did in [Calls::Read, Calls::Accept, Calls::Invalid] {
            assert!(!check_calls(did, &left(log, CALLS)).is_empty(), "{did:?}");
        }
    }
}
