//! The program itself, on a machine with or without Bluetooth. It never gets
//! as far as a controller here: hci999 is not there.
#![cfg(target_os = "linux")]

use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};

use hci_open_proto::{Answer, Refusal};

const PROGRAM: &str = env!("CARGO_BIN_EXE_bluecaster-hci-open");

/// The answer and the exit code
fn run(arguments: &[&str]) -> (Option<Answer>, Option<i32>) {
    let (mut ours, its) = UnixStream::pair().unwrap();
    let status = Command::new(PROGRAM).args(arguments).stdin(Stdio::from(OwnedFd::from(its))).status().unwrap();
    let mut line = Vec::new();
    ours.read_to_end(&mut line).unwrap();
    (Answer::parse(&line), status.code())
}

#[test]
fn it_answers_with_one_line() {
    let refused = |why| (Some(Answer::Refused(why)), Some(1));
    assert_eq!(run(&[]), refused(Refusal::Protocol));
    assert_eq!(run(&["0", "hci0"]), refused(Refusal::Protocol));
    assert_eq!(run(&["1", "hci0", "more"]), refused(Refusal::Protocol));
    assert_eq!(run(&["1", "../hci0"]), refused(Refusal::BadName));
    let (answer, code) = run(&["1", "hci999"]);
    let expected = [Refusal::Permission, Refusal::Missing, Refusal::Unsupported].map(|r| Some(Answer::Refused(r)));
    assert!(expected.contains(&answer), "{answer:?}");
    assert_eq!(code, Some(1));
}

/// Where this user may open the node, or it is not there: an answer either way
#[test]
fn it_answers_for_a_virtual_controller() {
    let (answer, code) = run(&["1", "virtual"]);
    match answer {
        Some(Answer::Opened) => assert_eq!(code, Some(0)),
        Some(Answer::Refused(Refusal::Missing | Refusal::Permission)) => assert_eq!(code, Some(1)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn it_runs_only_on_a_socket() {
    let out = Command::new(PROGRAM).args(["1", "hci999"]).stdin(Stdio::null()).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("started by BlueCaster"));
}
