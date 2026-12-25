//! What the core and `bluecaster-hci-open` say to each other. The helper is
//! installed once, with a privilege, and is not replaced with the app: the
//! two can be of different versions, so the first argument is [`PROTOCOL`].
//!
//! - Call: `bluecaster-hci-open <PROTOCOL> <hciN>`, with one end of a Unix
//!   socket pair as its standard input. [`VIRTUAL`] in place of the
//!   controller asks for the node that makes a virtual one.
//! - Answer over that socket: one message of one line ([`Answer`]). With
//!   [`Answer::Opened`] comes one descriptor: the controller's HCI socket, or
//!   the open node.
//! - Exit code: 0 after `Opened`, else 1.

#![forbid(unsafe_code)]

/// Goes up with every change the other side must know of
pub const PROTOCOL: u32 = 1;

/// The helper's file name
pub const PROGRAM: &str = "bluecaster-hci-open";

/// In place of a controller's name: the node of virtual controllers. A
/// helper older than this word answers [`Refusal::BadName`], so
/// [`PROTOCOL`] stays: everything else works with such a helper.
pub const VIRTUAL: &str = "virtual";

/// Longest answer line, with its line end
pub const MAX_ANSWER: usize = 64;

/// N of a controller's name "hciN": "hci" and one to three digits, nothing
/// else and no leading zero
pub fn controller_index(name: &str) -> Option<u16> {
    let digits = name.strip_prefix("hci")?;
    let plain = matches!(digits.len(), 1..=3) && digits.bytes().all(|b| b.is_ascii_digit());
    if !plain || (digits.len() > 1 && digits.starts_with('0')) {
        return None;
    }
    digits.parse().ok()
}

/// What the helper is asked to open
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// The controller of this index
    Controller(u16),
    /// The node of virtual controllers
    Virtual,
}

/// The helper's arguments, without the program's name. `controller`: its
/// name, or [`VIRTUAL`]
pub fn arguments(controller: &str) -> [String; 2] {
    [PROTOCOL.to_string(), controller.to_owned()]
}

/// What such arguments ask for
pub fn parse_arguments<S: AsRef<str>>(arguments: &[S]) -> Result<Request, Refusal> {
    let [version, controller] = arguments else { return Err(Refusal::Protocol) };
    if version.as_ref() != PROTOCOL.to_string() {
        return Err(Refusal::Protocol);
    }
    if controller.as_ref() == VIRTUAL {
        return Ok(Request::Virtual);
    }
    controller_index(controller.as_ref()).map(Request::Controller).ok_or(Refusal::BadName)
}

/// Why the helper did not open the controller
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The helper lacks its privilege (the file capability)
    Permission,
    /// The controller is on, or another program has it
    Busy,
    /// No such controller, or no node of virtual ones
    Missing,
    /// Bluetooth is blocked (airplane mode)
    Blocked,
    /// The system has no Bluetooth
    Unsupported,
    /// The helper and the core are of different versions
    Protocol,
    /// Not a controller's name
    BadName,
    /// Another error of the system (errno; 0: none to tell)
    Other(i32),
}

const WORDS: [(Refusal, &str); 7] = [
    (Refusal::Permission, "permission"),
    (Refusal::Busy, "busy"),
    (Refusal::Missing, "missing"),
    (Refusal::Blocked, "rfkill"),
    (Refusal::Unsupported, "unsupported"),
    (Refusal::Protocol, "protocol"),
    (Refusal::BadName, "name"),
];

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (WORDS.iter().find(|(r, _)| r == self), self) {
            (Some((_, word)), _) => f.write_str(word),
            (None, Refusal::Other(errno)) => write!(f, "system {errno}"),
            (None, _) => f.write_str("system 0"),
        }
    }
}

/// The helper's one message
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The descriptor comes with it
    Opened,
    Refused(Refusal),
}

impl Answer {
    pub fn line(&self) -> String {
        match self {
            Answer::Opened => "ok\n".to_owned(),
            Answer::Refused(why) => format!("error {why}\n"),
        }
    }

    /// None: not an answer of this protocol
    pub fn parse(line: &[u8]) -> Option<Answer> {
        let line = std::str::from_utf8(line).ok()?.strip_suffix('\n')?;
        if line == "ok" {
            return Some(Answer::Opened);
        }
        let why = line.strip_prefix("error ")?;
        if let Some((refusal, _)) = WORDS.iter().find(|(_, word)| *word == why) {
            return Some(Answer::Refused(*refusal));
        }
        Some(Answer::Refused(Refusal::Other(why.strip_prefix("system ")?.parse().ok()?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_controllers_name_is_taken() {
        assert_eq!(controller_index("hci0"), Some(0));
        assert_eq!(controller_index("hci12"), Some(12));
        assert_eq!(controller_index("hci999"), Some(999));
        for bad in ["", "hci", "hci1000", "hci00", "hci01", "hci-1", "hci+1", "hci 1", "hci1 ", "HCI0", "0", "../hci0"]
        {
            assert_eq!(controller_index(bad), None, "{bad:?}");
        }
        assert_eq!(controller_index("hci\u{0661}"), None, "a digit of another script");
    }

    #[test]
    fn arguments_are_the_version_and_the_name() {
        assert_eq!(parse_arguments(&arguments("hci3")), Ok(Request::Controller(3)));
        assert_eq!(parse_arguments(&arguments(VIRTUAL)), Ok(Request::Virtual));
        assert_eq!(controller_index(VIRTUAL), None);
        assert_eq!(parse_arguments(&["1", "eth0"]), Err(Refusal::BadName));
        for bad in [&["2", "hci0"][..], &["01", "hci0"], &["hci0"], &["1", "hci0", "x"], &[]] {
            assert_eq!(parse_arguments(bad), Err(Refusal::Protocol), "{bad:?}");
        }
    }

    #[test]
    fn every_answer_comes_back_as_it_was() {
        let refusals = WORDS.iter().map(|(r, _)| *r).chain([Refusal::Other(22), Refusal::Other(0)]);
        for a in refusals.map(Answer::Refused).chain([Answer::Opened]) {
            let line = a.line();
            assert!(line.len() <= MAX_ANSWER && line.ends_with('\n'));
            assert_eq!(Answer::parse(line.as_bytes()), Some(a));
        }
        for bad in [&b""[..], b"ok", b"ok\nok\n", b"error\n", b"error what\n", b"error system x\n", b"\xFF\n"] {
            assert_eq!(Answer::parse(bad), None, "{bad:?}");
        }
    }
}
