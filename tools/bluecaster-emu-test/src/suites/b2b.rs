//! BlueCaster to BlueCaster: one core streams the test tone to a second one,
//! which receives it with the A2DP sink tool. Needs no Python: the two
//! adapters are those of `bluecaster-emu`.

use std::time::Duration;

use super::{Needs, Suite};
use crate::args::Options;
use crate::case::{After, Case, Check, Core, Counterpart, ExitCheck, Plan, Steps, Until};

const SENDER: &str = "00:A2:D0:00:00:01";
const RECEIVER: &str = "00:A2:D0:00:00:04";

/// The sink tool offers Opus only when asked to
const WITH_OPUS: &[&str] = &["--sink-codecs", "sbc,aac,aptx,aptxhd,aptxll,faststream,opus,opus05,ssc"];

pub fn suite(options: &Options) -> Suite {
    let cases = [
        ("b2b-sbc", "sbc", "SBC, ", &[][..]),
        ("b2b-opus", "opus", "Opus, ", WITH_OPUS),
        ("b2b-aptxhd", "aptxhd", "aptX HD, ", &[]),
    ];
    Suite {
        name: "b2b",
        title: "core-to-core cases",
        one_at_a_time: false,
        needs: Needs { controllers: true, ..Needs::default() },
        cases: cases.map(|(name, codec, said, tool)| case(options, name, codec, said, tool)).into(),
    }
}

fn case(options: &Options, name: &'static str, codec: &str, said: &'static str, tool: &[&str]) -> Case {
    let words = |text: &str| text.split(' ').map(String::from).collect::<Vec<_>>();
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
    let receiver = Core {
        name: "receiver",
        title: "the receiving BlueCaster",
        args: receives,
        config: "config-receiver",
        own_instance: true,
        until: Until::Says("sink: on", Duration::from_secs(20)),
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
        counterpart: Counterpart::Controllers(&[SENDER, RECEIVER]),
        files: Vec::new(),
        cores: vec![receiver, sender],
        agent_kill: None,
        checks: vec![Check::CoreToCore { codec: said }],
    };
    let folder = format!("sink-{name}");
    // Its ports are free ones, which bluecaster-emu picks
    Case { name, folder, port: 0, skip: None, steps: Steps::Plan(Box::new(plan)) }
}
