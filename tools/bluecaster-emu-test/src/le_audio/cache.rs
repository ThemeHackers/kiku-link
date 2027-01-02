//! What BlueCaster keeps of the headphones' GATT services: on the second link
//! it looks for them again only if they have changed.

use super::Left;
use crate::regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cache {
    /// The Database Hash is the same
    Kept,
    /// ... and here not
    Changed,
    /// There is no hash, and no Service Changed comes
    WithoutHash,
    /// ... or it comes
    WithoutHashChanged,
}

pub(super) fn check(cache: Cache, left: &Left) -> Vec<String> {
    let log = &left.bluecaster;
    let count = |pattern: &str| regex(pattern).find_iter(log).count();
    let services = regex(r"LE Audio: \S+: (\d+) services, \d+ characteristics");
    let lists: Vec<u32> = services.captures_iter(log).filter_map(|c| c[1].parse().ok()).collect();
    let skipped = count(r"services unchanged \(Database Hash\), discovery skipped");
    let used = count(r"kept services used \(Service Changed, no Database Hash\)");
    let mut failures = Vec::new();
    let mut need = |is: bool, why: String| {
        if !is {
            failures.push(why);
        }
    };
    let same = lists.len() >= 2 && lists[1] == lists[0];
    let one_more = |last: Option<&u32>| last.is_some_and(|last| *last == lists[0] + 1);
    match cache {
        Cache::Kept | Cache::Changed => {
            need(
                count("services kept with their Database Hash") > 0,
                "the first link did not keep the services with their hash".into(),
            );
            if cache == Cache::Kept {
                need(skipped == 1, format!("discovery skipped {skipped} time(s), expected once"));
                need(same, format!("service lists {lists:?}: those kept should be those found"));
            } else {
                need(left.sinks[0].contains("database changed"), "the headphones did not change their services".into());
                need(skipped == 0, "discovery was skipped although the services changed".into());
                need(
                    count(r"Database Hash changed \(0x00\), discovering the services") > 0,
                    "the changed Database Hash was not noticed".into(),
                );
                need(one_more(lists.get(1)), format!("service lists {lists:?}: the added service was not found"));
            }
        }
        Cache::WithoutHash => {
            need(
                count(r"no usable Database Hash \(0x00, 0 bytes\): kept, Service Changed tells of changes") > 0,
                "the empty Database Hash was not taken as none with Service Changed".into(),
            );
            let skipped = count(r"kept services used \(Service Changed, no Database Hash\), discovery skipped");
            need(skipped == 1, format!("kept services used {skipped} time(s), expected once"));
            need(same, format!("service lists {lists:?}: those kept should be those found"));
        }
        Cache::WithoutHashChanged => {
            need(
                left.sinks[0].contains("Service Changed indicated"),
                "the headphones did not indicate Service Changed".into(),
            );
            need(used > 0, "the second link did not use the kept services".into());
            need(
                count(r"kept services dropped \(Service Changed\)") > 0,
                "Service Changed did not drop the kept services".into(),
            );
            need(
                lists.len() >= 3 && one_more(lists.last()),
                format!("service lists {lists:?}: the added service was not found"),
            );
        }
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::Late;

    fn failures(cache: Cache, log: &str, sink: &str) -> usize {
        let left =
            Left { bluecaster: log.into(), sinks: vec![sink.into()], addresses: Vec::new(), late: Late::default() };
        check(cache, &left).len()
    }

    fn list(services: u32) -> String {
        format!("LE Audio: x: {services} services, 20 characteristics\n")
    }

    #[test]
    fn a_cache_that_is_wrong_is_found() {
        const KEPT: &str = "services kept with their Database Hash\n";
        const SKIPPED: &str = "services unchanged (Database Hash), discovery skipped\n";
        const NOTICED: &str = "Database Hash changed (0x00), discovering the services\n";
        let good = [KEPT, &list(7), SKIPPED, &list(7)].concat();
        assert_eq!(failures(Cache::Kept, &good, ""), 0);
        assert_eq!(failures(Cache::Kept, &good.replace(SKIPPED, ""), ""), 1);
        assert_eq!(failures(Cache::Kept, &[KEPT, &list(7), SKIPPED, &list(6)].concat(), ""), 1);
        assert_eq!(failures(Cache::Changed, &good, "database changed"), 3);
        let good = [KEPT, &list(7), NOTICED, &list(8)].concat();
        assert_eq!(failures(Cache::Changed, &good, "database changed"), 0);
        assert_eq!(failures(Cache::Changed, &good, ""), 1);
        assert_eq!(failures(Cache::Changed, "", "database changed"), 3);
    }

    #[test]
    fn a_cache_without_a_hash_is_judged() {
        const KEPT: &str = "no usable Database Hash (0x00, 0 bytes): kept, Service Changed tells of changes\n";
        const USED: &str = "kept services used (Service Changed, no Database Hash), discovery skipped\n";
        const DROPPED: &str = "kept services dropped (Service Changed)\n";
        let good = [KEPT, &list(7), USED, &list(7)].concat();
        assert_eq!(failures(Cache::WithoutHash, &good, ""), 0);
        assert_eq!(failures(Cache::WithoutHash, &good.replace(USED, ""), ""), 1);
        let changed = [&good[..], DROPPED, &list(8)].concat();
        assert_eq!(failures(Cache::WithoutHashChanged, &changed, "Service Changed indicated"), 0);
        assert_eq!(failures(Cache::WithoutHashChanged, &changed, ""), 1);
        assert_eq!(failures(Cache::WithoutHashChanged, &good, "Service Changed indicated"), 2);
    }
}
