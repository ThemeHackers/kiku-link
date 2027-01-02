//! The volume of the headphones (VCP), which follows the one of Windows and
//! the other way round. BlueCaster has a simulated Windows volume.

use super::Left;
use crate::regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Volume {
    /// Windows changes it, and the headphones were muted
    Set,
    /// A button changes it
    Button,
    /// The change counter moved, and nobody told BlueCaster
    CounterMoved,
    /// Two earbuds with different volumes, and a button on the right one
    Earbuds,
    /// A button just after BlueCaster's write
    ButtonAfterWrite,
    /// ... and just before it arrives
    ButtonBeforeWrite,
}

const FIRST: &str = "00:A2:D0:00:00:12";
const SECOND: &str = "00:A2:D0:00:00:13";
const SET: &str = "SET_ABSOLUTE_VOLUME";

/// A write as the headphones tell of it
#[derive(Debug, PartialEq)]
struct Write {
    operation: String,
    level: Option<u32>,
    /// ... with this error
    rejected: Option<String>,
}

fn writes(sink: &str) -> Vec<Write> {
    let line =
        regex(r"VCS: BlueCaster wrote (\w+)(?: (\d+))? \(counter \w+\): (?:rejected, error 0x([0-9A-F]+)|volume)");
    let write = |c: regex::Captures| Write {
        operation: c[1].to_string(),
        level: c.get(2).and_then(|level| level.as_str().parse().ok()),
        rejected: c.get(3).map(|error| error.as_str().to_string()),
    };
    line.captures_iter(sink).map(write).collect()
}

/// An operation, and the volume it set
type Accepted<'a> = (&'a str, Option<u32>);

fn accepted(writes: &[Write]) -> Vec<Accepted<'_>> {
    writes.iter().filter(|w| w.rejected.is_none()).map(|w| (w.operation.as_str(), w.level)).collect()
}

pub(super) fn check(volume: Volume, left: &Left) -> Vec<String> {
    let log = &left.bluecaster;
    let steps = regex(r"simulated Windows volume set to (\d+)/127 \(by VolumeSync\)");
    let steps: Vec<u32> = steps.captures_iter(log).filter_map(|c| c[1].parse().ok()).collect();
    let writes: Vec<Vec<Write>> = left.sinks.iter().map(|sink| writes(sink)).collect();
    let mut failures = Vec::new();
    let mut need = |line: &str, why: &str| {
        if !log.contains(line) {
            failures.push(why.to_string());
        }
    };
    need(
        "VCP: group volume 100/255 (50/127)",
        "BlueCaster did not take the volume of the headphones over, 100/255 (50/127)",
    );
    let changed = |address: &str, level: &str| format!("VCP: {address}: volume changed on the device to {level}");
    let during = format!("VCP: {FIRST}: volume changed on the device during a write of BlueCaster");
    // What the headphones accept, the simulated volumes, and how many writes
    // they reject
    let (wanted, expected_steps, rejections): (&[&[Accepted]], &[u32], usize) = match volume {
        Volume::Set => (&[&[(SET, Some(181)), ("UNMUTE", None)]], &[50], 0),
        Volume::Button => {
            need(&changed(FIRST, "200/255 (100/127)"), "BlueCaster did not log the volume change of the device");
            (&[&[]], &[50, 100], 0)
        }
        Volume::CounterMoved => {
            need("Invalid Change Counter (0x80), reading Volume State again", "BlueCaster did not read it again");
            need("Set Absolute Volume 181: retrying with change counter", "BlueCaster did not report the retry");
            (&[&[(SET, Some(181))]], &[50], 1)
        }
        Volume::Earbuds => {
            need(&changed(SECOND, "60/255 (30/127)"), "BlueCaster did not log the button of the right earbud");
            // The right one gets the volume of the left one first
            (&[&[(SET, Some(181)), (SET, Some(60))], &[(SET, Some(100)), (SET, Some(181))]], &[50, 30], 0)
        }
        Volume::ButtonAfterWrite | Volume::ButtonBeforeWrite => {
            need(&during, "BlueCaster did not notice the button during its write");
            need(&changed(FIRST, "40/255 (20/127)"), "BlueCaster did not follow the volume set on the device");
            if volume == Volume::ButtonAfterWrite {
                (&[&[(SET, Some(181))]], &[50, 20], 0)
            } else {
                need(
                    "not retried: the volume was changed on the device meanwhile",
                    "BlueCaster did not log why it did not try again",
                );
                (&[&[]], &[50, 20], 1)
            }
        }
    };
    if !left.sinks.iter().any(|sink| sink.contains("VCS: Volume State read:")) {
        failures.push("BlueCaster did not read the volume".into());
    }
    let taken: Vec<_> = writes.iter().map(|w| accepted(w)).collect();
    if taken != wanted {
        failures.push(format!("the headphones accepted {taken:?}, expected {wanted:?}"));
    }
    let rejected: Vec<_> = writes.iter().flatten().filter_map(|w| w.rejected.as_deref()).collect();
    if rejected.len() != rejections || rejected.iter().any(|error| *error != "80") {
        failures.push(format!("writes rejected with {rejected:?}, expected {rejections} with 80"));
    }
    if steps != expected_steps {
        failures.push(format!("steps of the simulated Windows volume {steps:?}, expected {expected_steps:?}"));
    }
    if volume == Volume::Set && !left.sinks[0].contains("volume 181, mute 0") {
        failures.push("the headphones did not end at volume 181, with sound".into());
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::Late;

    fn left(more: &str, steps: &[u32], sinks: &[&str]) -> Left {
        let steps: String =
            steps.iter().map(|n| format!("simulated Windows volume set to {n}/127 (by VolumeSync)\n")).collect();
        let sinks = sinks.iter().map(|s| format!("VCS: Volume State read: volume 100\n{s}")).collect();
        let bluecaster = format!("VCP: group volume 100/255 (50/127)\n{steps}{more}");
        Left { bluecaster, sinks, addresses: Vec::new(), late: Late::default() }
    }

    const WRITTEN: &str = "VCS: BlueCaster wrote SET_ABSOLUTE_VOLUME 181 (counter 0): volume 181, mute 1, counter 1\n";
    const UNMUTED: &str = "VCS: BlueCaster wrote UNMUTE (counter 1): volume 181, mute 0, counter 2\n";
    const REJECTED: &str = "VCS: BlueCaster wrote SET_ABSOLUTE_VOLUME 181 (counter 0): rejected, error 0x80\n";

    #[test]
    fn a_volume_that_does_not_follow_fails() {
        let good = [WRITTEN, UNMUTED].concat();
        assert_eq!(check(Volume::Set, &left("", &[50], &[&good])), Vec::<String>::new());
        assert_eq!(check(Volume::Set, &left("", &[50, 90], &[&good])).len(), 1);
        assert_eq!(check(Volume::Set, &left("", &[50], &[WRITTEN])).len(), 2, "still muted");
        assert_eq!(check(Volume::Set, &left("", &[50], &[&[REJECTED, &good].concat()])).len(), 1);
        assert_eq!(check(Volume::Set, &left("", &[50], &[&good, ""])).len(), 1, "another device");

        let told = format!("VCP: {FIRST}: volume changed on the device to 200/255 (100/127)");
        assert_eq!(check(Volume::Button, &left(&told, &[50, 100], &[""])), Vec::<String>::new());
        assert_eq!(check(Volume::Button, &left(&told, &[50, 100], &[WRITTEN])).len(), 1, "it came back");
        assert_eq!(check(Volume::Button, &left("", &[50], &[""])).len(), 2);
    }

    #[test]
    fn a_rejected_write_is_only_right_where_it_is_expected() {
        let retried = "Invalid Change Counter (0x80), reading Volume State again\n\
                       Set Absolute Volume 181: retrying with change counter 1";
        let both = [REJECTED, WRITTEN].concat();
        assert_eq!(check(Volume::CounterMoved, &left(retried, &[50], &[&both])), Vec::<String>::new());
        assert_eq!(check(Volume::CounterMoved, &left(retried, &[50], &[WRITTEN])).len(), 1);
        let other = both.replace("0x80", "0x81");
        assert_eq!(check(Volume::CounterMoved, &left(retried, &[50], &[&other])).len(), 1);

        let during = format!(
            "VCP: {FIRST}: volume changed on the device during a write of BlueCaster\n\
             VCP: {FIRST}: volume changed on the device to 40/255 (20/127)\n"
        );
        assert_eq!(check(Volume::ButtonAfterWrite, &left(&during, &[50, 20], &[WRITTEN])), Vec::<String>::new());
        let before = format!("{during}not retried: the volume was changed on the device meanwhile");
        assert_eq!(check(Volume::ButtonBeforeWrite, &left(&before, &[50, 20], &[REJECTED])), Vec::<String>::new());
        assert_eq!(check(Volume::ButtonBeforeWrite, &left(&during, &[50, 20], &[&both])).len(), 2);
    }
}
