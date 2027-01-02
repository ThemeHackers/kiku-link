//! Two earbuds that are a coordinated set (CSIP). BlueCaster is told of one of
//! them, finds the other by the key of the set, and locks both while it sets
//! up the stream: in the order of their ranks, and back.

use super::Left;
use crate::regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Set {
    Found,
    /// The key is encrypted, and the earbud BlueCaster is told of is the
    /// second
    Encrypted,
    /// The second one is out of range
    Missing,
    /// BlueCaster is told of both
    BothNamed,
    /// The first one leaves and comes back
    LinkLoss,
    /// Another client has the lock of the second one, twice
    Denied,
    /// They cannot be locked
    NoLock,
    /// They are paired already, and only then known as a set
    Bonded,
    /// They tell of a change while they play. Then (but for [`Change::Size`])
    /// the first one leaves and comes back, so that the set is put together
    /// again
    Changed(Change),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Another key, which is encrypted
    Key,
    /// Each has the rank of the other
    Rank,
    /// There are three now
    Size,
    /// The second one tells of a key that is none, one that is not its own,
    /// and a size of 0
    Wrong,
}

const LOCKED: &str = "locked by BlueCaster";
const RELEASED: &str = "released by BlueCaster";
const DENIED: &str = "denied, another coordinator holds it";

/// Which earbud's lock did what, in order
fn locks(sinks: &[String]) -> Vec<(usize, String)> {
    let line = regex(r"(?m)CSIS lock at (\d+\.\d+): (.*?)\s*$");
    let mut events: Vec<(f64, usize, String)> = Vec::new();
    for (i, log) in sinks.iter().enumerate() {
        events.extend(line.captures_iter(log).map(|c| (c[1].parse().unwrap_or_default(), i, c[2].to_string())));
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    events.into_iter().map(|(_, i, what)| (i, what)).collect()
}

/// BlueCaster followed the change, or kept what it knew
fn check_change(change: Change, left: &Left) -> Vec<String> {
    let log = &left.bluecaster;
    let mut failures = Vec::new();
    let [first, second] = &left.addresses[..] else { return vec!["there are no two earbuds".into()] };
    let size_now = if change == Change::Size { 3 } else { 2 };
    let changed = regex(&format!(r"its set changed: now rank \d of {size_now} in")).find_iter(log).count();
    // The set of the last set-up, and which comes first
    let (changes, set, [a, b]) = match change {
        Change::Key => (2, 1, [first, second]),
        Change::Rank => (2, 0, [second, first]),
        Change::Size => (2, 0, [first, second]),
        Change::Wrong => (0, 0, [first, second]),
    };
    if changed != changes {
        failures.push(format!("CSIP followed {changed} change(s), expected {changes}"));
    }
    let streams = regex(r"CSIP: streaming to coordinated set .*");
    let last = streams.find_iter(log).last().map_or("", |line| line.as_str().trim_end());
    let wanted = format!("CSIP: streaming to coordinated set {set}, 2 of 2 members: {a} rank 1, {b} rank 2");
    if last != wanted {
        failures.push(format!("the last set-up was \"{last}\", expected \"{wanted}\""));
    }
    if change == Change::Wrong {
        for why in [
            "told a SIRK of a wrong length: its set stays as it was",
            "the SIRK read is not the one told after a change: its set stays as it was",
            "told a malformed size or rank: its set stays as it was",
        ] {
            if !log.contains(why) {
                failures.push(format!("bluecaster.log: no \"{why}\""));
            }
        }
    }
    if change != Change::Size && !log.contains("LE Audio stream restored") {
        failures.push("the stream was not set up again after the link loss".into());
    }
    failures
}

fn check_locks(set: Set, left: &Left) -> Vec<String> {
    let (log, events) = (&left.bluecaster, locks(&left.sinks));
    let mut failures = Vec::new();
    match set {
        // The lock of the lost link goes with it
        Set::LinkLoss | Set::Bonded | Set::Changed(_) => return failures,
        Set::NoLock => {
            if !log.contains("not every member has a Set Member Lock: ordered access without locking") {
                failures.push("BlueCaster did not report the set without a lock".into());
            }
            if !events.is_empty() {
                failures.push(format!("lock requests to members without a lock: {events:?}"));
            }
            return failures;
        }
        _ => {}
    }
    let (first, second) = if set == Set::Encrypted { (1, 0) } else { (0, 1) };
    let mut wanted = match set {
        Set::Missing => vec![(first, LOCKED), (first, RELEASED)],
        _ => vec![(first, LOCKED), (second, LOCKED), (second, RELEASED), (first, RELEASED)],
    };
    if set == Set::Denied {
        let attempt = [(first, LOCKED), (second, DENIED), (first, RELEASED)];
        wanted.splice(0..0, [attempt; 2].concat());
        let told = log.matches("Lock Denied by").count();
        if told != 2 {
            failures.push(format!("BlueCaster reported {told} Lock Denied answers (expected 2)"));
        }
    }
    if !events.iter().map(|(i, what)| (*i, what.as_str())).eq(wanted.iter().copied()) {
        failures.push(format!("locks of the earbuds: {events:?}, expected {wanted:?}"));
    }
    let members = if set == Set::Missing { 1 } else { 2 };
    if !log.contains(&format!("CSIP: coordinated set 0 locked ({members} member(s), in rank order)")) {
        failures.push("BlueCaster did not report the set locked".into());
    }
    if log.contains("without the lock") {
        failures.push("BlueCaster streamed without the lock".into());
    }
    failures
}

pub(super) fn check(set: Set, left: &Left) -> Vec<String> {
    if let Set::Changed(change) = set {
        return check_change(change, left);
    }
    let log = &left.bluecaster;
    let mut failures = Vec::new();
    let mut need = |line: &str, why: String| {
        if !regex(line).is_match(log) {
            failures.push(why);
        }
    };
    if set == Set::Bonded {
        for (line, why) in [
            (
                r"CSIP: 1 known coordinated set\(s\) of 2 bonded device\(s\)",
                "CSIP did not load the SIRKs kept for both bonded earbuds",
            ),
            (
                r"belongs to coordinated set 0 \(bonded member\): connecting it",
                "CSIP did not find the second earbud as a bonded member",
            ),
            ("CSIP: streaming to coordinated set 0, 2 of 2 members", "CSIP did not stream to both earbuds"),
        ] {
            need(line, why.into());
        }
        return failures;
    }
    need("CSIP: crypto self-check passed", "CSIP crypto self-check did not pass".into());
    let [first, second] = &left.addresses[..] else { return vec!["there are no two earbuds".into()] };
    let kind = if set == Set::Encrypted { "encrypted" } else { "plaintext" };
    let there = if set == Set::Missing { &left.addresses[..1] } else { &left.addresses[..] };
    for address in there {
        let line = format!(r"{address}: member of coordinated set 0, rank \d of 2 \({kind}");
        need(&line, format!("CSIP: {address} not read as a member of the set ({kind} SIRK)"));
    }
    if set == Set::Missing {
        need("CSIP: only 1 of 2 members of coordinated set 0 found", "no warning about the missing set member".into());
        need(
            "streaming to coordinated set 0, 1 of 2 members",
            "CSIP did not stream to the member that is there".into(),
        );
    }
    if set == Set::LinkLoss {
        for (line, why) in [
            (r"LE Audio: 1 device\(s\) left the stream, 1 play on", "the other earbud did not play on alone"),
            ("LE Audio stream restored", "the stream was not set up again after the link loss"),
        ] {
            need(line, why.into());
        }
        let line = format!(r"{first} \(rank \d of coordinated set 0\) disconnected");
        need(&line, "CSIP did not see the member disconnect".into());
        if log.contains("*** LE Audio stream lost") {
            failures.push("the whole stream was lost, not only the earbud".into());
        }
    }
    if !left.sinks.iter().any(|sink| sink.contains(&format!("CSIS SIRK read ({kind})"))) {
        failures.push(format!("the earbuds did not give a {kind} SIRK"));
    }
    failures.extend(check_locks(set, left));
    let found = regex(&format!(r#"{second} "[^"]*" belongs to coordinated set 0 \(RSI\)"#)).is_match(log);
    match (set, found) {
        (Set::Missing, true) => failures.push("the missing member was found after all".into()),
        (Set::BothNamed, true) => failures.push("CSIP looked for a member that was named already".into()),
        (Set::Missing | Set::BothNamed, false) | (_, true) => {}
        (_, false) => failures.push(format!("CSIP did not find {second} by its RSI")),
    }
    if set != Set::Missing {
        let line = regex(r"CSIP: streaming to coordinated set 0, 2 of 2 members: (\S+) rank (\d), (\S+) rank (\d)");
        let streams: Vec<[&str; 4]> = line.captures_iter(log).map(|c| c.extract().1).collect();
        let expected = if set == Set::LinkLoss { 2 } else { 1 };
        if streams.len() != expected {
            failures.push(format!("CSIP: {} set-ups with both members (expected {expected})", streams.len()));
        }
        for [a, rank_a, b, rank_b] in streams {
            let both = [[a, b], [b, a]].contains(&[first.as_str(), second.as_str()]);
            if [rank_a, rank_b] != ["1", "2"] || !both {
                failures.push(format!("CSIP: members not in order: {a} rank {rank_a}, {b} rank {rank_b}"));
            }
        }
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::Late;

    const A: &str = "00:A2:D0:00:00:12";
    const B: &str = "00:A2:D0:00:00:13";

    fn left() -> Left {
        let bluecaster = format!(
            "CSIP: crypto self-check passed\n{A}: member of coordinated set 0, rank 1 of 2 (plaintext SIRK)\n\
             {B} \"BlueCaster LE R\" belongs to coordinated set 0 (RSI)\n\
             {B}: member of coordinated set 0, rank 2 of 2 (plaintext SIRK)\n\
             CSIP: coordinated set 0 locked (2 member(s), in rank order)\n\
             CSIP: streaming to coordinated set 0, 2 of 2 members: {A} rank 1, {B} rank 2\n"
        );
        let sinks = vec![
            format!(
                "L: CSIS SIRK read (plaintext)\nL: CSIS lock at 7.000001: {LOCKED}\nL: CSIS lock at 9.5: {RELEASED}\n"
            ),
            format!("R: CSIS lock at 7.000002: {LOCKED}\nR: CSIS lock at 9.4: {RELEASED}\n"),
        ];
        Left { bluecaster, sinks, addresses: vec![A.into(), B.into()], late: Late::default() }
    }

    #[test]
    fn a_set_that_is_not_found_or_locked_in_order_fails() {
        assert_eq!(check(Set::Found, &left()), Vec::<String>::new());
        for (from, to, failures) in [
            ("self-check passed", "", 1),
            ("rank 2 of 2 (plaintext", "rank 2 of 2 (encrypted", 1),
            ("(RSI)", "(bonded member)", 1),
            (" locked (2 member(s)", " locked (1 member(s)", 1),
            ("rank 1, ", "rank 2, ", 1),
            ("streaming to", "streaming without the lock to", 2),
        ] {
            let left = Left { bluecaster: left().bluecaster.replacen(from, to, 1), ..left() };
            assert_eq!(check(Set::Found, &left).len(), failures, "{from}");
        }
        for (i, from, to) in [
            (0, "SIRK read", ""),
            (0, "9.5", "9.3"),
            (1, "7.000002", "7.000000"),
            (1, LOCKED, DENIED),
            (1, RELEASED, "released, its holder disconnected"),
        ] {
            let mut left = left();
            left.sinks[i] = left.sinks[i].replacen(from, to, 1);
            assert_eq!(check(Set::Found, &left).len(), 1, "{from}");
        }
    }

    #[test]
    fn no_case_passes_for_another() {
        for set in [Set::Encrypted, Set::Missing, Set::BothNamed, Set::LinkLoss, Set::Denied, Set::NoLock, Set::Bonded]
        {
            assert!(!check(set, &left()).is_empty(), "{set:?}");
        }
        for change in [Change::Key, Change::Rank, Change::Size, Change::Wrong] {
            assert!(!check(Set::Changed(change), &left()).is_empty(), "{change:?}");
        }
    }

    #[test]
    fn a_change_that_is_not_followed_fails() {
        let after = |changes: usize, last: &str| {
            let changed = "CSIP: device 0: its set changed: now rank 2 of 2 in coordinated set 0\n".repeat(changes);
            let again = format!("CSIP: streaming to coordinated set {last}\nLE Audio stream restored\n");
            Left { bluecaster: left().bluecaster + &changed + &again, ..left() }
        };
        let ranks = format!("0, 2 of 2 members: {B} rank 1, {A} rank 2");
        assert_eq!(check(Set::Changed(Change::Rank), &after(2, &ranks)), Vec::<String>::new());
        assert_eq!(check(Set::Changed(Change::Rank), &after(1, &ranks)).len(), 1);
        let alone = format!("1, 1 of 2 members: {A} rank 1");
        assert_eq!(check(Set::Changed(Change::Key), &after(2, &alone)).len(), 1);
    }
}
