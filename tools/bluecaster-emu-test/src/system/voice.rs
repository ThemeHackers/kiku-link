//! The headset microphone over a USB adapter that the core opens itself: it
//! takes the adapter through usbfs, and isochronous transfers carry the call.

use std::time::Duration;

use bluecaster_emu_headset::description::VoiceCodec;

use super::controllers;
use super::usb::{ID, Kind, UsbAdapter};
use crate::process::Command;
use crate::sink::words;
use crate::stage::{Outcome, Stage};
use crate::voice::{self, VoiceCase};

pub fn run(stage: &Stage, call: &VoiceCase, driver: bool, lose: Option<u32>) -> Result<Outcome, String> {
    if driver {
        stage.programs.output(&Command::new("modprobe").args(["btusb"]))?;
    }
    let mut adapter = None;
    let mut outcome = voice::run_over(stage, call, |port| {
        let kind = Kind { voice: true, no_driver: !driver, lose, ..Kind::default() };
        adapter = Some(UsbAdapter::plug_in(port, kind)?);
        // nusb logs every transfer, on the threads that keep the audio's pace
        Ok((words(&["-u", ID]), "debug,nusb=info"))
    })?;
    let adapter = adapter.ok_or("no adapter was plugged in")?;
    if driver {
        std::thread::sleep(Duration::from_secs(1));
        if controllers().is_empty() {
            outcome.failures.push("the system's driver did not get the adapter back".into());
        }
    }
    let (settings, transfers) = (adapter.settings(), adapter.transfers());
    outcome.detail += &format!("; alternate settings {settings:?}; {transfers:?}");
    let wanted = if call.codec() == VoiceCodec::Cvsd { 2 } else { 1 };
    if !settings.contains(&wanted) || settings.last() != Some(&0) {
        outcome.failures.push(format!("alternate settings {settings:?}: not {wanted}, and 0 at the end"));
    }
    if lose.is_some() && transfers.lost == 0 {
        outcome.failures.push("no transfer was lost".into());
    }
    Ok(outcome)
}
