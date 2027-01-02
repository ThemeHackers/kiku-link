//! The core's balloons on Linux, with a desktop of the test's own on a D-Bus
//! of its own. [`LocalHost`] runs in another process, whose session has that
//! bus: the real desktop shows nothing.

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::io::Read as _;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use linux_sys::test_bus::{Bus, answer, member, service, unknown};
use session_host::LocalHost;
use session_host::prelude::*;
use session_host::shell::BalloonModel;
use zbus::OwnedVariant;

const SOON: Duration = Duration::from_secs(10);

type Notify = (String, u32, String, String, String, Vec<String>, HashMap<String, OwnedVariant>, i32);

#[test]
fn balloons_are_notifications_of_the_desktop() {
    let Some(bus) = Bus::start() else { return };
    let (tx, shown) = mpsc::channel();
    let _desktop = service(&bus, "org.freedesktop.Notifications", move |call| {
        Some(match member(call).as_str() {
            "GetCapabilities" => answer(call, &["body", "actions"].as_slice()),
            "Notify" => {
                let (_, _, _, summary, body, actions, ..) = call.body().deserialize::<Notify>().unwrap();
                tx.send((summary, body, actions.len())).unwrap();
                answer(call, &1u32)
            }
            _ => unknown(call),
        })
    });
    // It ends with its input
    let mut host = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "host", "--ignored"])
        .env("DBUS_SESSION_BUS_ADDRESS", bus.address())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let got: Vec<_> = (0..3).map(|_| shown.recv_timeout(SOON)).collect();
    drop(host.stdin.take());
    assert!(host.wait().unwrap().success());
    let expected = [
        ("X connected", "LDAC\n990 kbps", 0),
        ("X: battery low (10%)", "", 0),
        // A click opens a web page, and nothing else
        ("Update", "Click", 2),
    ];
    assert_eq!(got, expected.map(|(summary, body, actions)| Ok((summary.to_owned(), body.to_owned(), actions))));
}

#[test]
#[ignore = "run by the test above, in a session of its own"]
fn host() {
    let show = |title: &str, text: &str, url: Option<&str>| {
        let balloon = BalloonModel { title: title.into(), text: text.into(), url: url.map(str::to_owned) };
        assert!(LocalHost.show_balloon(&balloon));
    };
    show("X connected", "LDAC\n990 kbps", Some("file:///etc/passwd"));
    show("", "X: battery low (10%)", None);
    show("Update", "Click", Some("https://example.com"));
    std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
}
