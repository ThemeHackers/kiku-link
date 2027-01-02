//! The second run of a case with a pair: who plays then.

use super::super::{Behavior, HearingAidCase, LEFT_EAR, Left, PAIR_AGAIN_SECONDS, RIGHT_EAR};
use super::PER_SECOND;
use crate::regex;

/// The SDUs one side got in the second run, None when it did not play then.
/// `other`: what it was told of the other side at its start.
fn played(aids: &str, side: &str, other: u8) -> Option<u32> {
    let start = format!("asha: {side} start ");
    let (at, _) = aids.match_indices(&start).nth(1)?;
    let stop = regex(&format!(
        r"^asha: {side} start codec=1 type=0 volume=-?\d+ other={other}\n(?:asha: {side} (?:status|volume) .*\n)*asha: {side} stop frames=(\d+) lost=0 bad=0\n"
    ));
    stop.captures(&aids[at..]).and_then(|c| c[1].parse().ok())
}

pub fn judge(case: &HearingAidCase, left: &Left, failures: &mut Vec<String>) -> String {
    let (left_on, right_on) = (case.behavior != Behavior::LeftOffThen, case.behavior != Behavior::RightOffThen);
    let mut says = |line: &str| {
        if !left.second.contains(line) {
            failures.push(format!("second run: BlueCaster did not say \"{line}\""));
        }
    };
    if left_on && right_on {
        says("the other side of the pair connected without a search");
    } else if left_on {
        says("the other side of the pair did not answer");
        says("[Streaming] Connected: one hearing aid");
    } else {
        says("the saved hearing aid is not there, connecting the other one of its pair");
        says("[Streaming] Connected: one hearing aid");
    }
    let mut details = Vec::new();
    for (side, on, other) in [(LEFT_EAR.side, left_on, 0), (RIGHT_EAR.side, right_on, u8::from(left_on))] {
        let least = PER_SECOND * (PAIR_AGAIN_SECONDS - 1);
        match played(&left.aids, side, other) {
            Some(frames) if on && frames >= least => details.push(format!("{side} {frames}")),
            None if !on => details.push(format!("{side} off")),
            got => failures.push(format!("second run: {side}: {got:?} SDUs without a loss, on: {on}")),
        }
    }
    format!("again {}", details.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_second_start_counts() {
        let first = "asha: left start codec=1 type=0 volume=-20 other=0\nasha: left stop frames=300 lost=0 bad=0\n";
        let second = "asha: left link down frames=300 lost=0 bad=0\nasha: left status 2 16\n\
                      asha: left start codec=1 type=0 volume=-20 other=0\nasha: left status 1\n\
                      asha: left stop frames=250 lost=0 bad=0\n";
        assert_eq!(played(first, "left", 0), None);
        let both = format!("{first}{second}");
        assert_eq!((played(&both, "left", 0), played(&both, "left", 1)), (Some(250), None));
        assert_eq!(played(&both.replace("frames=250 lost=0", "frames=250 lost=1"), "left", 0), None);
    }
}
