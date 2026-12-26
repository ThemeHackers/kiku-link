//! The calls on the system the tests run on. What it grants differs (root, a
//! desktop user, a container), so the tests check that the threads really
//! have what the guard says, and print it.

#![cfg(target_os = "linux")]

use std::sync::Mutex;
use std::time::{Duration, Instant};

use linux_sys::thread_priority::{Granted, Level, PriorityGuard};

/// Policy (0 normal, 2 round robin), real-time priority and nice level of the
/// calling thread, as the kernel tells them
fn scheduling() -> (u32, u32, i32) {
    let stat = std::fs::read_to_string("/proc/thread-self/stat").unwrap();
    // The fields after the name, which may have spaces: the first is number 3
    let fields: Vec<&str> = stat[stat.rfind(')').unwrap() + 2..].split(' ').collect();
    let field = |number: usize| fields[number - 3];
    (field(41).parse().unwrap(), field(40).parse().unwrap(), field(19).parse().unwrap())
}

fn check(level: Level) {
    let before = scheduling();
    let guard = match PriorityGuard::raise(level) {
        Ok(guard) => guard,
        Err(e) => {
            println!("{level:?}: {e}");
            assert_eq!(scheduling(), before);
            return;
        }
    };
    println!("{level:?}: {}", guard.granted());
    let (policy, priority, nice) = scheduling();
    match guard.granted() {
        Granted::RealTime { priority: p, .. } => assert_eq!((policy, priority), (2, p)),
        Granted::Nice { level, .. } => assert_eq!((policy, nice), (before.0, level)),
        Granted::Already => assert_eq!(scheduling(), before),
    }
    // The threads it starts are normal ones
    let child = std::thread::spawn(scheduling).join().unwrap();
    if guard.granted() != Granted::Already {
        assert_eq!((child.0, child.1), (0, 0));
        assert!(child.2 >= 0);
    }
    drop(guard);
    assert_eq!(scheduling(), before);
}

/// A thread that runs for too long takes the priority of the other test's
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

#[test]
fn a_thread_gets_what_the_guard_says_and_gives_it_back() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    for level in [Level::ProAudio, Level::Audio, Level::Link] {
        std::thread::spawn(move || check(level)).join().unwrap();
    }
}

/// A thread that never pauses becomes a normal one, twice, and the process
/// lives
#[test]
fn a_thread_that_never_pauses_loses_its_priority() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    for round in 0..2 {
        std::thread::spawn(move || {
            let guard = PriorityGuard::raise(Level::ProAudio);
            let Ok(Granted::RealTime { .. }) = guard.as_ref().map(PriorityGuard::granted) else {
                println!("no real-time priority here: nothing to check");
                return;
            };
            let started = Instant::now();
            while started.elapsed() < Duration::from_millis(600) {
                std::hint::spin_loop();
            }
            assert_eq!(scheduling().0, 0, "round {round}");
        })
        .join()
        .unwrap();
    }
}
