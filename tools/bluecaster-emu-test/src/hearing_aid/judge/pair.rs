//! The right one of a pair goes away while both play, and returns: the left
//! one must play all the time, and both sides while it is alone.

use super::super::{HearingAidCase, LEFT_EAR, Left, RIGHT_EAR};
use super::{LINK, PER_SECOND, SECOND, asked, judge_counts, share};
use crate::stage::Outcome;
use crate::{g722, regex};

/// The other one plays again for this long at least, before the end
const TOGETHER_AGAIN: u32 = 3;

/// The start of the first second in which both tones, or only `hz`, are
/// heard, looked for from second `from` on
fn second_with(audio: &[u8], from: usize, heard: &[f64], silent: &[f64]) -> Option<usize> {
    let whole = audio.len() / SECOND;
    (from..whole).find(|n| {
        let samples = g722::decode(&audio[n * SECOND..(n + 1) * SECOND]);
        let least = 0.9 / heard.len() as f64 - 0.1;
        heard.iter().all(|&hz| share(&samples, hz) > least) && silent.iter().all(|&hz| share(&samples, hz) < 0.02)
    })
}

/// The lines of one side, without what stands before each
fn lines<'a>(aids: &'a str, side: &str) -> Vec<&'a str> {
    let start = format!("asha: {side} ");
    aids.lines().filter_map(|l| l.strip_prefix(&start)).collect()
}

pub fn judge(case: &HearingAidCase, left: &Left) -> Outcome {
    let mut failures = Vec::new();
    let (stays, returns) = (lines(&left.aids, "left"), lines(&left.aids, "right"));
    let of = |lines: &[&str], start: &str| lines.iter().filter(|l| l.starts_with(start)).count();

    if of(&stays, "start ") != 1
        || stays.iter().position(|l| l.starts_with("link down")) < stays.iter().position(|l| l.starts_with("stop "))
    {
        failures.push("left: it did not play from the start to the end".into());
    }
    let told: Vec<&str> = stays.iter().filter(|l| matches!(**l, "status 0" | "status 1")).copied().collect();
    if told != ["status 1", "status 0", "status 1"] {
        failures.push(format!("left: told of the other side {told:?}, expected 1, 0 and 1"));
    }
    if !returns.contains(&"leaves") || !returns.contains(&"is back") {
        failures.push("right: it did not go away and return".into());
    }
    if of(&returns, "start codec=1 type=0 volume=-20 other=1") != 2 || of(&returns, "start ") != 2 {
        failures.push("right: not started twice while the other side streams".into());
    }

    let stop = regex(r"^stop frames=(\d+) lost=(\d+) bad=(\d+)$");
    let seconds = case.seconds();
    let mut frames = Vec::new();
    for (side, lines, least) in [("left", &stays, seconds - 1), ("right", &returns, TOGETHER_AGAIN)] {
        let Some(c) = lines.iter().find_map(|l| stop.captures(l)) else {
            failures.push(format!("the {side} hearing aid was not stopped"));
            continue;
        };
        let [got, lost, bad] = c.extract().1.map(|n| n.parse::<u32>().unwrap_or(u32::MAX));
        if got < least * PER_SECOND || got > seconds * PER_SECOND + PER_SECOND / 2 {
            failures.push(format!("{side}: {got} SDUs, expected {} or more", least * PER_SECOND));
        }
        if lost != 0 || bad != 0 {
            failures.push(format!("{side}: {lost} SDUs lost, {bad} of another size"));
        }
        frames.push(format!("{side} {got} SDUs"));
    }

    // Its own side, both sides mixed, its own side again
    let (own, other) = (LEFT_EAR.heard, RIGHT_EAR.heard);
    let audio = left.audio.first().map_or(&[][..], |a| a);
    let alone = second_with(audio, 1, own, other)
        .and_then(|at| second_with(audio, at + 1, &[own, other].concat(), &[]))
        .filter(|&at| second_with(audio, at + 1, own, other).is_some());
    if alone.is_none() {
        failures.push("left: not its own side, then both sides, then its own side again".into());
    }
    let joined = left.audio.get(1).map_or(&[][..], |a| a);
    if joined.len() < SECOND || second_with(joined, joined.len() / SECOND - 1, other, own).is_none() {
        failures.push("right: not the tone of its side at the end".into());
    }

    let text = &left.bluecaster;
    for says in
        ["the right hearing aid went away", "[Streaming] Connected: one hearing aid", "the right hearing aid plays too"]
    {
        if !text.contains(says) {
            failures.push(format!("BlueCaster did not say \"{says}\""));
        }
    }
    if text.contains("ASHA: the stream was lost") {
        failures.push("BlueCaster set the whole stream up again".into());
    }
    // Both, and the one that came back
    let connections = asked(&left.capture).connections;
    if connections.len() != 3 || connections.iter().any(|c| *c != LINK) {
        failures.push(format!("LE connections: {connections:?}, expected 3 at 20 ms, latency 10, 1 s"));
    }
    judge_counts(text, &mut failures);
    let alone = alone.map(|at| format!(", alone at {at} s")).unwrap_or_default();
    Outcome { failures, detail: frames.join(", ") + &alone, ..Outcome::default() }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Behavior, LEFT_ALONE, Layout};
    use super::super::tests::capture;
    use super::*;

    const CASE: HearingAidCase = HearingAidCase { layout: Layout::Pair, behavior: Behavior::Returns, ..LEFT_ALONE };
    const AIDS: &str = "\
asha: left start codec=1 type=0 volume=-20 other=0
asha: left status 1
asha: left status 0
asha: left status 1
asha: left stop frames=800 lost=0 bad=0
asha: left link down frames=800 lost=0 bad=0
asha: right start codec=1 type=0 volume=-20 other=1
asha: right leaves
asha: right link down frames=150 lost=0 bad=0
asha: right is back
asha: right start codec=1 type=0 volume=-20 other=1
asha: right stop frames=300 lost=0 bad=0
";
    const TEXT: &str = "\
ASHA: the right hearing aid went away after 150 SDUs, the other one plays on
[Streaming] Connected: one hearing aid
ASHA: the right hearing aid plays too
ASHA: left 800 sent, 0 dropped; right 300 sent, 0 dropped
";

    fn judged(aids: &str, text: &str) -> Vec<String> {
        let capture = capture(16).repeat(3);
        let (aids, bluecaster) = (aids.to_string(), text.to_string());
        let (second, address) = (String::new(), String::new());
        judge(&CASE, &Left { aids, bluecaster, second, capture, audio: Vec::new(), address }).failures
    }

    #[test]
    fn each_thing_that_is_wrong_is_told() {
        // No audio is there in any of these
        assert_eq!(judged(AIDS, TEXT).len(), 2, "{:?}", judged(AIDS, TEXT));
        for (from, to, why) in [
            ("left status 0\n", "left status 1\n", "told of the other side"),
            ("asha: left stop", "asha: left link down\nasha: left stop", "did not play from the start"),
            ("is back", "stays away", "did not go away and return"),
            ("frames=800 lost=0", "frames=800 lost=2", "2 SDUs lost"),
            ("frames=300", "frames=100", "right: 100 SDUs"),
        ] {
            let failures = judged(&AIDS.replacen(from, to, 1), TEXT);
            assert!(failures.len() == 3 && failures.iter().any(|f| f.contains(why)), "{from}: {failures:?}");
        }
        let again = format!("{TEXT}ASHA: the stream was lost\n");
        assert!(judged(AIDS, &again).iter().any(|f| f.contains("whole stream")));
        assert!(judged(AIDS, &TEXT.replace("plays too", "")).iter().any(|f| f.contains("did not say")));
    }
}
