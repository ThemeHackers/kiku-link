//! The way to the core on every system but Windows: its Unix domain socket.
//! There is no service here. A core that does not run is started.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use tokio::net::UnixStream;

use super::{Host, Status, lock};
use crate::logging::paths;

/// The connection to the core
pub(super) type Stream = UnixStream;

/// Where the core listens, and what starts it
pub(super) struct Address {
    socket: PathBuf,
    /// None: only waited for. Kept from one connection to the next: a core
    /// that ends while it starts has its socket open already, and is not
    /// started again at once.
    core: Option<Mutex<OwnCore>>,
}

impl Address {
    /// The socket of a core that something else starts
    pub(super) fn waiting_at(socket: PathBuf) -> Address {
        Address { socket, core: None }
    }

    /// The socket of a core that is started from the file `core`
    fn starting(socket: PathBuf, core: PathBuf, start_wait: Duration, respawn: Duration) -> Address {
        let core = OwnCore {
            path: core,
            start_wait,
            respawn,
            running: None,
            started: None,
            waiting: None,
            failed: false,
            served: false,
            forgiven: None,
        };
        Address { socket, core: Some(Mutex::new(core)) }
    }
}

/// The core beside the window: whether it was started here, and how that went
struct OwnCore {
    path: PathBuf,
    /// [`CORE_START_WAIT`]
    start_wait: Duration,
    /// [`CORE_RESPAWN_INTERVAL`]
    respawn: Duration,
    /// How the core started last ended, while it runs
    running: Option<Receiver<io::Result<ExitStatus>>>,
    started: Option<Instant>,
    /// Since when a socket that answers is waited for
    waiting: Option<Instant>,
    /// The last start failed (the reason is the status already)
    failed: bool,
    /// The socket answered since the last start
    served: bool,
    /// When a core that had listened and crashed was last started again at once
    forgiven: Option<Instant>,
}

const CORE: &str = "bluecaster-core";
/// Without the folder: the log has the status too, and a path names the user
const NOT_FOUND: &str = "bluecaster-core was not found next to the app";
/// How long to look for a core that something else starts
const OTHERS_WAIT: Duration = Duration::from_secs(8);
/// How long a core that runs may take to open its socket: seconds on a busy
/// computer, and only one that hangs takes this long
const CORE_START_WAIT: Duration = Duration::from_secs(60);
/// Between two starts of a core that does not come up or crashes again. A
/// crash writes a crash report, and each start opens the adapter: often
/// enough for a cause that goes away (an adapter plugged in again), seldom
/// enough to show the window's message in between.
const CORE_RESPAWN_INTERVAL: Duration = Duration::from_secs(30);
/// Between two looks
const RETRY: Duration = Duration::from_millis(200);

/// The socket of the core that uses this user's settings folder, and the
/// core beside this program
pub(super) fn address() -> Result<Address, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let socket = ipc::socket::path(&paths::user_config_dir(), &ipc::instance_suffix());
    Ok(Address::starting(socket, core_beside(&exe), CORE_START_WAIT, CORE_RESPAWN_INTERVAL))
}

/// The core in the folder of `exe`. When `exe` is a link and no core is
/// beside it, the one beside the program the link names.
fn core_beside(exe: &Path) -> PathBuf {
    let core = exe.with_file_name(CORE);
    if core.is_file() {
        return core;
    }
    exe.canonicalize().map(|e| e.with_file_name(CORE)).ok().filter(|c| c.is_file()).unwrap_or(core)
}

/// Connects to the core's socket, starting the core when none answers. Two
/// windows may both start one: the core that gets the socket stays, and the
/// other ends by itself.
pub(super) async fn connect(host: &Host, address: &Address) -> Stream {
    let since = Instant::now();
    loop {
        match ipc::socket::connect(&address.socket).await {
            Ok(stream) => {
                if let Some(core) = &address.core {
                    lock(core).answered();
                }
                return stream;
            }
            // No core, or one that was killed and left its file
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => match &address.core {
                Some(core) => lock(core).no_answer(host),
                None if since.elapsed() >= OTHERS_WAIT => host.set_status(silent()),
                None => {}
            },
            // Such as a path that is too long: the error says what to do
            Err(e) => host.set_status(Status::CoreMissing { detail: e.to_string() }),
        }
        tokio::time::sleep(RETRY).await;
    }
}

impl OwnCore {
    fn answered(&mut self) {
        (self.waiting, self.failed, self.served) = (None, false, true);
    }

    /// No socket answers: starts the core when none runs, and sets the
    /// status when it does not come up
    fn no_answer(&mut self, host: &Host) {
        self.look_at_process(host);
        let now = Instant::now();
        let waiting = *self.waiting.get_or_insert(now);
        // Never a second one while the first still starts
        if self.running.is_none() && self.started.is_none_or(|t| t.elapsed() >= self.respawn) {
            if self.failed {
                self.waiting = Some(now);
            }
            (self.started, self.failed, self.served) = (Some(now), false, false);
            match spawn_core(&self.path) {
                Ok(end) => self.running = Some(end),
                Err(detail) => {
                    // Keep looking: the user may start it by hand
                    host.set_status(Status::CoreMissing { detail });
                    self.failed = true;
                }
            }
        } else if !self.failed && waiting.elapsed() >= self.start_wait {
            host.set_status(silent());
        }
    }

    /// Whether the core started here has ended, and how
    fn look_at_process(&mut self, host: &Host) {
        let Some(running) = &self.running else { return };
        match running.try_recv() {
            Err(TryRecvError::Empty) => return,
            // Without an error: another core was faster (its socket
            // answers soon), or this one was told to exit
            Ok(Ok(status)) if status.success() => {
                tracing::info!("the core started here has ended ({status})");
                if self.served {
                    self.started = None;
                }
            }
            Ok(end) => {
                let why = end.map_or_else(|e| e.to_string(), |status| status.to_string());
                let detail = format!("{CORE} stopped ({why})");
                // Logged each time, the same status only once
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
            // Not watched (spawn_core said so)
            Err(TryRecvError::Disconnected) => {}
        }
        self.running = None;
    }
}

/// No core answers, or one does not finish its start
pub(super) fn silent() -> Status {
    Status::CoreMissing { detail: format!("{CORE} is not responding") }
}

/// Starts `core --background`; the receiver gets how it ended. The instance
/// and the settings folder are in the environment, which the core inherits.
fn spawn_core(core: &Path) -> Result<Receiver<io::Result<ExitStatus>>, String> {
    use std::os::unix::process::CommandExt;
    if !core.is_file() {
        return Err(NOT_FOUND.into());
    }
    // The core outlives the window: in a process group of its own, a Ctrl+C
    // in the window's terminal does not reach it, and macOS does not end it
    // with the app
    let mut child = Command::new(core)
        .arg("--background")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{CORE}: {e}"))?;
    let (tx, ended) = mpsc::channel();
    // A child nobody waits for stays in the process list after it ended
    let waiting = std::thread::Builder::new().name("core-exit".into()).spawn(move || {
        let _ = tx.send(child.wait());
    });
    if let Err(e) = waiting {
        tracing::warn!("the core's end is not watched: {e}");
    }
    Ok(ended)
}

#[cfg(test)]
mod tests {
    use ipc::{ClientMessage, read_frame, write_frame};
    use serde_json::json;
    use tokio::net::UnixListener;

    use super::*;
    use crate::connection::tests_support::block_on;
    use crate::connection::{HostEvent, run_at, start_at, start_with};

    /// A folder of its own, removed at the end. In /tmp: macOS' own
    /// temporary folder has a long path.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = PathBuf::from(format!("/tmp/bc-ui-host-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir(&dir).unwrap();
            Folder(dir)
        }

        fn socket(&self) -> PathBuf {
            self.0.join("run").join("core-test.sock")
        }

        /// A program in the core's place: a shell script that first writes
        /// down its arguments and its process group. Another process writes
        /// the file: a program that this one still has open for writing
        /// cannot be started.
        fn core(&self, script: &str) -> PathBuf {
            let core = self.0.join(CORE);
            let text = format!(
                "#!/bin/sh\ncd \"$(dirname \"$0\")\"\necho \"$@\" >> starts\nps -o pgid= -p $$ > group\n{script}\n"
            );
            let made = Command::new("/bin/sh")
                .args(["-c", "printf %s \"$1\" > \"$2\" && chmod 700 \"$2\"", "sh", &text])
                .arg(&core)
                .status();
            assert!(made.unwrap().success());
            core
        }

        /// The way to `script` as the core
        fn address(&self, script: &str, start_wait: Duration, respawn: Duration) -> Address {
            Address::starting(self.socket(), self.core(script), start_wait, respawn)
        }

        fn starts(&self) -> Vec<String> {
            let text = std::fs::read_to_string(self.0.join("starts")).unwrap_or_default();
            text.lines().map(str::to_owned).collect()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Longer than any test here takes
    const LONG: Duration = Duration::from_secs(600);

    /// The next status that `wanted` accepts
    fn status(
        events: &mut tokio::sync::mpsc::UnboundedReceiver<HostEvent>,
        wanted: impl Fn(&Status) -> bool,
    ) -> Status {
        let limit = Duration::from_secs(20);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let found = async {
                loop {
                    if let HostEvent::Status(s) = events.recv().await.expect("the host runs")
                        && wanted(&s)
                    {
                        return s;
                    }
                }
            };
            tokio::time::timeout(limit, found).await.expect("the status comes")
        })
    }

    fn missing(s: &Status) -> bool {
        matches!(s, Status::CoreMissing { .. })
    }

    /// The core beside the window is started once, apart from the window's
    /// process group, and connected to when its socket is there
    #[test]
    fn a_core_that_does_not_run_is_started() {
        let dir = Folder::new("start");
        let address = dir.address("exec sleep 5", LONG, LONG);
        let (_host, mut events) = start_with(|host| run_at(host, address));
        let limit = Instant::now() + Duration::from_secs(20);
        let group = loop {
            let group = std::fs::read_to_string(dir.0.join("group")).unwrap_or_default();
            if group.ends_with('\n') {
                break group;
            }
            assert!(Instant::now() < limit, "not started");
            std::thread::sleep(Duration::from_millis(20));
        };
        let own = Command::new("ps").args(["-o", "pgid=", "-p", &std::process::id().to_string()]).output().unwrap();
        assert_ne!(group.trim(), String::from_utf8(own.stdout).unwrap().trim());
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let _served = rt.block_on(async {
            let (listener, file) = ipc::socket::bind(&dir.socket()).unwrap();
            let listener = UnixListener::from_std(listener).unwrap();
            let mut client = ipc::socket::accept(&listener, file.owner()).await.unwrap();
            assert!(read_frame::<_, ClientMessage>(&mut client).await.unwrap().is_some());
            write_frame(&mut client, &json!({ "type": "welcome", "server": "started" })).await.unwrap();
            write_frame(&mut client, &json!({ "type": "snapshot", "rev": 0, "state": {} })).await.unwrap();
            (listener, file, client)
        });
        status(&mut events, |s| *s == Status::Connected { server: "started".into() });
        assert_eq!(dir.starts(), ["--background"]);
    }

    #[test]
    fn a_core_that_stops_at_once_is_reported() {
        let dir = Folder::new("exit");
        let address = dir.address("exit 3", LONG, LONG);
        let (_host, mut events) = start_with(|host| run_at(host, address));
        let Status::CoreMissing { detail } = status(&mut events, missing) else { unreachable!() };
        assert!(detail.starts_with("bluecaster-core stopped (") && detail.contains('3'), "{detail}");
        assert_eq!(dir.starts().len(), 1, "not started again at once");
    }

    /// The core that finds another one running ends without an error: the
    /// window waits for the other
    #[test]
    fn a_core_that_leaves_the_socket_to_another_is_no_failure() {
        let dir = Folder::new("second");
        let wait = Duration::from_secs(1);
        let address = dir.address("exit 0", wait, LONG);
        let since = Instant::now();
        let (_host, mut events) = start_with(|host| run_at(host, address));
        assert_eq!(status(&mut events, missing), silent());
        assert!(since.elapsed() >= wait);
    }

    /// A core that runs but does not listen yet is waited for: not reported
    /// before the limit, not started again
    #[test]
    fn a_core_that_listens_late_is_waited_for() {
        assert!(CORE_START_WAIT >= Duration::from_secs(60));
        let dir = Folder::new("late");
        let wait = Duration::from_secs(2);
        let address = dir.address("exec sleep 10", wait, Duration::from_millis(100));
        let since = Instant::now();
        let (_host, mut events) = start_with(|host| run_at(host, address));
        assert_eq!(status(&mut events, missing), silent());
        assert!(since.elapsed() >= wait);
        assert_eq!(dir.starts().len(), 1);
    }

    /// A core whose socket answered and that then crashed is started again at
    /// once, but not over and over; one that was told to exit always is
    #[test]
    fn a_core_that_keeps_crashing_is_not_started_over_and_over() {
        for (name, script) in [("crash", "exit 3"), ("quit", "exit 0")] {
            let dir = Folder::new(name);
            let address = dir.address(script, LONG, LONG);
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let (host, _events) = crate::connection::tests_support::host(rt.handle().clone());
            let mut core = lock(address.core.as_ref().unwrap());
            core.no_answer(&host);
            for round in 0..3 {
                core.answered();
                let before = core.started;
                let limit = Instant::now() + Duration::from_secs(20);
                // Until the end of the last one is seen
                while core.running.is_some() && core.started == before {
                    assert!(Instant::now() < limit, "timed out");
                    std::thread::sleep(Duration::from_millis(20));
                    core.no_answer(&host);
                }
                let again = name == "quit" || round == 0;
                assert_eq!(core.running.is_some(), again, "{name} {round}");
            }
            assert_eq!(host.status() == Status::Connecting, name == "quit", "{name}");
        }
    }

    #[test]
    fn a_window_without_a_core_beside_it_says_so() {
        let dir = Folder::new("none");
        let address = Address::starting(dir.socket(), dir.0.join(CORE), LONG, LONG);
        let (_host, mut events) = start_with(|host| run_at(host, address));
        assert_eq!(status(&mut events, missing), Status::CoreMissing { detail: NOT_FOUND.into() });
    }

    #[test]
    fn the_core_is_found_beside_the_program_or_what_a_link_to_it_names() {
        let dir = Folder::new("beside");
        let core = dir.core("");
        let exe = dir.0.join("bluecaster");
        std::fs::write(&exe, "").unwrap();
        assert_eq!(core_beside(&exe), core);
        let links = dir.0.join("links");
        std::fs::create_dir(&links).unwrap();
        let link = links.join("bluecaster");
        std::os::unix::fs::symlink(&exe, &link).unwrap();
        // /tmp is a link itself on macOS
        assert_eq!(core_beside(&link), core.canonicalize().unwrap());
        std::fs::remove_file(&core).unwrap();
        assert_eq!(core_beside(&link), links.join(CORE), "named in the error");
    }

    /// The window's host against a core on a socket: the greeting, a request
    /// with its answer, a core that goes away and comes back, and its goodbye
    #[test]
    fn the_window_reaches_the_core_over_its_socket() {
        let dir = Folder::new("link");
        let path = dir.socket();
        let (host, mut events) = start_at(path.clone());
        let mut until = |wanted: HostEvent| {
            let limit = std::time::Duration::from_secs(20);
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let found = async { while events.recv().await.expect("the host runs") != wanted {} };
                tokio::time::timeout(limit, found).await.unwrap_or_else(|_| panic!("no {wanted:?}"));
            });
        };
        until(HostEvent::Status(Status::CoreMissing { detail: "bluecaster-core is not responding".into() }));

        // The core: it answers one request each time it runs, and the second
        // time it says goodbye
        let core = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                for run in 0..2 {
                    let (listener, file) = ipc::socket::bind(&path).unwrap();
                    let listener = UnixListener::from_std(listener).unwrap();
                    let mut client = ipc::socket::accept(&listener, file.owner()).await.unwrap();
                    let hello = read_frame::<_, ClientMessage>(&mut client).await.unwrap();
                    assert!(matches!(hello, Some(ClientMessage::Hello { .. })), "{hello:?}");
                    let welcome = json!({ "type": "welcome", "server": format!("test {run}") });
                    write_frame(&mut client, &welcome).await.unwrap();
                    let snapshot = json!({ "type": "snapshot", "rev": 0, "state": {} });
                    write_frame(&mut client, &snapshot).await.unwrap();
                    let Some(ClientMessage::Request { id, .. }) = read_frame(&mut client).await.unwrap() else {
                        panic!("a request");
                    };
                    write_frame(&mut client, &json!({ "type": "response", "id": id, "result": run })).await.unwrap();
                    if run == 1 {
                        let bye = json!({ "type": "event", "rev": 1, "event": { "kind": "bye" } });
                        write_frame(&mut client, &bye).await.unwrap();
                    }
                    drop(file);
                }
            });
        });
        for run in 0..2 {
            until(HostEvent::Status(Status::Connected { server: format!("test {run}") }));
            let answer = block_on(host.request("main", "state.snapshot".into(), None)).unwrap();
            assert_eq!(answer.unwrap(), json!(run));
        }
        until(HostEvent::Exit);
        core.join().unwrap();
    }
}
