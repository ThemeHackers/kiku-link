//! What the phone sends goes on to an Auracast broadcast.

use std::time::Duration;

use super::devices::{Devices, Phone, record};
use super::{judge, second, start_core, words};
use crate::auracast;
use crate::stage::{Outcome, Stage};
use crate::suites::auracast::STEREO;
use crate::watch::{Watch, again_if_late};
use crate::{read_text, regex};

/// The broadcast runs by then
const PHONE_DELAY_S: f64 = 2.0;
/// The phone connects and starts to play within that
const PHONE_CONNECTS_S: f64 = 2.0;
/// An SDU is 10 ms
const SDUS_PER_SECOND: f64 = 100.0;

pub fn run(stage: &Stage, second_adapter: bool) -> Result<Outcome, String> {
    again_if_late(stage, || once(stage, second_adapter))
}

fn once(stage: &Stage, second_adapter: bool) -> Result<Outcome, String> {
    let stream = record(stage, "sbc", stage.options.duration)?;
    let phone = Phone { delay_s: PHONE_DELAY_S, ..Phone::plays(std::slice::from_ref(&stream)) };
    // An SDU from the middle of what the phone plays
    let middle = PHONE_DELAY_S + PHONE_CONNECTS_S + stream.seconds / 2.0;
    let mut around = Devices::only(phone);
    around.receiver = Some((middle * SDUS_PER_SECOND) as u32);
    around.second_adapter = second_adapter;
    let mut devices = Devices::start(stage, &around)?;
    let watch = Watch::start(&devices.control)?;

    auracast::settings(stage)?;
    let duration = (PHONE_DELAY_S + stream.seconds + 4.0) as u32;
    let mut args = words(&["--cli", "--hci-tcp", &devices.port(), "--auracast", auracast::NAME, "-m", "bluetooth"]);
    args.extend(words(&["--a2dp-sink", "--sink-output", "{out}/sink-out.wav", "--duration", &duration.to_string()]));
    args.extend(words(&["--hci-capture-keep", "audio", "--hci-capture", "{out}/bluecaster.pklg"]));
    if second_adapter {
        args.extend(["--sink-hci-tcp".to_string(), devices.second_port()]);
    }
    let instance = format!("emu-relay-{}", devices.number());
    let mut core = start_core(stage, "bluecaster", "config", &args, &[("BLUECASTER_INSTANCE", &instance)])?;
    let mut outcome = Outcome::default();
    judge::exited(core.finish(Duration::from_secs(u64::from(duration) + 120)), &mut outcome);
    devices.stop();

    let read = |name: &str| read_text(&stage.out.join(name));
    let left = auracast::judge::Left {
        sinks: vec![read("receiver.log")],
        bluecaster: read("bluecaster.log"),
        noted: watch.noted(),
        ..Default::default()
    };
    judge::add(&mut outcome, "broadcast", auracast::judge::judge(&STEREO, duration, &left));
    let mut tool = Outcome::default();
    judge::relay(&stage.out, &left.bluecaster, &read("phone.log"), "SBC, ", stream.packets, &mut tool);
    if second_adapter && !regex(second::STARTED).is_match(&left.bluecaster) {
        tool.failures.push("the tool did not start on the second adapter".into());
    }
    judge::add(&mut outcome, "phone", tool);
    Ok(outcome)
}
