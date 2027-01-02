//! What the core takes from the system (os-api), handed in from os-host

#[cfg(windows)]
use std::io;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::Mutex;
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(windows)]
use std::time::{Duration, Instant};

/// The first step of every mode of this program (and of its tests that use
/// the core), before anything uses the core or the crates below it
pub(crate) fn install() {
    bluecaster_core::os_hooks::install(Arc::new(host()));
    // The service and the processes it starts for a second adapter
    #[cfg(windows)]
    if win_sys::pipe::current_user_sid().is_ok_and(|s| s == win_sys::acl::SYSTEM_SID) {
        use_signed_firmware();
    }
}

/// The service takes a driver's firmware by its content only: what a signed
/// driver package installed, or a file BlueCaster itself downloads
#[cfg(windows)]
pub(crate) fn use_signed_firmware() {
    bt_chips::driver_files::use_only(signed_firmware);
}

#[cfg(windows)]
fn signed_firmware(path: &std::path::Path) -> io::Result<Option<Vec<u8>>> {
    // One read, up to a limit, for every question
    let data = win_sys::catalog::read(path)?;
    // Known without Windows
    if bluecaster_core::firmware::is_download(&data) {
        return Ok(Some(data));
    }
    WAIT.answer(|| win_sys::catalog::signed(&data))
}

/// While Windows starts, the service can be up before Cryptographic
/// Services, which are asked about the signed packages
#[cfg(windows)]
static WAIT: Wait = Wait::new(Duration::from_secs(20));

/// Time to wait for an answer: from the first question without one, for all
/// questions together. After it each file is asked about once, without
/// waiting. An answer to any question makes the whole time available again.
#[cfg(windows)]
struct Wait {
    whole: Duration,
    /// Until when; None: the last question was answered
    until: Mutex<Option<Instant>>,
    /// A question was given up ([`Wait::follow_up`])
    missed: AtomicBool,
}

#[cfg(windows)]
impl Wait {
    const AGAIN: Duration = Duration::from_millis(250);

    const fn new(whole: Duration) -> Wait {
        Wait { whole, until: Mutex::new(None), missed: AtomicBool::new(false) }
    }

    /// Asks until there is an answer or the time is over (the last question
    /// may take longer)
    fn answer<T>(&self, mut ask: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        // Never locked while asking or waiting
        let until = || self.until.lock().unwrap_or_else(|e| e.into_inner());
        // The question's own time counts too
        let asked = Instant::now();
        loop {
            let answer = ask();
            if answer.is_ok() {
                *until() = None;
                return answer;
            }
            let end = *until().get_or_insert(asked + self.whole);
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.missed.store(true, Ordering::Release);
                return answer;
            }
            std::thread::sleep(left.min(Wait::AGAIN));
        }
    }

    /// After each of `pauses`, if a question was given up: once `ask` has an
    /// answer, `again` looks at the files anew
    fn follow_up(&self, pauses: &[Duration], ask: impl Fn() -> bool, again: impl Fn()) {
        for pause in pauses {
            std::thread::sleep(*pause);
            if self.missed.load(Ordering::Acquire) && ask() {
                // Before: set again when a file is still without an answer
                self.missed.store(false, Ordering::Release);
                again();
            }
        }
    }
}

/// Firmware that could not be checked while Windows started: `refresh` looks
/// for it again once Cryptographic Services answer, in the first minutes
#[cfg(windows)]
pub(crate) fn follow_up_firmware(refresh: impl Fn() + Send + 'static) {
    let pauses = [10, 10, 20, 20, 60, 60, 120, 300].map(Duration::from_secs);
    let spawned = std::thread::Builder::new().name("firmware-again".into()).spawn(move || {
        WAIT.follow_up(
            &pauses,
            || win_sys::catalog::signed(b"any content").is_ok(),
            || {
                tracing::info!("driver files: they can be checked now, the adapters are looked at again");
                // What was found without an answer is kept that long
                std::thread::sleep(bt_chips::firmware_pick::KEEP);
                refresh();
            },
        );
    });
    if let Err(e) = spawned {
        tracing::warn!("driver files: cannot start the thread that looks again: {e}");
    }
}

/// The system this program runs on
#[cfg(any(windows, not(test)))]
pub(crate) fn host() -> os_host::HostOs {
    os_host::HostOs {}
}

/// Off Windows the unit tests run on the stand-in. Pairing files written on
/// the real system would leave a key in the user's keystore under the app's
/// own name. macOS ties the key to the program that made it, so the app would
/// then have to ask the user for access to it.
#[cfg(all(test, not(windows)))]
pub(crate) fn host() -> os_api::fake::FakeOs {
    os_api::fake::FakeOs::default()
}

#[cfg(all(test, not(windows)))]
mod stand_in_tests {
    #[test]
    fn the_tests_leave_the_users_keystore_alone() {
        super::install();
        let dir = std::env::temp_dir().join(format!("bluecaster-os-test-{}", std::process::id()));
        let file = dir.join("keys");
        bt_store::link_keys::store(&file, &[1, 2, 3, 4, 5, 6], &[7; 16], 4);
        // The stand-in's mark. The real system writes KEYSTORE_MAGIC, or plain
        // text without a keystore.
        assert!(std::fs::read(&file).unwrap().starts_with(os_api::secrets::MAGIC.as_slice()));
        assert!(crate::system::dpapi::read_secret(&file).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, windows))]
mod tests {
    /// Both cores of classic surround compare these times
    #[test]
    fn the_clicks_run_on_the_clock_every_process_shares() {
        super::install();
        for _ in 0..100 {
            let before = win_sys::perf::steady_us();
            let now = pipeline::clicks::now_us();
            let after = win_sys::perf::steady_us();
            // The two reads the clocks were tied by are a moment apart
            assert!(before <= now + 50 && now <= after + 50, "{before} {now} {after}");
        }
    }
}

#[cfg(all(test, windows))]
mod firmware_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn an_answer_is_waited_for_once() {
        let wait = Wait::new(Duration::from_millis(600));
        let no = || Err::<u8, _>(io::Error::from_raw_os_error(1062));
        // It comes while waiting
        let mut asked = 0;
        let answer = wait.answer(|| {
            asked += 1;
            if asked < 3 { no() } else { Ok(7) }
        });
        assert_eq!((answer.unwrap(), asked), (7, 3));
        // It never comes: the time is used up once, for all files
        let started = Instant::now();
        assert!(wait.answer(no).is_err());
        assert!(started.elapsed() >= Duration::from_millis(600));
        let mut asked = 0;
        for _ in 0..100 {
            let answer = wait.answer(|| {
                asked += 1;
                no()
            });
            assert_eq!(answer.unwrap_err().raw_os_error(), Some(1062));
        }
        assert_eq!(asked, 100);
        // After an answer there is time again
        assert_eq!(wait.answer(|| Ok(1)).unwrap(), 1);
        assert_eq!(*wait.until.lock().unwrap(), None);
        let started = Instant::now();
        assert!(wait.answer(no).is_err());
        assert!(started.elapsed() >= Duration::from_millis(600));
    }

    /// The time a question takes counts, and an answer to a file's first
    /// question brings the time back as any other does
    #[test]
    fn slow_questions_do_not_make_the_wait_longer() {
        let wait = Wait::new(Duration::from_millis(1000));
        let asked = Cell::new(0);
        let slow = || {
            asked.set(asked.get() + 1);
            std::thread::sleep(Duration::from_millis(400));
            Err::<u8, _>(io::Error::from_raw_os_error(1062))
        };
        let started = Instant::now();
        assert!(wait.answer(slow).is_err());
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(1000) && took < Duration::from_millis(2500), "{took:?}");
        // The time is over: one question for a file, no more
        asked.set(0);
        assert!(wait.answer(slow).is_err());
        assert_eq!(asked.get(), 1);
        assert_eq!(wait.answer(|| Ok(1)).unwrap(), 1);
        asked.set(0);
        assert!(wait.answer(slow).is_err());
        assert!(asked.get() > 1);
    }

    /// Several files at once share the time and do not wait for each other
    #[test]
    fn questions_at_once_share_the_time() {
        let wait = Wait::new(Duration::from_millis(600));
        let started = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let slow = || {
                        std::thread::sleep(Duration::from_millis(200));
                        Err::<u8, _>(io::Error::from_raw_os_error(1062))
                    };
                    assert!(wait.answer(slow).is_err());
                });
            }
        });
        assert!(started.elapsed() < Duration::from_millis(2000), "{:?}", started.elapsed());
    }

    /// Looked at again only after a question was given up, when there is an
    /// answer, and a limited number of times
    #[test]
    fn a_late_answer_is_followed_up() {
        let wait = Wait::new(Duration::ZERO);
        let (asked, looked) = (Cell::new(0), Cell::new(0));
        let run = |answers_from: i32, still_missing: bool| {
            asked.set(0);
            looked.set(0);
            let ask = || {
                asked.set(asked.get() + 1);
                asked.get() >= answers_from
            };
            let again = || {
                looked.set(looked.get() + 1);
                if still_missing {
                    assert!(wait.answer(|| Err::<u8, _>(io::Error::other("no answer"))).is_err());
                }
            };
            wait.follow_up(&[Duration::ZERO; 5], ask, again);
            (asked.get(), looked.get())
        };
        // Every file was answered
        assert!(wait.answer(|| Ok(1)).is_ok());
        assert_eq!(run(1, false), (0, 0));
        let miss = || assert!(wait.answer(|| Err::<u8, _>(io::Error::other("no answer"))).is_err());
        miss();
        // Another file's answer meanwhile does not hide that one
        assert!(wait.answer(|| Ok(1)).is_ok());
        assert_eq!(run(3, false), (3, 1));
        // No answer in all that time, then one that does not last
        miss();
        assert_eq!(run(99, false), (5, 0));
        assert_eq!(run(1, true), (5, 5));
    }

    /// A file larger than any driver's is a no, and is not read for the
    /// question whether it is a download either
    #[test]
    fn a_file_that_is_too_large_is_not_used() {
        let path = std::env::temp_dir().join(format!("bc-large-firmware-{}.bin", std::process::id()));
        std::fs::File::create(&path).unwrap().set_len((64 << 20) + 1).unwrap();
        assert!(signed_firmware(&path).is_err_and(|e| e.kind() == io::ErrorKind::FileTooLarge));
        std::fs::remove_file(&path).unwrap();
    }

    /// The Bluetooth firmware that Windows' own drivers and this PC's
    /// packages hold is accepted, the same with a byte more is not
    #[test]
    fn firmware_of_an_installed_driver_is_accepted_and_a_changed_one_is_not() {
        let store = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join(r"System32\DriverStore\FileRepository");
        let copy = std::env::temp_dir().join(format!("bc-signed-firmware-{}.bin", std::process::id()));
        let mut found = 0;
        for package in std::fs::read_dir(store).unwrap().flatten() {
            let name = package.file_name().to_string_lossy().to_lowercase();
            // Vendors' Bluetooth drivers, and one that every Windows has
            if !["ibtusb", "mtkbt", "rtkfilter", "rtkbt", "qcbt", "bth.inf"].iter().any(|p| name.starts_with(p)) {
                continue;
            }
            for file in std::fs::read_dir(package.path()).into_iter().flatten().flatten().map(|e| e.path()) {
                let kind = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                if !["sys", "dat", "bin", "hcd"].contains(&kind.as_str()) {
                    continue;
                }
                assert!(signed_firmware(&file).unwrap().is_some(), "{}", file.display());
                let mut data = std::fs::read(&file).unwrap();
                data.push(1);
                std::fs::write(&copy, &data).unwrap();
                assert!(signed_firmware(&copy).unwrap().is_none(), "{}", file.display());
                found += 1;
            }
        }
        println!("{found} files");
        assert!(found > 0);
        let _ = std::fs::remove_file(&copy);
    }
}
