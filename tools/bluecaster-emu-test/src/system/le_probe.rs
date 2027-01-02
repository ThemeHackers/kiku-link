//! The LE Audio probe on an adapter of this system: over USB, where streams
//! share the pipes of other data, and through the system's driver.

use std::time::Duration;

use super::controllers;
use super::usb::{ID, Kind, UsbAdapter};
use crate::process::wait_for;
use crate::stage::{LE_AUDIO_ADAPTER, Outcome, Stage};
use crate::suites::le_probe::MICROPHONE;
use crate::{BLUECASTER_ADDRESS, SINK_ADDRESS, le_probe};

pub fn run(stage: &Stage, driver: bool) -> Result<Outcome, String> {
    let adapters = [BLUECASTER_ADDRESS, SINK_ADDRESS].map(|address| format!("{address} {LE_AUDIO_ADAPTER}"));
    let (mut running, ports) = stage.controllers(&adapters.each_ref().map(String::as_str))?;
    let adapter = UsbAdapter::plug_in(ports[1], Kind::default())?;
    // The driver sets it up
    std::thread::sleep(Duration::from_secs(3));
    let name = if driver { adapter.name.clone() } else { format!("usb:{ID}") };
    let mut outcome = Outcome::default();
    // Both ways: the microphone sends, too
    le_probe::stream(stage, &MICROPHONE, "", &name, &[], ports[0], &[], &mut outcome)?;
    // It may have another name now
    if wait_for(Duration::from_secs(5), || (!controllers().is_empty()).then_some(())).is_none() {
        outcome.failures.push("the system's driver did not get the adapter back".into());
    }
    adapter.unplug();
    running.stop();
    Ok(outcome)
}
