//! The measuring receiver on an adapter of the system: it takes the adapter
//! while the system uses it, and gives it back.

use std::path::Path;
use std::time::Duration;

use super::CONTROLLERS;
use super::usb::{Kind, UsbAdapter};
use crate::os::{TURN_OFF, TURN_ON, switch};
use crate::process::{Command, wait_for};
use crate::receiver::{How, ReceiverCase, stream};
use crate::stage::{Outcome, Stage};
use crate::{BLUECASTER_ADDRESS, SINK_ADDRESS};

const CASE: ReceiverCase = ReceiverCase { codec: "sbc", said: "SBC", how: How::Asked };

pub fn run(stage: &Stage) -> Result<Outcome, String> {
    let (mut controllers, ports) = stage.controllers(&[BLUECASTER_ADDRESS, SINK_ADDRESS])?;
    let adapter = UsbAdapter::plug_in(ports[1], Kind::default())?;
    // The driver sets it up
    std::thread::sleep(Duration::from_secs(3));
    let name = adapter.name.clone();
    let number: u16 = name.trim_start_matches("hci").parse().map_err(|_| format!("{name}: no number"))?;
    switch(number, TURN_ON).map_err(|e| format!("{name} does not turn on: {e}"))?;

    let mut outcome = stream(stage, CASE, "", &["--adapter".to_string(), name.clone()], ports[0])?;
    let again = || {
        let _ = switch(number, TURN_OFF);
        (Path::new(CONTROLLERS).join(&name).exists() && switch(number, TURN_ON).is_ok()).then_some(())
    };
    if wait_for(Duration::from_secs(5), again).is_none() {
        outcome.failures.push(format!("the system did not get {name} back"));
    }
    // What the user is told of an adapter that is not there
    let missing =
        Command::new(&stage.options.receiver).args(["--adapter", "hci99", "--port", "0", "--bind", "127.0.0.1"]);
    let log = stage.out.join("missing.log");
    let exit = stage.programs.start(&missing, &log)?.finish(Duration::from_secs(20));
    if exit.ok() || !crate::read_text(&log).contains("There is no adapter hci99.") {
        outcome.failures.push(format!("without an adapter: exit {exit}, see missing.log"));
    }
    adapter.unplug();
    controllers.stop();
    Ok(outcome)
}
