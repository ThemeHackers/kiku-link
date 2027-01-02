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
    has_what_it_says(level, guard, before);
}

fn has_what_it_says(level: Level, guard: PriorityGuard, before: (u32, u32, i32)) {
    // RealtimeKit may only be starting
    let asked = Instant::now();
    while guard.granted() == Granted::Later {
        assert!(asked.elapsed() < Duration::from_secs(20), "neither an answer nor the end of the wait for it");
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("{level:?}: {}", guard.granted());
    let (policy, priority, nice) = scheduling();
    match guard.granted() {
        Granted::RealTime { priority: p, .. } => assert_eq!((policy, priority), (2, p)),
        Granted::Nice { level, .. } => assert_eq!((policy, nice), (before.0, level)),
        Granted::Already | Granted::Nothing => assert_eq!(scheduling(), before),
        Granted::Later => unreachable!(),
    }
    // The threads it starts are normal ones
    let child = std::thread::spawn(scheduling).join().unwrap();
    if !matches!(guard.granted(), Granted::Already | Granted::Nothing) {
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

/// A system bus that takes connections and never answers, as when it hangs or
/// RealtimeKit is slow to start. In a process of its own, for the address
#[test]
fn a_bus_that_hangs_does_not_hold_a_thread_up() {
    const INNER: &str = "BLUECASTER_TEST_HUNG_BUS";
    if std::env::var_os(INNER).is_some() {
        let before = scheduling();
        let guard = PriorityGuard::raise(Level::Audio).expect("nothing is known yet");
        // It did not wait for the answer, which has a second to come
        assert_eq!(guard.granted(), Granted::Later);
        return has_what_it_says(Level::Audio, guard, before);
    }
    let socket = std::env::temp_dir().join(format!("bluecaster-hung-bus-{}", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let inner = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_bus_that_hangs_does_not_hold_a_thread_up", "--nocapture"])
        .env(INNER, "1")
        .env("DBUS_SYSTEM_BUS_ADDRESS", format!("unix:path={}", socket.display()))
        .output();
    let _ = std::fs::remove_file(&socket);
    let inner = inner.unwrap();
    let said = [inner.stdout, inner.stderr].map(|s| String::from_utf8_lossy(&s).into_owned()).concat();
    assert!(inner.status.success(), "{said}");
}

/// No sleep is caused: only that a watch starts, or says why not, and ends
#[test]
fn a_sleep_watch_starts_and_stops() {
    for _ in 0..5 {
        match linux_sys::sleep::SleepWatch::new(|_| {}) {
            Ok(watch) => std::thread::spawn(move || drop(watch)).join().unwrap(),
            Err(e) => println!("no sleep watch here: {e}"),
        }
    }
}
