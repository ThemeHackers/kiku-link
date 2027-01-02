//! Cases that must fail, and why. The programs are played by
//! examples/stand-in.rs, so this needs no BlueCaster.
//! `with_the_real_programs` breaks real cases:
//!
//! ```text
//! BLUECASTER_EMU_TEST_ARGS="--bluecaster ... --decoder ..." cargo test -p bluecaster-emu-test -- --ignored
//! ```

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bluecaster_emu_headset::description::{Description, VoiceCodec};
use bluecaster_emu_test::args::{self, Options, Request};
use bluecaster_emu_test::auracast::AuracastCase;
use bluecaster_emu_test::case::{Case, Check, Counterpart, Plan, Steps, Until};
use bluecaster_emu_test::process::{Command, Exit, Programs};
use bluecaster_emu_test::runner;
use bluecaster_emu_test::sink::SinkCase;
use bluecaster_emu_test::stage::{self, Outcome, Stage};
use bluecaster_emu_test::suites::multi_table::{ROWS, Row};
use bluecaster_emu_test::voice::{Mode, VoiceCase};
use bluecaster_emu_test::{checks, pklg, read_text, suites};

const TOTALS: &str = "sink: totals: codec SBC, 48 kHz, stereo, 200 packets, 0 lost, 0 errors, 0 late";

/// An output folder of its own for each test, removed at the end
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static NUMBER: AtomicUsize = AtomicUsize::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        Folder(std::env::temp_dir().join(format!("bc-emu-test-{}-{number}", std::process::id())))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Cargo puts the examples into a folder beside those of the tests, how far up
/// depends on its version
fn stand_in() -> PathBuf {
    let own = std::env::current_exe().expect("this program");
    let name = format!("stand-in{}", std::env::consts::EXE_SUFFIX);
    let mut places = own.ancestors().map(|folder| folder.join("examples").join(&name));
    places.find(|p| p.is_file()).expect("examples/stand-in, which cargo test builds")
}

fn options(folder: &Folder) -> Options {
    let program = stand_in();
    Options {
        bluecaster: program.clone(),
        controllers: program.clone(),
        decoder: program.clone(),
        headset: program,
        out: folder.0.clone(),
        duration: 2,
        ..Options::default()
    }
}

fn find(options: &Options, name: &str) -> Case {
    let chosen = suites::choose(suites::all(options), &[name.to_string()], &[]).expect("a case");
    chosen[0].cases[0].clone()
}

fn plan(case: &mut Case) -> &mut Plan {
    match &mut case.steps {
        Steps::Plan(plan) => plan,
        _ => panic!("{}: has no plan", case.name),
    }
}

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

/// Two cores as in the case b2b-sbc, with their command lines replaced
fn core_to_core(receiver: &[&str], sender: &[&str]) -> Outcome {
    let folder = Folder::new();
    let options = options(&folder);
    let mut case = find(&options, "b2b-sbc");
    plan(&mut case).cores[0].args = words(receiver);
    plan(&mut case).cores[1].args = words(sender);
    stage::run(&options, &case)
}

const RECEIVER: &[&str] = &["say", "sink: on", "wav", "{out}/sink-out.wav", "1000", "say", TOTALS];
const SENDER: &[&str] = &["say", "[Streaming]", "say", "Sent 200 media packets"];

#[test]
fn two_cores_pass_when_nothing_is_wrong() {
    let outcome = core_to_core(RECEIVER, SENDER);
    assert_eq!(outcome.failures, Vec::<String>::new());
    assert!(outcome.detail.starts_with("SBC, 48 kHz, stereo: 200 packets, 0 lost"), "{}", outcome.detail);
}

#[test]
fn another_codec_than_expected_fails() {
    let totals = TOTALS.replace("SBC", "AAC");
    let receiver = [&RECEIVER[..6], &[&totals]].concat();
    assert_eq!(core_to_core(&receiver, SENDER).failures, ["codec \"AAC, 48 kHz, stereo\", expected \"SBC, ...\""]);
}

#[test]
fn packets_the_receiver_never_decoded_fail() {
    let sent = |line| core_to_core(RECEIVER, &[&SENDER[..3], &[line]].concat()).failures;
    assert_eq!(sent("Sent 208 media packets"), ["200 packets decoded of 208 sent"]);
    // Not even one, at the start or the end, where no gap shows it
    assert_eq!(sent("Sent 201 media packets"), ["200 packets decoded of 201 sent"]);
    assert_eq!(sent("Sent nothing"), ["no \"Sent ... media packets\" line in sender.log"]);
}

/// The same number of packets lost in the middle of the stream
#[test]
fn packets_lost_in_the_middle_fail() {
    let totals = TOTALS.replace("0 lost", "8 lost");
    let receiver = [&RECEIVER[..6], &[&totals]].concat();
    let sender = [&SENDER[..3], &["Sent 208 media packets"]].concat();
    assert_eq!(
        core_to_core(&receiver, &sender).failures,
        ["200 packets decoded of 208 sent", "8 lost, 0 decoder errors"]
    );
}

#[test]
fn a_tone_at_another_frequency_fails() {
    let receiver = [&RECEIVER[..4], &["1100"], &RECEIVER[5..]].concat();
    assert_eq!(core_to_core(&receiver, SENDER).failures, ["tone: no 100 ms block with the tone in 2.0 s"]);
}

#[test]
fn a_core_that_ends_early_fails_without_a_long_wait() {
    let started = Instant::now();
    let failures = core_to_core(&["exit", "3"], &["say", "no device", "exit", "1"]).failures;
    assert_eq!(
        failures,
        [
            "the sending BlueCaster exited with 1 (see sender.log)",
            "the sending BlueCaster never streamed",
            "no \"sink: totals\" line in receiver.log",
        ]
    );
    assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());
}

#[test]
fn a_core_that_hangs_is_killed() {
    let folder = Folder::new();
    let options = options(&folder);
    let mut case = find(&options, "b2b-sbc");
    let plan = plan(&mut case);
    plan.cores[0].args = words(RECEIVER);
    plan.cores[1].args = words(&["say", "[Streaming]", "sleep", "60"]);
    plan.cores[1].until = Until::Ends(Duration::from_secs(1));
    let failures = stage::run(&options, &case).failures;
    assert_eq!(
        failures,
        [
            "the sending BlueCaster exited with timeout (see sender.log)",
            "no \"Sent ... media packets\" line in sender.log",
        ]
    );
}

/// Everything else is right: only what was left fails the case, and it is
/// gone afterwards
#[test]
fn a_process_left_behind_fails_and_is_ended() {
    let sender = [SENDER, &["leave"]].concat();
    let failures = core_to_core(RECEIVER, &sender).failures;
    let [failure] = &failures[..] else { panic!("{failures:?}") };
    // macOS has no /proc to name the process from: there it is the group
    let left = if cfg!(target_os = "macos") { "process group " } else { "stand-in" };
    assert!(failure.starts_with(&format!("still running after the case: {left}")), "{failure}");
}

#[test]
fn programs_end_with_the_group_that_started_them() {
    let folder = Folder::new();
    std::fs::create_dir_all(&folder.0).expect("a folder");
    let programs = Programs::new().expect("a group");
    let log = folder.0.join("a.log");
    let command = Command::new(stand_in()).args(["leave", "say", "started", "sleep", "60"]);
    let mut running = programs.start(&command, &log).expect("started");
    while !read_text(&log).contains("started") {
        assert_eq!(running.ended(), None);
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(programs);
    assert!(running.wait(Duration::from_secs(5)).is_some(), "it goes on");
}

#[test]
fn a_program_that_is_never_ready_is_told() {
    let folder = Folder::new();
    std::fs::create_dir_all(&folder.0).expect("a folder");
    let programs = Programs::new().expect("a group");
    let start = |args: &[&str], limit| {
        let command = Command::new(stand_in()).args(args);
        programs.start_ready(&command, &folder.0.join("a.log"), limit).map(|_| ()).expect_err("no READY")
    };
    assert!(start(&["say", "no"], Duration::from_secs(20)).contains("did not start, see"));
    assert!(start(&["say", "no", "sleep", "60"], Duration::from_secs(1)).contains("was not ready in time, see"));
}

/// What the headphones say at the end of a stream
fn counted(packets: &str, lost: u32) -> String {
    format!("stream: ended, {packets} packets, 1 bytes, {lost} lost, 0 late, 0 back in time, 0 broken")
}

/// The case sbc with these packets on each side: their number and the tone
/// on the left. The headphones count what they capture. `more` may change the
/// case
fn stream(sent: [&str; 2], received: [&str; 2], more: impl Fn(&mut Plan)) -> Vec<String> {
    stream_counted(sent, received, &counted(received[0], 0), more)
}

/// The same with headphones that say this
fn stream_counted(sent: [&str; 2], received: [&str; 2], said: &str, more: impl Fn(&mut Plan)) -> Vec<String> {
    let folder = Folder::new();
    let options = options(&folder);
    let mut case = find(&options, "codecs/sbc");
    let plan = plan(&mut case);
    let sink = folder.0.join("sbc").join("sink.pklg").to_string_lossy().into_owned();
    // What the stand-in for the headphones does
    let script = ["say", said, "capture", &sink, received[0], received[1]].join("\n");
    plan.files.push(("headphones.txt", script));
    plan.cores[0].args = words(&["capture", "{out}/bluecaster.pklg", sent[0], sent[1]]);
    more(plan);
    stage::run(&options, &case).failures
}

#[test]
fn a_stream_passes_when_nothing_is_wrong() {
    assert_eq!(stream(["200", "1000"], ["200", "1000"], |_| ()), Vec::<String>::new());
}

#[test]
fn a_stream_of_another_codec_than_expected_fails() {
    let failures = stream(["200", "1000"], ["200", "1000"], |plan| {
        for check in &mut plan.checks {
            if let Check::Stream(stream) = check {
                stream.config = "AAC ";
            }
        }
    });
    let config = "configuration \"SBC 48000 Hz, joint stereo, 16 blocks, 8 subbands, loudness, bitpool 2-53\"";
    assert_eq!(failures, [format!("sent: {config}"), format!("received: {config}")]);
}

#[test]
fn a_stream_that_loses_packets_is_short_or_differs_fails() {
    assert_eq!(
        stream(["200", "1000"], ["190", "1000"], |_| ()),
        ["sent 200 packets / 200 frames, received 190 / 190", "decoded audio differs between sent and received side"]
    );
    assert_eq!(stream(["170", "1000"], ["170", "1000"], |_| ()), ["only 1.7 s of audio for --duration 2"]);
    assert_eq!(
        stream(["200", "1000"], ["200", "1100"], |_| ()),
        [
            "decoded audio differs between sent and received side",
            "test tone not found: 1000 Hz amp 0.000 (0.0%), 1500 Hz amp 0.500 (100.0%)"
        ]
    );
}

#[test]
fn headphones_that_count_something_else_fail() {
    let says = |line: String| stream_counted(["200", "1000"], ["200", "1000"], &line, |_| ());
    assert_eq!(says(counted("199", 0)), ["the headphones counted [199] packets, their capture has [200]"]);
    assert_eq!(says(counted("200", 1)), ["the headphones counted 1 lost, 0 late, 0 back in time, 0 broken"]);
    assert_eq!(says("nothing".into()), ["the headphones counted [] packets, their capture has [200]"]);
}

#[test]
fn a_core_that_streams_nothing_fails() {
    let failures = stream(["0", "0"], ["0", "0"], |plan| plan.cores[0].args = words(&["exit", "1"]));
    assert_eq!(failures[0], "BlueCaster exited with 1 (see bluecaster.log)");
    assert!(failures.contains(&"sent: no capture".to_string()), "{failures:?}");
}

/// A failed case runs once more with several jobs, and not with one
#[test]
fn failed_cases_run_again_only_beside_others() {
    let folder = Folder::new();
    let cases: Vec<_> = ["b2b-sbc", "b2b-opus", "b2b-aptxhd"].map(|n| find(&options(&folder), n)).into();
    let run = |jobs| {
        let tries = AtomicUsize::new(0);
        // b2b-opus fails the first time, b2b-aptxhd always
        let results = runner::run(&cases, jobs, &folder.0, |case| {
            let first = case.name == "b2b-opus" && tries.fetch_add(1, Ordering::Relaxed) == 0;
            assert!(case.name != "b2b-aptxhd", "a mistake in the test");
            let failures = if first { vec!["once".to_string()] } else { Vec::new() };
            Outcome { failures, ..Outcome::default() }
        });
        (results.passed, results.failed, results.flaky)
    };
    assert_eq!(run(1), (vec!["b2b-sbc"], vec!["b2b-opus", "b2b-aptxhd"], vec![]));
    assert_eq!(run(2), (vec!["b2b-sbc", "b2b-opus"], vec!["b2b-aptxhd"], vec!["b2b-opus"]));
}

/// The same mistakes with BlueCaster, the decoder and the emulated devices
#[test]
#[ignore = "needs the built programs, in BLUECASTER_EMU_TEST_ARGS"]
fn with_the_real_programs() {
    let given = std::env::var("BLUECASTER_EMU_TEST_ARGS").unwrap_or_default();
    let Ok(Request::Run(options, _)) = args::parse(given.split_whitespace().map(String::from)) else {
        panic!("BLUECASTER_EMU_TEST_ARGS: {given}");
    };
    let folder = Folder::new();
    let options = Options { out: folder.0.clone(), duration: 3, ..*options };
    let run = |case: &Case| stage::run(&options, case).failures;

    // Right first: what fails below fails for its own reason
    let sbc = find(&options, "codecs/sbc");
    assert_eq!(run(&sbc), Vec::<String>::new());
    // The same capture with one media packet less
    let out = options.out.join("sbc");
    let capture = std::fs::read(out.join("sink.pklg")).expect("the capture");
    let records = pklg::records(&capture);
    let media = |r: &pklg::Record| matches!(r.kind, pklg::ACL_SENT | pklg::ACL_RECEIVED) && r.packet.len() > 300;
    let lost = records.iter().enumerate().filter(|(_, r)| media(r)).nth(100).expect("a media packet").0;
    let kept = records.iter().enumerate().filter(|(i, _)| *i != lost).flat_map(|(_, r)| r.raw.iter().copied());
    std::fs::write(out.join("sink.pklg"), kept.collect::<Vec<_>>()).expect("written");
    let mut outcome = Outcome::default();
    let stage = Stage::over(&options, out).expect("a stage");
    checks::run(&stage, &plan(&mut sbc.clone()).checks, Exit::Code(Some(0)), &mut outcome);
    println!("one packet lost: {:#?}", outcome.failures);
    assert!(outcome.failures.iter().any(|f| f.starts_with("received: RTP")), "{:?}", outcome.failures);
    assert!(outcome.failures.iter().any(|f| f.contains("packets /")), "{:?}", outcome.failures);
    assert!(outcome.failures.iter().any(|f| f.starts_with("the headphones counted [")), "{:?}", outcome.failures);

    // Another codec than the case expects
    let mut other = sbc.clone();
    let args = &mut plan(&mut other).cores[0].args;
    let codec = args.iter().position(|a| a == "sbc").expect("-c sbc");
    args[codec] = "aac".to_string();
    let failures = run(&other);
    println!("another codec: {failures:#?}");
    assert!(failures.iter().all(|f| f.contains(": configuration \"AAC ")) && failures.len() == 2, "{failures:?}");

    // The equalizer lowers the tone on the right, and the case does not know
    let mut quiet = sbc.clone();
    plan(&mut quiet).cores[0].args.extend(words(&["--eq", "1500:-6:2"]));
    let failures = run(&quiet);
    println!("another level: {failures:#?}");
    assert!(failures.len() == 1 && failures[0].starts_with("test tone not found: 1000 Hz amp 0.4"), "{failures:?}");

    // Headphones that do not do what a case is about
    let headset = |case: &mut Case, change: fn(&mut Description)| {
        let Counterpart::Headset(headset) = &mut plan(case).counterpart else { panic!("no headphones") };
        change(&mut headset.what);
    };
    let mut straight = find(&options, "link/crossed-page");
    assert_eq!(run(&straight), Vec::<String>::new());
    headset(&mut straight, |what| what.pc.pages_cross = false);
    let failures = run(&straight);
    println!("no crossed page: {failures:#?}");
    assert!(!failures.is_empty() && failures.iter().all(|f| f.ends_with(" missing")), "{failures:?}");
    let mut silent = find(&options, "link/avrcp-keys");
    headset(&mut silent, |what| what.buttons = None);
    let failures = run(&silent);
    println!("no button pressed: {failures:#?}");
    for part in ["avrcp keys: 6 of 6", "AVRCP operation 0x49 released", "Headphone button: FastForward released"] {
        assert!(failures.iter().any(|f| f.contains(part) && f.ends_with(" missing")), "{part}: {failures:?}");
    }
    let mut hidden = find(&options, "scan/eir");
    headset(&mut hidden, |what| what.hides_name = true);
    let failures = run(&hidden);
    println!("no name in the inquiry: {failures:#?}");
    assert_eq!(failures, ["named never (at most 3 s)"]);

    // The second headphones do not report the delay that the case is about
    let row = |name: &str| ROWS.iter().find(|r| r.name == name).expect("a case");
    let mut unaligned = find(&options, "multi-align");
    unaligned.steps = Steps::Multi(Box::leak(Box::new(Row { second_delay: Some(150.0), ..*row("multi-align") })));
    let failures = run(&unaligned);
    println!("no delay between the headphones: {failures:#?}");
    assert!(failures.iter().any(|f| f.starts_with("second: the tone starts after 0.0")), "{failures:?}");
    assert!(failures.iter().any(|f| f.starts_with("second: the tone arrived 0.0")), "{failures:?}");

    // The phone plays another codec than the case says
    let mut other = find(&options, "sink-sbc");
    other.steps = Steps::Sink(SinkCase::Codec { source: "aac", said: "SBC, ", lead_byte: false });
    let failures = run(&other);
    println!("another codec from the phone: {failures:#?}");
    assert!(failures.len() == 1 && failures[0].starts_with("codec \"AAC, "), "{failures:?}");

    // Other broadcasts than the cases expect
    let broadcast = |name: &str, change: fn(&mut AuracastCase)| {
        let mut case = find(&options, name);
        let Steps::Auracast(auracast) = &mut case.steps else { panic!("no broadcast") };
        change(auracast);
        run(&case)
    };
    let failures = broadcast("auracast-matrix-single", |c| c.args = &["--auracast-layout", "single-located"]);
    println!("another layout: {failures:#?}");
    assert!(failures.len() == 1 && failures[0].contains(": allocations "), "{failures:?}");
    let failures = broadcast("auracast-stereo", |c| c.args = &["--auracast-mono"]);
    println!("a mono broadcast: {failures:#?}");
    assert!(failures.iter().any(|f| f.starts_with("BIG 0: (BIS, ")), "{failures:?}");
    assert!(failures.iter().any(|f| f.contains("SDUs on 1 BIS, expected 2")), "{failures:?}");

    // Voice: right first, then headphones that have only CVSD, and headset
    // mode that ends too late
    let voice = |change: fn(&mut VoiceCase)| {
        let mut case = find(&options, "voice/msbc");
        let Steps::Voice(mut what) = case.steps else { panic!("no voice case") };
        change(&mut what);
        case.steps = Steps::Voice(what);
        run(&case)
    };
    assert_eq!(voice(|_| ()), Vec::<String>::new());
    let failures = voice(|case| (case.offered, case.chosen) = (VoiceCodec::Cvsd, Some(VoiceCodec::Msbc)));
    println!("headphones without mSBC: {failures:#?}");
    assert!(failures.contains(&"bluecaster.log: an audio connection with CVSD, not mSBC".into()), "{failures:?}");
    assert!(failures.iter().any(|f| f.starts_with("sink.log: codec cvsd, not msbc")), "{failures:?}");
    let failures = voice(|case| case.mode = Mode::Toggled(&[3, 9]));
    println!("no time for A2DP after the voice link: {failures:#?}");
    assert!(failures.len() == 1 && failures[0].starts_with("sink.pklg: A2DP for only "), "{failures:?}");

    // A core that does not start to stream
    let mut early = find(&options, "b2b-sbc");
    plan(&mut early).cores[1].args.push("--no-such-option".to_string());
    let failures = run(&early);
    println!("an early end: {failures:#?}");
    assert!(failures[0].starts_with("the sending BlueCaster exited with "), "{failures:?}");
    assert!(failures.contains(&"the sending BlueCaster never streamed".to_string()), "{failures:?}");
}
