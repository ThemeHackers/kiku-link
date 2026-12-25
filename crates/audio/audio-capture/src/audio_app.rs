//! An app of the app picker, and the choice among its processes: the parts
//! of `apps` that are the same on every system.

use std::collections::BTreeMap;

/// An app with an audio session
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioApp {
    /// One of its processes that has a session (the app is followed by
    /// `exe`; [`find_process`] picks the process to capture)
    pub process_id: u32,
    /// Executable file name, e.g. "player.exe"
    pub exe: String,
    /// Display name as v1 shows it: "Music Player (player.exe)", or just
    /// the executable name when it has no description
    pub name: String,
}

/// v1's choice among the processes of one executable. `matches`: (pid,
/// parent pid) of each; `sessions`: PIDs with an audio session, in order.
pub(crate) fn pick_process(matches: &[(u32, u32)], sessions: &[u32]) -> Option<u32> {
    let parent: BTreeMap<u32, u32> = matches.iter().copied().collect();
    // The top of a tree: walk up while the parent is another match
    let top = |mut pid: u32| {
        for _ in 0..64 {
            match parent.get(&pid) {
                Some(&pp) if pp != pid && parent.contains_key(&pp) => pid = pp,
                _ => break,
            }
        }
        pid
    };
    // Prefer the instance that is playing audio (several may be running)
    if let Some(&pid) = sessions.iter().find(|p| parent.contains_key(p)) {
        return Some(top(pid));
    }
    // Otherwise the first root (lowest PID whose parent is not a match)
    parent
        .iter()
        .find(|(_, pp)| !parent.contains_key(pp))
        .map(|(&pid, _)| pid)
        .or_else(|| parent.keys().next().copied())
}

#[cfg(test)]
mod tests {
    use super::pick_process;

    #[test]
    fn pick_single() {
        assert_eq!(pick_process(&[(100, 4)], &[]), Some(100));
        assert_eq!(pick_process(&[], &[]), None);
    }

    #[test]
    fn pick_tree_top() {
        // A browser: 200 is the main process, 300/400 its children, 500 a
        // child of 300
        let m = [(300, 200), (200, 50), (400, 200), (500, 300)];
        assert_eq!(pick_process(&m, &[]), Some(200));
        // The child playing audio leads to the same top
        assert_eq!(pick_process(&m, &[999, 500]), Some(200));
    }

    #[test]
    fn pick_prefers_the_instance_with_audio() {
        // Two independent instances; the second one plays
        let m = [(100, 10), (700, 20), (800, 700)];
        assert_eq!(pick_process(&m, &[]), Some(100));
        assert_eq!(pick_process(&m, &[800]), Some(700));
    }

    #[test]
    fn pick_survives_cycles() {
        // Parent PIDs can be stale and point at a reused PID: no hang
        let m = [(100, 200), (200, 100)];
        assert!(pick_process(&m, &[]).is_some());
        assert!(pick_process(&m, &[100]).is_some());
        assert_eq!(pick_process(&[(5, 5)], &[]), Some(5));
    }
}
