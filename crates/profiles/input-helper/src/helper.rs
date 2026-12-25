//! The helper process: `bluecaster-core.exe --input-helper <pipe>`.
//!
//! Started by the core (in a service: as SYSTEM in the console session,
//! win_sys::session_launch). It opens the core's pipe, checks that the
//! process serving it is its own parent (held open, so its id cannot be
//! reused), and from then on passes what the core sends to Windows on the
//! input desktop ([`crate::engine`]). It takes nothing from its command
//! line but the pipe's name, which must have the exact form the core
//! makes; no file paths, no flags (the record switch exists in debug
//! builds only).
//!
//! It releases everything it holds and exits when the core closes the
//! pipe or dies, when its parent exits, when the core says Stop, and on
//! any frame that breaks the protocol. It logs nothing (no log file, no
//! console); the core logs the states it reports.
//!
//! The process itself is Windows only (`src/windows/helper_process.rs`);
//! elsewhere [`run`] checks its arguments and exits with code 5.
//!
//! Exit codes: 0 done, 2 bad arguments, 3 refused (not its parent's pipe,
//! or no parent), 4 protocol violation, 5 no interactive window station.

pub use crate::os::helper_process::run;

/// The helper's mode on the command line
pub const HELPER_ARG: &str = "--input-helper";
/// Test switch, debug builds only: `--record <handle>`, an inherited pipe
/// handle the helper writes what it would inject to, instead of calling
/// `SendInput`. A release helper given it exits with code 2.
pub const RECORD_ARG: &str = "--record";
/// Every pipe the core serves for a helper: this, then 32 hex digits of
/// the system's random generator
pub const PIPE_PREFIX: &str = r"\\.\pipe\bluecaster-input-";

pub const EXIT_OK: i32 = 0;
pub const EXIT_ARGS: i32 = 2;
pub const EXIT_REFUSED: i32 = 3;
pub const EXIT_PROTOCOL: i32 = 4;
pub const EXIT_STATION: i32 = 5;

/// The record switch is compiled in
pub const RECORD_AVAILABLE: bool = cfg!(debug_assertions);

/// A pipe name of the form the core makes
pub fn valid_pipe_name(name: &str) -> bool {
    name.strip_prefix(PIPE_PREFIX)
        .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Args {
    pub pipe: String,
    pub record: Option<usize>,
}

/// The arguments after [`HELPER_ARG`]
pub(crate) fn parse(args: &[String]) -> Option<Args> {
    let mut it = args.iter();
    let pipe = it.next().filter(|p| valid_pipe_name(p))?.clone();
    let record = match it.next().map(String::as_str) {
        None => None,
        Some(RECORD_ARG) if RECORD_AVAILABLE => Some(it.next()?.parse().ok().filter(|&n: &usize| n != 0)?),
        Some(_) => return None,
    };
    it.next().is_none().then_some(Args { pipe, record })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_the_cores_pipe_names_are_taken() {
        let good = format!("{PIPE_PREFIX}{}", "0123456789abcdef".repeat(2));
        assert!(valid_pipe_name(&good));
        assert!(!valid_pipe_name(&good.to_uppercase()));
        assert!(!valid_pipe_name(&format!("{good}0")));
        assert!(!valid_pipe_name(r"\\.\pipe\bluecaster-input-..\..\x"));
        assert!(!valid_pipe_name(r"C:\Windows\System32\config\SAM"));
        assert!(!valid_pipe_name(&format!(r"\\server\pipe\bluecaster-input-{}", "a".repeat(32))));
        assert_eq!(parse(&a(&[&good])), Some(Args { pipe: good.clone(), record: None }));
        assert_eq!(parse(&a(&[])), None);
        assert_eq!(parse(&a(&["x"])), None);
        assert_eq!(parse(&a(&[&good, "--verbose"])), None);
        assert_eq!(parse(&a(&[&good, RECORD_ARG])), None);
        assert_eq!(parse(&a(&[&good, RECORD_ARG, "0"])), None);
        assert_eq!(parse(&a(&[&good, RECORD_ARG, "file.txt"])), None);
        let rec = parse(&a(&[&good, RECORD_ARG, "348"]));
        if RECORD_AVAILABLE {
            assert_eq!(rec, Some(Args { pipe: good.clone(), record: Some(348) }));
            assert_eq!(parse(&a(&[&good, RECORD_ARG, "348", "x"])), None);
        } else {
            assert_eq!(rec, None);
        }
        assert_eq!(run(&a(&["nonsense"])), EXIT_ARGS);
        // A handle number that is not an inherited pipe
        if cfg!(windows) && RECORD_AVAILABLE {
            assert_eq!(run(&a(&[&good, RECORD_ARG, "2147483632"])), EXIT_ARGS);
        }
    }
}
