//! BlueCaster to BlueCaster: one core streams the test tone to a second one,
//! which receives it with the A2DP sink tool or the LE Audio sink tool.

use std::time::Duration;

use super::{Needs, Suite};
use crate::args::Options;
use crate::case::{After, Case, Check, Core, Counterpart, ExitCheck, Plan, Steps, Until};

const SENDER: &str = "00:A2:D0:00:00:01";
const RECEIVER: &str = "00:A2:D0:00:00:04";

/// The same two with LE and the buffers for LE Audio
const LE_SENDER: &str = "00:A2:D0:00:00:01 --le --le-iso-buffers 251 24";
const LE_RECEIVER: &str = "00:A2:D0:00:00:04 --le --le-iso-buffers 251 24";
/// The LE Audio sink advertises a static random address, made from its adapter's
const LE_SINK: &str = "DA:D5:44:B1:CE:EF";

/// The sink tool offers Opus only when asked to
const WITH_OPUS: &[&str] = &["--sink-codecs", "sbc,aac,aptx,aptxhd,aptxll,faststream,opus,opus05,ssc"];

pub fn suite(options: &Options) -> Suite {
    let cases = [
        ("b2b-sbc", "sbc", "SBC, ", &[][..]),
        ("b2b-opus", "opus", "Opus, ", WITH_OPUS),
        ("b2b-aptxhd", "aptxhd", "aptX HD, ", &[]),
        ("b2b-ldac", "ldac", "LDAC, ", &["--sink-codecs", "sbc,ldac"]),
        ("b2b-lhdcv5", "lhdcv5", "LHDC V5, ", &["--sink-codecs", "sbc,lhdcv5"]),
    ];
    let mut cases = cases.map(|(name, codec, said, tool)| case(options, name, codec, said, tool)).to_vec();
    cases.push(le_case(options, "b2b-le-audio", &[]));
    cases.push(le_case(options, "b2b-le-audio-16", &["--le-preset", "16_2_1"]));
    Suite {
        name: "b2b",
        title: "core-to-core cases",
        one_at_a_time: false,
        needs: Needs { controllers: true, ..Needs::default() },
        cases,
    }
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(String::from).collect()
}

fn case(options: &Options, name: &'static str, codec: &str, said: &'static str, tool: &[&str]) -> Case {
    let mut receives = words(
        "--cli --hci-tcp 127.0.0.1:{port2} --a2dp-sink --sink-output {out}/sink-out.wav --hci-capture-keep audio \
         --hci-capture {out}/receiver.pklg --duration",
    );
    // It must outlive the stream, also when a busy machine holds that up: it
    // counts from the first packet, the sender from its own start
    receives.push((options.duration + 2).to_string());
    receives.extend(tool.iter().map(|a| a.to_string()));
    let mut sends = words(
        "--cli --hci-tcp 127.0.0.1:{port} --test-tone --duration {duration} --hci-capture-keep audio \
         --hci-capture {out}/sender.pklg",
    );
    sends.extend(["-d", RECEIVER, "-c", codec].map(String::from));
    both(options, name, &[SENDER, RECEIVER], (receives, "sink: on"), sends, Check::CoreToCore { codec: said })
}

/// LC3 over a CIS, paired, encrypted and decoded by the LE Audio sink tool
fn le_case(options: &Options, name: &'static str, more: &[&str]) -> Case {
    let mut receives = words(
        "--cli --hci-tcp 127.0.0.1:{port2} --le-audio-sink --sink-output {out}/sink-out.wav --hci-capture-keep audio \
         --hci-capture {out}/receiver.pklg --duration",
    );
    receives.push((options.duration + 2).to_string());
    let mut sends = words(
        "--cli --hci-tcp 127.0.0.1:{port} --le-audio --test-tone --duration {duration} --hci-capture-keep audio \
         --hci-capture {out}/sender.pklg",
    );
    sends.extend(["-d", LE_SINK].iter().chain(more).map(|a| a.to_string()));
    both(options, name, &[LE_SENDER, LE_RECEIVER], (receives, "le sink: on"), sends, Check::LeCoreToCore)
}

/// A receiver with these arguments, up once it says so, and a sender
fn both(
    options: &Options,
    name: &'static str,
    adapters: &'static [&'static str],
    (receives, up): (Vec<String>, &'static str),
    sends: Vec<String>,
    check: Check,
) -> Case {
    let receiver = Core {
        name: "receiver",
        title: "the receiving BlueCaster",
        args: receives,
        config: "config-receiver",
        own_instance: true,
        debug_log: false,
        client: None,
        until: Until::Says(up, Duration::from_secs(20)),
        after: After::Ends(Duration::from_secs(30)),
        exit: ExitCheck::Success,
    };
    let sender = Core {
        name: "sender",
        title: "the sending BlueCaster",
        args: sends,
        config: "config-sender",
        until: Until::Ends(Duration::from_secs(u64::from(options.duration) + 90)),
        after: After::Stopped,
        ..receiver.clone()
    };
    let plan = Plan {
        counterpart: Counterpart::Controllers(adapters),
        files: Vec::new(),
        cores: vec![receiver, sender],
        agent_kill: None,
        system_sound: false,
        checks: vec![check],
    };
    let folder = format!("sink-{name}");
    // Its ports are free ones, which bluecaster-emu picks
    Case { name, folder, skip: None, steps: Steps::Plan(Box::new(plan)) }
}
