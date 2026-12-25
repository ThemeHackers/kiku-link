//! The way to the core on every system but Windows: its Unix domain socket.
//! There is no service here. A core that does not run is started.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use tokio::net::UnixStream;

use super::{Host, Status};
use crate::logging::paths;

/// The connection to the core
pub(super) type Stream = UnixStream;

/// Where the core listens, and what starts it
pub(super) struct Address {
    socket: PathBuf,
    /// None: only waited for
    core: Option<PathBuf>,
}

impl Address {
    /// The socket of a core that something else starts
    pub(super) fn waiting_at(socket: PathBuf) -> Address {
        Address { socket, core: None }
    }
}

const CORE: &str = "bluecaster-core";
/// Without the folder: the log has the status too, and a path names the user
const NOT_FOUND: &str = "bluecaster-core was not found next to the app";
/// How long the core may take to open its socket after we started it, and
/// how long to look for one that something else starts
const CORE_START_WAIT: Duration = Duration::from_secs(8);
/// Starting the core again after it did not come up
const CORE_RESPAWN_INTERVAL: Duration = Duration::from_secs(30);
/// Between two looks
const RETRY: Duration = Duration::from_millis(200);

/// The socket of the core that uses this user's settings folder, and the
/// core beside this program
pub(super) fn address() -> Result<Address, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let socket = ipc::socket::path(&paths::user_config_dir(), &ipc::instance_suffix());
    Ok(Address { socket, core: Some(core_beside(&exe)) })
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
    let mut started: Option<Instant> = None;
    // How the core started last ended, while it runs
    let mut ended: Option<Receiver<io::Result<ExitStatus>>> = None;
    // The last start failed (its reason is the status already)
    let mut failed = false;
    loop {
        match ipc::socket::connect(&address.socket).await {
            Ok(stream) => return stream,
            // No core, or one that was killed and left its file
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
                if let Some(core) = &address.core
                    && started.is_none_or(|t| t.elapsed() >= CORE_RESPAWN_INTERVAL)
                {
                    started = Some(Instant::now());
                    failed = false;
                    match spawn_core(core) {
                        Ok(end) => ended = Some(end),
                        Err(detail) => {
                            // Keep looking: the user may start it by hand
                            host.set_status(Status::CoreMissing { detail });
                            failed = true;
                        }
                    }
                }
                if let Some(end) = ended.as_ref().and_then(|e| e.try_recv().ok()) {
                    ended = None;
                    // It ends without an error when another core was faster
                    if !end.as_ref().is_ok_and(ExitStatus::success) {
                        let why = end.map_or_else(|e| e.to_string(), |status| status.to_string());
                        host.set_status(Status::CoreMissing { detail: format!("{CORE} stopped ({why})") });
                        failed = true;
                    }
                }
                if !failed && started.unwrap_or(since).elapsed() >= CORE_START_WAIT {
                    host.set_status(Status::CoreMissing { detail: format!("{CORE} is not responding") });
                }
            }
            // Such as a path that is too long: the error says what to do
            Err(e) => host.set_status(Status::CoreMissing { detail: e.to_string() }),
        }
        tokio::time::sleep(RETRY).await;
    }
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
        let address = Address { socket: dir.socket(), core: Some(dir.core("exec sleep 5")) };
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
            (listener, file, client)
        });
        status(&mut events, |s| *s == Status::Connected { server: "started".into() });
        assert_eq!(dir.starts(), ["--background"]);
    }

    #[test]
    fn a_core_that_stops_at_once_is_reported() {
        let dir = Folder::new("exit");
        let address = Address { socket: dir.socket(), core: Some(dir.core("exit 3")) };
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
        let address = Address { socket: dir.socket(), core: Some(dir.core("exit 0")) };
        let since = Instant::now();
        let (_host, mut events) = start_with(|host| run_at(host, address));
        let detail = "bluecaster-core is not responding".to_owned();
        assert_eq!(status(&mut events, missing), Status::CoreMissing { detail });
        assert!(since.elapsed() >= CORE_START_WAIT);
    }

    #[test]
    fn a_window_without_a_core_beside_it_says_so() {
        let dir = Folder::new("none");
        let address = Address { socket: dir.socket(), core: Some(dir.0.join(CORE)) };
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
