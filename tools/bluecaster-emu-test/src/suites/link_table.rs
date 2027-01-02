//! The cases of links that go down, come up by themselves or fail. The
//! headphones have the options of `headphones.rs`.

use crate::case::PatternCheck;
use crate::clients::Kind::{self, Buttons, Equalizer, Noise, OtherApp, Rfcomm};

pub struct Row {
    pub name: &'static str,
    pub sink: &'static [&'static str],
    /// Of `bluecaster-core`
    pub core: &'static [&'static str],
    pub checks: &'static [PatternCheck],
    /// settings.json
    pub settings: Option<&'static str>,
    pub client: Option<Kind>,
    /// The headphones' address, if it is not the usual one
    pub address: Option<&'static str>,
    /// Options of `bluecaster-emu` for BlueCaster's adapter
    pub adapter: &'static str,
}

/// The pattern has to be in BlueCaster's log
const fn log(pattern: &'static str) -> PatternCheck {
    PatternCheck { file: "bluecaster.log", pattern, present: true }
}

const fn not_in_log(pattern: &'static str) -> PatternCheck {
    PatternCheck { file: "bluecaster.log", pattern, present: false }
}

/// The pattern has to be in the headphones' log
const fn sink(pattern: &'static str) -> PatternCheck {
    PatternCheck { file: "sink.log", pattern, present: true }
}

const fn not_in_sink(pattern: &'static str) -> PatternCheck {
    PatternCheck { file: "sink.log", pattern, present: false }
}

const PLAIN: Row = Row {
    name: "",
    sink: &[],
    core: &[],
    checks: &[],
    settings: None,
    client: None,
    address: None,
    adapter: "--link-quality 230",
};

/// Connect automatically off for the emulated headphones
const NOT_AUTOMATIC: &str = r#"{"device_modes": {"00:A2:D0:00:00:02": {"no_auto_connect": true}}}"#;

const MODES: &str = "Off/NoiseCancellation/Transparency";
const TOZO_MODES: &str = "Off/NoiseCancellation/Transparency/Adaptive";

#[rustfmt::skip]
pub const ROWS: &[Row] = &[
    // BTstack repeats HCI Reset every 200 ms, BlueCaster's own stack every
    // second. An adapter that is slow answers each of them
    Row {
        name: "slow-adapter",
        core: &["--duration", "3"],
        checks: &[
            log("Resend HCI Reset.*state Streaming|Bluetooth stack: BlueCaster's own.*state Streaming"),
            not_in_log("host start: attempt 1/2 failed"),
        ],
        adapter: "--link-quality 230 --first-answer-delay 250",
        ..PLAIN
    },
    Row {
        name: "slower-adapter",
        core: &["--duration", "3"],
        checks: &[
            log("(Resend HCI Reset.*){5}state Streaming|Bluetooth stack: BlueCaster's own.*state Streaming"),
            not_in_log("host start: attempt 1/2 failed"),
        ],
        adapter: "--link-quality 230 --first-answer-delay 1250",
        ..PLAIN
    },
    Row {
        name: "disconnect",
        core: &["--duration", "12", "--sessions", "2"],
        checks: &[
            log(r"Disconnecting \(session 1.*dropping the ACL link.*HCI disconnection.*Connecting again"),
        ],
        ..PLAIN
    },
    Row {
        name: "disconnect-avrcp",
        sink: &["--avrcp-keys", "1"],
        core: &["--duration", "12", "--sessions", "2"],
        checks: &[
            log(r"Disconnecting \(session 1.*AVRCP disconnected.*dropping the ACL link.*Connecting again"),
            not_in_log(r"profile closes 0x\w+ not confirmed"),
        ],
        ..PLAIN
    },
    Row {
        name: "disconnect-hfp",
        sink: &["--hfp"],
        core: &["--duration", "12", "--sessions", "2"],
        checks: &[
            log(r"Disconnecting \(session 1.*disconnect: suspend answered.*disconnecting A2DP.*HFP: service level connection released.*shut-down multiplexer.*rfcomm\.c\.\d+: channel closed cid.*dropping the ACL link.*Connecting again|Bluetooth stack: BlueCaster's own.*Disconnecting \(session 1.*stream suspended.*disconnecting A2DP.*HFP: service level connection released.*dropping the ACL link.*Connecting again"),
            not_in_log("not confirmed|suspend not answered"),
        ],
        ..PLAIN
    },
    Row {
        name: "hfp-early-at",
        sink: &["--hfp", "--hfp-early-at"],
        core: &["--duration", "6"],
        checks: &[
            sink(r"HFP: AT\+BRSF=\d+ sent with \d+ credits, [07] credits from the AG"),
            log(r"HFP_AG_RX: 'AT\+BRSF=.*RFCOMM_EVENT_CHANNEL_OPENED status 0x0 .*HFP: service level connection established|Bluetooth stack: BlueCaster's own.*HFP: service level connection established"),
            sink(r"HFP: battery sent with AT\+XAPL: OK OK"),
            not_in_log("check failed|without an HFP connection|service level connection failed"),
            not_in_sink("HFP-HF protocol failed"),
        ],
        ..PLAIN
    },
    Row {
        name: "encryption-late",
        sink: &["--ssp-host", "--encryption-change-delay", "0.05", "--rfcomm-on-encryption"],
        core: &["--duration", "4", "--sessions", "2"],
        checks: &[
            log(r"Connecting again.*holding a channel request until its link is encrypted.*held packet\(s\) delivered after encryption.*state Streaming"),
            sink("RFCOMM L2CAP channel opened right after encryption"),
            not_in_log("authentication failed|reason 0x05|at the time limit"),
        ],
        ..PLAIN
    },
    Row {
        name: "authenticate-first",
        sink: &["--ssp-host", "--l2cap-after-encryption"],
        core: &["--duration", "4", "--sessions", "2"],
        checks: &[
            log("SDP channel to .*authenticate first.*state Streaming.*Connecting again.*SDP channel to .*authenticate first.*state Streaming"),
            not_in_sink("ignored: link not encrypted"),
        ],
        ..PLAIN
    },
    Row {
        name: "config-stall",
        sink: &["--leave-channel-unconfigured"],
        core: &["--duration", "4"],
        checks: &[
            sink("accepted and left unconfigured"),
            log(r"has not configured it after \d+ ms.*trying again.*state Streaming"),
            not_in_log("connection timed out"),
        ],
        ..PLAIN
    },
    Row {
        name: "device-link",
        sink: &["--turn-off-after", "4"],
        core: &["--duration", "16", "--wait-off"],
        checks: &[
            log("the headphones connected again.*reconnected on attempt 1"),
            sink("turned on"),
        ],
        ..PLAIN
    },
    // Connect automatically off for the device: the session ends with its
    // link, and the device that connects itself later starts nothing
    Row {
        name: "device-off-not-automatic",
        sink: &["--turn-off-after", "4"],
        core: &["--duration", "16", "--wait-off"],
        settings: Some(NOT_AUTOMATIC),
        checks: &[
            log("state Streaming.*reconnecting is off, the session ends"),
            not_in_log("connected again|reconnected on attempt"),
        ],
        ..PLAIN
    },
    Row {
        name: "device-back-idle",
        sink: &["--pages-first", "2"],
        core: &["--duration", "6", "--listen-idle"],
        checks: &[
            log("idle: starting BTstack.*Listening while idle: Listening.*a device connected to the PC while nothing streams.*The device connected by itself, connecting.*state Streaming"),
            sink("paged the PC by itself"),
            not_in_log("state Error|did not connect by itself"),
        ],
        ..PLAIN
    },
    // An adapter that is slow on links the headphones opened (issue #1298):
    // BlueCaster names the packet types. As that does not help here, it
    // opens the link itself
    Row {
        name: "device-back-slow",
        sink: &["--pages-first", "2"],
        core: &["-c", "ldac", "--duration", "24", "--listen-idle"],
        checks: &[
            log(r"opened by the device.*ACL packet types of .*: 0x\w+ \(status 0x00\).*the link the headphones opened carries less.*dropping the ACL link.*opened by this PC.*reconnected on attempt 1"),
            not_in_log("(carries less than the audio needs.*){2}"),
            sink("paged the PC by itself"),
        ],
        adapter: "--link-quality 230 --incoming-rate 82",
        ..PLAIN
    },
    Row {
        name: "device-back-central",
        sink: &["--pages-first", "2", "--codecs", "sbc", "aac", "aptx", "aptxad"],
        core: &["-c", "aptxad", "--duration", "6", "--listen-idle"],
        checks: &[
            log("a device connected to the PC while nothing streams.*role switch: asking to be the central of the A2DP link.*role change: central.*state Streaming"),
            sink("paged the PC by itself"),
            not_in_log("role switch to central .*(failed|not taken|no answer)"),
        ],
        ..PLAIN
    },
    Row {
        name: "device-back-central-silent",
        sink: &["--pages-first", "2", "--role-switch-silent", "--codecs", "sbc", "aac", "aptx", "aptxad"],
        core: &["-c", "aptxad", "--duration", "6", "--listen-idle"],
        checks: &[
            log("role switch: asking to be the central of the A2DP link.*role switch to central: no answer within 1000 ms.*state Streaming"),
            sink("role switch: accepted, never answered"),
        ],
        ..PLAIN
    },
    Row {
        name: "device-link-collision",
        sink: &["--turn-off-after", "4", "--ssp-host", "--auth-collision"],
        core: &["--duration", "18", "--wait-off"],
        checks: &[
            sink(r"turned on.*collision \(0x2A\)"),
            log(r"authentication collided with ours \(0x2A\): reconnecting over a new link.*reconnected on attempt 1"),
        ],
        ..PLAIN
    },
    Row {
        name: "device-encryption-collision",
        sink: &["--turn-off-after", "4", "--ssp-host", "--encryption-collision", "3"],
        core: &["--duration", "18", "--wait-off"],
        checks: &[
            sink(r"turned on.*encryption .*collision \(0x2A\).*the sink encrypted the link itself"),
            log(r"encryption collided with ours \(0x2A\).*the device encrypted the link itself: reconnecting over it.*reconnected on attempt 1"),
            not_in_log("dropping the stored link key"),
        ],
        ..PLAIN
    },
    Row {
        name: "device-encryption-collision-only",
        sink: &["--turn-off-after", "4", "--ssp-host", "--encryption-collision", "60"],
        core: &["--duration", "24", "--wait-off"],
        checks: &[
            not_in_sink("the sink encrypted the link itself"),
            log("the device did not encrypt the link: reconnecting over a new link.*reconnected on attempt 1"),
            not_in_log("dropping the stored link key"),
        ],
        ..PLAIN
    },
    Row {
        name: "connect-encryption-collision",
        sink: &["--pages-after-disconnect", "1", "--ssp-host", "--encryption-collision", "3"],
        core: &["--duration", "6", "--sessions", "2"],
        checks: &[
            sink(r"paged the PC after its disconnect.*encryption .*collision \(0x2A\).*the sink encrypted the link itself"),
            log(r"Connecting again.*encryption collided with the device's own \(0x2A\).*the device encrypted the link itself: connecting over it.*state Streaming"),
            not_in_log("dropping the stored link key|state Error"),
        ],
        ..PLAIN
    },
    Row {
        name: "device-a2dp-after-error",
        sink: &["--pages-first", "2", "--refuses-a2dp-then-opens", "3"],
        core: &["--duration", "6", "--listen-idle", "--sessions", "2"],
        checks: &[
            sink("the PC's A2DP connection refused.*A2DP opened"),
            log("state Error.*the device opened A2DP itself after the connect failed.*connected A2DP itself, connecting over it.*state Streaming"),
        ],
        ..PLAIN
    },
    Row {
        name: "device-a2dp",
        sink: &["--turn-off-after", "4", "--opens-a2dp"],
        core: &["--duration", "16", "--wait-off"],
        checks: &[
            log("connected A2DP itself.*reconnected on attempt 1"),
            not_in_log("closing a leftover AVDTP"),
            sink("A2DP opened"),
            not_in_sink("A2DP closed.*turned off|turned on.*A2DP closed.*A2DP opened"),
        ],
        ..PLAIN
    },
    Row {
        name: "device-stream",
        sink: &["--turn-off-after", "4", "--opens-a2dp", "--opens-stream"],
        core: &["-c", "ldac", "--duration", "16", "--wait-off"],
        checks: &[
            log("opened the stream itself, starting LDAC on it.*reconnected on attempt 1"),
            not_in_log("closing a leftover AVDTP"),
            sink(r"stream opened \(ldac\)"),
            not_in_sink("A2DP closed.*stream opened"),
        ],
        ..PLAIN
    },
    Row {
        name: "device-stream-on-discover",
        sink: &["--turn-off-after", "4", "--opens-stream-on-discover"],
        core: &["-c", "ldac", "--duration", "16", "--wait-off"],
        checks: &[
            sink(r"turned on.*stream opened \(ldac\)"),
            log("opened the stream itself during the capability discovery.*opened the stream itself, starting LDAC on it.*reconnected on attempt 1"),
            not_in_log("connection timed out|reconnect attempt 1 failed"),
            log(r"stream health 1 summary:.*encode: [^|]*drops 0 \|"),
        ],
        ..PLAIN
    },
    Row {
        name: "device-a2dp-during-sdp",
        sink: &["--opens-a2dp-during-sdp", "0.001"],
        core: &["-c", "ldac", "--duration", "4"],
        checks: &[
            sink("A2DP opened.*SDP: channel close confirmed late"),
            log("nothing sent again"),
            not_in_log(r"remote supports AAC \(SEID 2,.*remote supports AAC \(SEID 3,"),
            log(r"remote supports LDAC \(SEID 6,.*codec configured \(local \d+, remote 6\).*LDAC: initialized.*state Streaming"),
        ],
        ..PLAIN
    },
    Row {
        name: "device-a2dp-idle",
        sink: &["--pages-after-disconnect", "1", "--ends-link-on-a2dp-close"],
        core: &["--duration", "12", "--sessions", "2"],
        checks: &[
            log("Connecting again.*connected A2DP itself, connecting over it.*state Streaming"),
            not_in_log("closing a leftover AVDTP"),
            sink("paged the PC after its disconnect.*A2DP opened"),
            not_in_sink("ending the link"),
        ],
        ..PLAIN
    },
    Row {
        name: "switch-link-ended",
        sink: &["--ends-link-on-reopen"],
        core: &["--duration", "8", "--restart-streaming", "3"],
        checks: &[
            log("Starting again while streaming.*the device ended the link that was already up.*state Streaming"),
            sink("ending the link: the PC opened A2DP again"),
            not_in_log("state Error"),
        ],
        ..PLAIN
    },
    Row {
        name: "switch-link-hangs",
        sink: &["--hangs-after-suspend", "14"],
        core: &["--duration", "30", "--restart-streaming", "3"],
        checks: &[
            log("does not answer on its link: dropping it.*state Streaming"),
            sink("SUSPEND accepted: hanging"),
            not_in_log("state Error"),
        ],
        ..PLAIN
    },
    Row {
        name: "switch-link-ended-open",
        sink: &["--ends-link-after-reopen"],
        core: &["--duration", "8", "--restart-streaming", "3"],
        checks: &[
            log("Starting again while streaming.*the device ended the link that was already up.*state Streaming"),
            sink(r"ending the link: the PC\'s A2DP channel opened again"),
            not_in_log("Bluetooth stack stalled|connection timed out|state Error"),
        ],
        ..PLAIN
    },
    Row {
        name: "details",
        core: &["--duration", "12"],
        checks: &[
            log(r"remote controller of .*company 0x0094 \(Airoha\), LMP version 12"),
            log("remote features of "),
            log(r"supervision timeout Some\(32000\) slots"),
            log("does not support command 0x1401"),
            not_in_log("Bluetooth stack stalled"),
        ],
        ..PLAIN
    },
    Row {
        name: "details-unanswered",
        sink: &["--silent-remote-version"],
        core: &["--duration", "12"],
        checks: &[
            log(r"no answer to command 0x041D in \d+ ms"),
            log(r"no answer to command 0x041D.*supervision timeout Some\(32000\) slots"),
            log("no answer to command 0x041D.*radio: [^|]*link quality 230"),
            not_in_log("remote controller of "),
            not_in_log("Bluetooth stack stalled"),
        ],
        ..PLAIN
    },
    Row {
        name: "restart-on-link",
        // The late encryption keeps the first connection from getting further
        // than the link before the core starts again
        sink: &["--disconnect-delay", "0.5", "--encryption-change-delay", "0.1"],
        core: &["--duration", "3", "--restart-on-link"],
        checks: &[
            log("Starting again.*HCI disconnection.*state Streaming"),
            not_in_log("Bluetooth stack stalled"),
        ],
        ..PLAIN
    },
    Row {
        name: "crossed-page",
        sink: &["--crossed-page"],
        core: &["--duration", "3"],
        checks: &[
            log(r"signaling connection failed \(0x0b\).*connecting over its link.*state Streaming"),
            not_in_log("state Error"),
            sink("paged the PC"),
        ],
        ..PLAIN
    },
    Row {
        name: "delay-report",
        sink: &["--delay-report", "187.5"],
        core: &["--duration", "3"],
        checks: &[
            log(r"supports delay reporting.*device delay report: 187\.5 ms"),
            sink(r"delay report sent \(187\.5 ms\)"),
        ],
        ..PLAIN
    },
    Row {
        name: "avrcp-keys",
        sink: &["--avrcp-keys", "3"],
        core: &["--duration", "8", "--ipc"],
        checks: &[
            sink("avrcp keys: 6 of 6 answers carry the state flag sent"),
            log("AVRCP operation 0x49 released"),
            log("Headphone button: FastForward released"),
        ],
        client: Some(Buttons),
        ..PLAIN
    },
    // The volume from before (127) and the slider's (127), both above it
    Row {
        name: "volume-limit",
        sink: &["--avrcp-key", "PLAY"],
        core: &["--duration", "5", "--volume-at", "2:127"],
        checks: &[
            log(r"AVRCP: restoring volume 25 .*Volume 127 asked for.*AVRCP absolute volume confirmed: 25 "),
            not_in_log(r"absolute volume (confirmed: )?127"),
        ],
        settings: Some(r#"{"volume_limit": 20, "saved_volumes": {"00:A2:D0:00:00:02": 127}}"#),
        ..PLAIN
    },
    Row {
        name: "avrcp-keys-agent",
        sink: &["--avrcp-keys", "2", "--avrcp-key", "PLAY"],
        core: &["--duration", "8", "--session-agent"],
        checks: &[
            sink("avrcp keys: 4 of 4 answers carry the state flag sent"),
            log(r"session agent: connected \(process"),
            log("AVRCP button PlayPause -> media key.*AVRCP button PlayPause -> media key"),
            log(r"\[agent\] media key PlayPause: dry run, not sent.*\[agent\] media key PlayPause: dry run, not sent"),
            not_in_log(r"\[agent\] media key PlayPause: dry run|(?<this>media key PlayPause: dry run)"),
            not_in_log("no session agent connected"),
        ],
        ..PLAIN
    },
    Row {
        name: "stray-reject",
        sink: &["--stray-reject"],
        core: &["--duration", "3"],
        checks: &[
            sink("stray reject: REJECT DISCOVER"),
            log("ignoring a response to signal 1 while waiting for 6"),
            log("streaming started"),
            not_in_log("stream configuration timed out"),
        ],
        ..PLAIN
    },
    Row {
        name: "rfcomm",
        sink: &["--echo", "--codecs", "sbc"],
        core: &["--duration", "12", "--ipc"],
        checks: &[
            sink("echo: channel open.*echo: 16 bytes.*echo: channel closed"),
            log(r"streaming started.*IPC: emu-rfcomm/1 #\d+ rfcomm.open of 5D6A7B8C-0E1F-4A2B-9C3D-4E5F60718293: opened #"),
            log(r"IPC: emu-rfcomm/1 #\d+ rfcomm.open of 0000111E-0000-1000-8000-00805F9B34FB: refused in \d+ ms: rfcomm.service_reserved"),
            not_in_log(r"rfcomm.open of [^\n]*00:A2:D0:00:00:02"),
        ],
        client: Some(Rfcomm),
        ..PLAIN
    },
    Row {
        name: "sony-noise",
        sink: &["--sony", "on", "--sony-nc", "--codecs", "sbc", "aac", "--log-level", "INFO", "--name", "WH-1000XM5"],
        core: &["--duration", "14", "--ipc"],
        checks: &[
            log("Sony: control channel open for noise control"),
            sink("Sony control: 0C 6617"),
            sink("Sony control: noise control 0101000000"),
        ],
        settings: Some(r#"{"debug_mode": true}"#),
        client: Some(Noise(MODES)),
        ..PLAIN
    },
    Row {
        name: "sony-eq",
        sink: &["--sony", "on", "--sony-eq", "--codecs", "sbc", "aac", "--log-level", "INFO", "--name", "WH-1000XM5"],
        core: &["--duration", "16", "--ipc"],
        checks: &[
            sink("Sony control: equalizer preset 30"),
            sink("Sony control: equalizer preset A0, curve 0304050707070606"),
            sink("Sony control: multipoint off"),
        ],
        settings: Some(r#"{"debug_mode": true}"#),
        client: Some(Equalizer),
        ..PLAIN
    },
    Row {
        name: "sony-noise-other-app",
        sink: &["--sony", "on", "--sony-nc", "--codecs", "sbc", "aac", "--log-level", "INFO", "--name", "WH-1000XM5"],
        core: &["--duration", "22", "--ipc"],
        checks: &[
            log("Sony: control channel open for noise control.*another app opens a channel to the earbuds, closing ours.*Sony: watching the other app.s channel.*the other app has gone, BlueCaster controls the earbuds again.*Sony: control channel open for noise control"),
            sink("Sony control: noise control 0101000000"),
        ],
        settings: Some(r#"{"debug_mode": true}"#),
        client: Some(OtherApp),
        ..PLAIN
    },
    Row {
        name: "earfun-probe",
        sink: &["--codecs", "sbc", "aac", "--log-level", "INFO", "--name", "EarFun Air Pro 4", "--earfun", "aptx", "--earfun-nc", "--device-id", "1:000A:FFFF"],
        core: &["--duration", "20", "--ipc"],
        checks: &[
            log(r"earbuds control: makers tried in turn: SoundPEATS, EarFun, Moondrop, Baseus, QCY \(4 by a probe\)"),
            log("SoundPEATS: model code TW600-3091 is EarFun.s, nothing written.*SoundPEATS: no answer of theirs to the probe, trying EarFun instead"),
            log("EarFun: the earbuds answered its probe as theirs"),
            log("EarFun: kept as the earbuds. maker"),
            not_in_log("Moondrop: control channel open"),
            sink("EarFun control: 000A/0309"),
            not_in_sink("EarFun control: 000A/031[01]"),
            sink("EarFun control: ambient setting 01"),
        ],
        settings: Some(r#"{"debug_mode": true}"#),
        client: Some(Noise(MODES)),
        ..PLAIN
    },
    Row {
        name: "noise-always-falls-through",
        sink: &["--codecs", "sbc", "--log-level", "INFO", "--device-id", "1:000A:0001"],
        core: &["--duration", "12"],
        checks: &[
            log("earbuds control: makers tried in turn: Sony, Pixel Buds"),
            log(r"Sony: no control service of theirs on the earbuds, trying Pixel Buds instead.*Pixel Buds: noise control ended \(no control service of theirs on the earbuds\)"),
            not_in_log(r"trying Sony instead|Pixel Buds: [^\n]*trying"),
        ],
        settings: Some(r#"{"debug_mode": true, "dev_vendors": {"sony": {"mode": "always"}, "google": {"mode": "always"}}}"#),
        ..PLAIN
    },
    Row {
        name: "tozo-le",
        sink: &["--tozo", "--dual-mode", "--sink-address", "94:4B:F8:00:00:02", "--codecs", "sbc", "--log-level", "INFO"],
        core: &["--duration", "18", "--ipc"],
        checks: &[
            log("TOZO: address block theirs"),
            log(r"TOZO: control channel open for noise control \(Gatt\(LE service B610\)\).*TOZO: the earbuds answer over LE"),
            log(r"earbuds control: LE link closed.*TOZO: noise control ended \(the stream ended"),
            not_in_log(r"(TOZO|earbuds control)[^\n]*94:4B:F8:00:00:02"),
            sink("TOZO LE: answers subscribed.*?TOZO control: (?<this>read 30)?"),
            sink("TOZO control: write 04 01.*TOZO control: noise mode 1.*TOZO control: read 30"),
            sink("TOZO LE: disconnected"),
            not_in_sink("TOZO control: (write 25|write 29|broken frame|op )"),
        ],
        settings: Some(r#"{"debug_mode": true}"#),
        client: Some(Noise(TOZO_MODES)),
        address: Some("94:4B:F8:00:00:02"),
        ..PLAIN
    },
    Row {
        name: "tozo-le-absent",
        sink: &["--dual-mode", "--codecs", "sbc", "--log-level", "INFO", "--device-id", "1:000A:0001"],
        core: &["--duration", "14"],
        checks: &[
            log("TOZO: its protocol whatever the Device ID"),
            log(r"earbuds control: (no LE service B610 over LE|no LE link to the earbuds \()"),
            log(r"TOZO: noise control ended \(no control service of theirs on the earbuds\)"),
            not_in_log("TOZO: control channel open"),
        ],
        settings: Some(r#"{"debug_mode": true, "dev_vendors": {"tozo": {"mode": "always"}}}"#),
        ..PLAIN
    },
];
