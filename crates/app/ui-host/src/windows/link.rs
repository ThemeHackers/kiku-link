//! The way to the core on Windows: the service's pipe when a core runs as a
//! service (checked first: [`open_service`]), else the user's Named Pipe. A
//! core that does not run is started.

use std::process::Child;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use tokio::net::windows::named_pipe::NamedPipeClient;

use super::{Host, Status, lock};
use crate::APP_VERSION;
use crate::service::Route;

/// The connection to the core
pub(super) type Stream = NamedPipeClient;

/// The user's pipe, and the core started for it
pub(super) struct Address {
    pipe: String,
    /// Kept from one connection to the next: a core that ends while it
    /// starts has its pipe open already, and is not started again at once
    core: Mutex<OwnCore>,
}

/// All pipe instances busy: try again shortly
const ERROR_PIPE_BUSY: i32 = 231;
/// How long a core that runs may take to create its pipe: seconds on a busy
/// PC, and only one that hangs takes this long
const CORE_START_WAIT: Duration = Duration::from_secs(60);
/// Between two starts of a core that does not come up or crashes again. A
/// crash writes a crash report, and each start opens the adapter: often
/// enough for a cause that goes away (an adapter plugged in again), seldom
/// enough to show the window's message in between.
const CORE_RESPAWN_INTERVAL: Duration = Duration::from_secs(30);
/// Reading the service add-on's state again while it is stopped or needs
/// an update
const SERVICE_RECHECK: Duration = Duration::from_secs(2);

/// The user's pipe; Err: why it has no name
pub(super) fn address() -> Result<Address, String> {
    let sid = win_sys::pipe::current_user_sid().map_err(|e| format!("user SID: {e}"))?;
    let core = OwnCore::new(Box::new(spawn_core), CORE_START_WAIT, CORE_RESPAWN_INTERVAL);
    Ok(Address { pipe: ipc::pipe_name(&sid), core: Mutex::new(core) })
}

/// The user's own core: whether it was started here, and how that went
struct OwnCore {
    start: Box<dyn Fn() -> Result<Child, String> + Send>,
    /// [`CORE_START_WAIT`]
    start_wait: Duration,
    /// [`CORE_RESPAWN_INTERVAL`]
    respawn: Duration,
    /// The core started last, while it runs
    running: Option<Child>,
    started: Option<Instant>,
    /// Since when a pipe is waited for
    waiting: Option<Instant>,
    /// The last start failed (the reason is the status already)
    failed: bool,
    /// The pipe was there since the last start
    served: bool,
    /// When a core that had opened its pipe and crashed was last started again at once
    forgiven: Option<Instant>,
}

/// What a look for the user's pipe found
enum Look {
    Pipe(NamedPipeClient),
    Busy,
    /// Not there yet
    None,
}

impl OwnCore {
    fn new(start: Box<dyn Fn() -> Result<Child, String> + Send>, start_wait: Duration, respawn: Duration) -> OwnCore {
        OwnCore {
            start,
            start_wait,
            respawn,
            running: None,
            started: None,
            waiting: None,
            failed: false,
            served: false,
            forgiven: None,
        }
    }

    /// Opens the pipe `name`. While there is none: starts the core when none
    /// runs, and sets the status when it does not come up.
    fn look(&mut self, host: &Host, name: &str) -> Look {
        match ClientOptions::new().open(name) {
            Ok(pipe) => {
                (self.waiting, self.failed, self.served) = (None, false, true);
                return Look::Pipe(pipe);
            }
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => return Look::Busy,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Look::None,
        }
        if host.updating() {
            self.waiting = None;
            return Look::None;
        }
        self.look_at_process(host);
        let now = Instant::now();
        let waiting = *self.waiting.get_or_insert(now);
        // Never a second one while the first still starts: it would find
        // the first one and end
        if self.running.is_none() && self.started.is_none_or(|t| t.elapsed() >= self.respawn) {
            if self.failed {
                self.waiting = Some(now);
            }
            (self.started, self.failed, self.served) = (Some(now), false, false);
            match (self.start)() {
                Ok(child) => self.running = Some(child),
                Err(detail) => {
                    // Keep looking: the user may start it by hand
                    host.set_status(Status::CoreMissing { detail });
                    self.failed = true;
                }
            }
        } else if !self.failed && waiting.elapsed() >= self.start_wait {
            host.set_status(no_pipe());
        }
        Look::None
    }

    /// Whether the core started here has ended, and how
    fn look_at_process(&mut self, host: &Host) {
        let Some(child) = &mut self.running else { return };
        match child.try_wait() {
            Ok(None) => return,
            // Without an error: another core was faster (its pipe comes), or
            // this one was told to exit
            Ok(Some(status)) if status.success() => {
                tracing::info!("the core started here has ended (exit code 0)");
                if self.served {
                    self.started = None;
                }
            }
            Ok(Some(status)) => {
                // Logged each time, the same status only once
                let detail = stopped(status.code().unwrap_or(-1));
                tracing::warn!("{detail}");
                // One crash of a core that ran: started again at once, and
                // the window only connects anew
                if self.served && self.forgiven.is_none_or(|t| t.elapsed() >= self.respawn) {
                    self.forgiven = Some(Instant::now());
                    self.started = None;
                } else {
                    host.set_status(Status::CoreMissing { detail });
                    self.failed = true;
                }
            }
            Err(e) => tracing::warn!("the core started here cannot be watched: {e}"),
        }
        self.running = None;
    }
}

/// A crash's code is known by its hexadecimal form
fn stopped(code: i32) -> String {
    let code = if code < 0 { format!("{code:#X}") } else { code.to_string() };
    format!("kikulink-core.exe stopped (exit code {code})")
}

/// Connected, but the core does not finish its start
pub(super) fn silent() -> Status {
    Status::CoreMissing { detail: "kikulink-core.exe is not responding".into() }
}

fn no_pipe() -> Status {
    Status::CoreMissing { detail: "kikulink-core.exe did not open its pipe".into() }
}

/// Opens the pipe, starting the core when it does not exist. Only the new
/// name: a 2.0.x core that still runs (only the old name) is not connected
/// to; the core started here asks it to exit and takes over (resident.rs).
pub(super) async fn connect(host: &Host, address: &Address) -> Stream {
    loop {
        // The service add-on decides which core serves the window. Read
        // again each round: an update, a start or a removal shows at once.
        match crate::service::current() {
            Route::NotAdded => {}
            Route::Running { .. } => {
                match open_service() {
                    Service::Pipe(pipe) => {
                        host.service.store(true, Ordering::Release);
                        return pipe;
                    }
                    // Starting: its pipe comes shortly. Never a core of
                    // our own beside the service.
                    Service::None | Service::Busy => tokio::time::sleep(Duration::from_millis(200)).await,
                    Service::Untrusted(reason) => {
                        host.set_status(Status::ServiceUntrusted { reason });
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    }
                }
                continue;
            }
            Route::Stopped { .. } => {
                host.set_status(Status::ServiceStopped);
                tokio::time::sleep(SERVICE_RECHECK).await;
                continue;
            }
            Route::NeedsUpdate { version } => {
                host.set_status(Status::ServiceNeedsUpdate { version, app: APP_VERSION.into() });
                tokio::time::sleep(SERVICE_RECHECK).await;
                continue;
            }
            Route::AppOlder { version } => {
                host.set_status(Status::ServiceNewer { version, app: APP_VERSION.into() });
                tokio::time::sleep(SERVICE_RECHECK).await;
                continue;
            }
        }
        match open_service() {
            Service::Pipe(pipe) => {
                host.service.store(true, Ordering::Release);
                return pipe;
            }
            Service::None => {}
            Service::Busy => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            Service::Untrusted(reason) => {
                // Someone else serves the service's name: not trusted, and
                // no core of our own started beside the service
                host.set_status(Status::ServiceUntrusted { reason });
                tokio::time::sleep(Duration::from_secs(10)).await;
                continue;
            }
        }
        let look = lock(&address.core).look(host, &address.pipe);
        match look {
            Look::Pipe(pipe) => {
                // The per-user name is derivable from this user's SID,
                // so whoever serves it must prove to be this user's own
                // core beside this program before anything is sent to
                // it (a squatter would receive every request)
                match check_user_server(&pipe) {
                    Ok(()) => {
                        host.service.store(false, Ordering::Release);
                        return pipe;
                    }
                    Err(reason) => {
                        tracing::warn!("IPC: per-user pipe not trusted: {reason}");
                        host.set_status(Status::Rejected { reason });
                        tokio::time::sleep(Duration::from_secs(10)).await;
                        continue;
                    }
                }
            }
            Look::Busy => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            Look::None => {}
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The service's pipe (a core running as a service), once its server is
/// the service folder's core (a test instance: the core beside this
/// program) and, for the real service, runs in
/// session 0 and is the process the service control manager runs as the
/// installed service (service_trust::service_server_trusted).
///
/// A user cannot read a SYSTEM process's token. What the user can read
/// instead: the server's session (0, where no program the user starts
/// runs), its program, and the manager's record of the service (its
/// configured program and its process id), through read-only queries.
fn open_service() -> Service {
    let pipe = match win_sys::pipe_peer::open_client(&ipc::service_pipe_name()) {
        Ok(p) => p,
        Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => return Service::Busy,
        Err(_) => return Service::None,
    };
    // The real service runs the service folder's copy of the core; only a
    // test instance's runs beside this program
    let beside = match std::env::current_exe() {
        Ok(exe) => exe.with_file_name(service_trust::CORE_EXE),
        Err(e) => return Service::Untrusted(e.to_string()),
    };
    match check_server(&pipe, &beside) {
        Ok(()) => Service::Pipe(pipe),
        Err(why) => Service::Untrusted(why),
    }
}

enum Service {
    /// No core runs as a service
    None,
    Busy,
    Pipe(NamedPipeClient),
    /// Another program serves the name: why
    Untrusted(String),
}

/// Whether the process serving `pipe` is the service's core (a test
/// instance: `beside`), checked the one way every client checks it
fn check_server(pipe: &NamedPipeClient, beside: &std::path::Path) -> Result<(), String> {
    use std::os::windows::io::AsHandle;
    service_trust::check_service_pipe(pipe.as_handle(), beside)
}

/// Whether the process serving the per-user `pipe` is this user's own
/// core beside this program (service_trust::user_server_trusted)
fn check_user_server(pipe: &NamedPipeClient) -> Result<(), String> {
    use std::os::windows::io::AsHandle;
    let server = win_sys::pipe_peer::server_process(pipe.as_handle()).map_err(|e| e.to_string())?;
    let own_sid = win_sys::pipe::current_user_sid().map_err(|e| e.to_string())?;
    let own_session = win_sys::pipe::process_session_id(std::process::id()).map_err(|e| e.to_string())?;
    let beside = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name(service_trust::CORE_EXE);
    service_trust::user_server_trusted(&server, &own_sid, own_session, &beside).map_err(|e| e.to_string())
}

/// Starts `kikulink-core.exe --background` from kikulink.exe's folder (the
/// installer puts it there)
fn spawn_core() -> Result<Child, String> {
    use std::os::windows::process::CommandExt;
    // The core outlives the UI: no console, not in our process group (a
    // Ctrl+C in a developer's terminal must not reach it)
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let core = exe.with_file_name("kikulink-core.exe");
    if !core.is_file() {
        return Err(format!("{} not found", core.display()));
    }
    std::process::Command::new(&core)
        .arg("--background")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map_err(|e| format!("{}: {e}", core.display()))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::connection::tests_support::host;

    /// The service's pipe is trusted only when the service folder's core
    /// serves it as the service: here the test program serves a pipe of its
    /// own, beside itself, in this session, and is not trusted (the cases of
    /// the check itself are service-trust's tests)
    #[test]
    fn the_service_pipe_is_checked_before_it_is_trusted() {
        if !ipc::instance_suffix().is_empty() {
            return;
        }
        let name = format!(r"\\.\pipe\kikulink-test-ui-host-check-{}", std::process::id());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let _server = win_sys::pipe_peer::create_service_server(&name, true).unwrap();
            let pipe = win_sys::pipe_peer::open_client(&name).unwrap();
            let me = std::env::current_exe().unwrap();
            assert!(check_server(&pipe, &me).is_err());
        });
    }

    /// A program in the core's place, without a window
    fn program(line: &str) -> Result<Child, String> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut words = line.split(' ');
        std::process::Command::new(words.next().unwrap())
            .args(words)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| e.to_string())
    }

    /// Runs for about ten seconds, longer than any test here looks
    const RUNS: &str = "ping -n 11 127.0.0.1";
    const LONG: Duration = Duration::from_secs(600);

    /// The user's core as the line `program`, how often it was started, and
    /// a pipe name of the test's own
    fn own_core(
        test: &str,
        line: &'static str,
        start_wait: Duration,
        respawn: Duration,
    ) -> (OwnCore, Arc<AtomicUsize>, String) {
        let starts = Arc::new(AtomicUsize::new(0));
        let count = starts.clone();
        let start = move || {
            count.fetch_add(1, Ordering::Relaxed);
            program(line)
        };
        let name = format!(r"\\.\pipe\kikulink-test-ui-host-{test}-{}", std::process::id());
        (OwnCore::new(Box::new(start), start_wait, respawn), starts, name)
    }

    /// Looks as [`connect`] does until `done`
    async fn look_until(core: &mut OwnCore, host: &Host, name: &str, done: impl Fn(&OwnCore) -> bool) {
        let limit = Instant::now() + Duration::from_secs(20);
        while !done(core) {
            assert!(Instant::now() < limit, "timed out");
            assert!(matches!(core.look(host, name), Look::None));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    /// A core that runs but has no pipe yet is waited for: not reported, not
    /// started again
    #[test]
    fn a_core_that_opens_its_pipe_late_is_waited_for() {
        assert!(CORE_START_WAIT >= Duration::from_secs(60));
        let rt = runtime();
        let (host, _events) = host(rt.handle().clone());
        let (mut core, starts, name) = own_core("late", RUNS, LONG, Duration::from_millis(100));
        rt.block_on(async {
            let late = Instant::now() + Duration::from_millis(1500);
            look_until(&mut core, &host, &name, |_| Instant::now() >= late).await;
            assert_eq!(host.status(), Status::Connecting);
            let _server = win_sys::pipe::create_server(&name, true).unwrap();
            assert!(matches!(core.look(&host, &name), Look::Pipe(_)));
        });
        assert_eq!(starts.load(Ordering::Relaxed), 1);
        let _ = core.running.take().expect("still runs").kill();
    }

    /// One that hangs is reported in the end
    #[test]
    fn a_core_that_never_opens_its_pipe_is_reported() {
        let rt = runtime();
        let (host, _events) = host(rt.handle().clone());
        let (mut core, starts, name) = own_core("never", RUNS, Duration::from_millis(500), Duration::from_millis(50));
        let since = Instant::now();
        rt.block_on(look_until(&mut core, &host, &name, |_| host.status() != Status::Connecting));
        assert!(since.elapsed() >= Duration::from_millis(500));
        assert_eq!((host.status(), starts.load(Ordering::Relaxed)), (no_pipe(), 1));
        let _ = core.running.take().expect("still runs").kill();
    }

    #[test]
    fn a_core_that_ends_with_an_error_is_reported_at_once() {
        let rt = runtime();
        let (host, _events) = host(rt.handle().clone());
        let (mut core, starts, name) = own_core("exit", "cmd /d /c exit 3", LONG, LONG);
        rt.block_on(look_until(&mut core, &host, &name, |c| c.failed));
        let detail = "kikulink-core.exe stopped (exit code 3)".to_owned();
        assert_eq!(host.status(), Status::CoreMissing { detail });
        assert!(stopped(0xC000_0005_u32 as i32).ends_with("(exit code 0xC0000005)"));
        // Not started again at once
        assert!(matches!(core.look(&host, &name), Look::None));
        assert_eq!(starts.load(Ordering::Relaxed), 1);
    }

    /// The core that finds another one starting ends without an error: the
    /// other's pipe is waited for
    #[test]
    fn a_core_that_leaves_the_pipe_to_another_is_no_failure() {
        let rt = runtime();
        let (host, _events) = host(rt.handle().clone());
        let (mut core, starts, name) = own_core("second", "cmd /d /c exit 0", LONG, Duration::from_millis(100));
        rt.block_on(look_until(&mut core, &host, &name, |_| starts.load(Ordering::Relaxed) >= 3));
        assert_eq!(host.status(), Status::Connecting);
    }

    /// A core that had its pipe open and crashed is started again at once, but
    /// not over and over; one that was told to exit always is
    #[test]
    fn a_core_that_keeps_crashing_is_not_started_over_and_over() {
        for (test, line, starts_wanted) in [("crash", "cmd /d /c exit 3", 2), ("quit", "cmd /d /c exit 0", 4)] {
            let rt = runtime();
            let (host, _events) = host(rt.handle().clone());
            let (mut core, starts, name) = own_core(test, line, LONG, LONG);
            rt.block_on(async {
                assert!(matches!(core.look(&host, &name), Look::None));
                for _ in 0..3 {
                    let server = win_sys::pipe::create_server(&name, true).unwrap();
                    assert!(matches!(core.look(&host, &name), Look::Pipe(_)));
                    drop(server);
                    let ended = Instant::now() + Duration::from_secs(20);
                    while matches!(core.running.as_mut().map(Child::try_wait), Some(Ok(None))) {
                        assert!(Instant::now() < ended, "the program still runs");
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    assert!(matches!(core.look(&host, &name), Look::None));
                }
            });
            assert_eq!(starts.load(Ordering::Relaxed), starts_wanted, "{test}");
            assert_eq!(host.status() != Status::Connecting, test == "crash", "{test}");
        }
    }
}
