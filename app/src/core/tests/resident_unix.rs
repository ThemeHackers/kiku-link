//! The core that keeps running on Linux and macOS (`bluecaster-core` without
//! an option), as the real program: a client over its socket, a second start,
//! `--quit`, `--resync`, SIGTERM, and a start after a core was killed.
//!
//! Each test has its own instance and folder. The settings are empty, so the
//! core connects to nothing and stores no key. Only processes these tests
//! start are ended.

#![cfg(not(windows))]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use ipc::{ClientMessage, Method, PROTOCOL_VERSION, read_frame, write_frame};
use serde_json::Value;
use tokio::net::UnixStream;

const EXE: &str = env!("CARGO_BIN_EXE_bluecaster-core");
const WAIT: Duration = Duration::from_secs(40);

/// A test's instance and folder, removed at its end
struct Instance {
    name: String,
    dir: PathBuf,
}

impl Instance {
    /// In /tmp: macOS' own temporary folder has a long path
    fn new(test: &str) -> Instance {
        let name = format!("res-{test}-{}", std::process::id());
        let dir = PathBuf::from(format!("/tmp/bc-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        Instance { name, dir }
    }

    fn socket(&self) -> PathBuf {
        self.dir.join("run").join(format!("core-{}.sock", self.name))
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(EXE);
        c.args(args)
            .env("BLUECASTER_INSTANCE", &self.name)
            .env("BLUECASTER_CONFIG_DIR", &self.dir)
            // The socket goes into the test's folder
            .env_remove("XDG_RUNTIME_DIR")
            .stdin(Stdio::null());
        c
    }

    fn start(&self, args: &[&str]) -> Core {
        Core(self.command(args).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("the core starts"))
    }

    /// Runs to its end
    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// Whether the saved settings say that a session was running
    fn session_kept(&self) -> bool {
        let text = std::fs::read_to_string(self.dir.join("settings.json")).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["resume_session"] == true
    }

    fn save_session(&self) {
        std::fs::write(self.dir.join("settings.json"), r#"{"resume_session": true}"#).unwrap();
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Ended also when an assertion fails
struct Core(Child);

impl Core {
    fn ended(&mut self) -> ExitStatus {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "the core still runs");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn signal(&self, name: &str) {
        let sent = Command::new("kill").args([name, &self.0.id().to_string()]).status().unwrap();
        assert!(sent.success());
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Client(UnixStream);

impl Client {
    /// Connects once the core listens, and reads its welcome and snapshot
    async fn connect(socket: &Path) -> Client {
        let deadline = Instant::now() + WAIT;
        let stream = loop {
            match ipc::socket::connect(socket).await {
                Ok(s) => break s,
                Err(e) => assert!(Instant::now() < deadline, "the core does not listen: {e}"),
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let mut client = Client(stream);
        let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: "test".into() };
        write_frame(&mut client.0, &hello).await.unwrap();
        assert_eq!(client.next().await.unwrap()["type"], "welcome");
        assert_eq!(client.next().await.unwrap()["type"], "snapshot");
        client
    }

    /// None at the end of the connection
    async fn next(&mut self) -> Option<Value> {
        tokio::time::timeout(WAIT, read_frame(&mut self.0)).await.expect("no message").unwrap()
    }

    async fn request(&mut self, id: u64, call: Method) -> Value {
        write_frame(&mut self.0, &ClientMessage::Request { id, call }).await.unwrap();
        loop {
            let m = self.next().await.expect("the connection ended");
            if m["type"] == "response" && m["id"] == id {
                return m;
            }
        }
    }

    /// Reads to the end of the connection; whether the core said bye
    async fn said_bye(mut self) -> bool {
        let mut bye = false;
        while let Some(m) = self.next().await {
            bye |= m["event"]["kind"] == "bye";
        }
        bye
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_client_a_second_start_and_quit() {
    let inst = Instance::new("quit");
    inst.save_session();
    assert_eq!(inst.run(&["--quit"]).status.code(), Some(2), "none runs");
    assert_eq!(inst.run(&["--resync"]).status.code(), Some(2), "none runs");
    let mut core = inst.start(&[]);
    let mut client = Client::connect(&inst.socket()).await;
    let r = client.request(1, Method::StateSnapshot).await;
    assert!(r["error"].is_null() && r["result"].is_object(), "{r}");

    let second = inst.run(&[]);
    assert_eq!(second.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&second.stdout).contains("already running"));
    // Nothing streams
    assert_eq!(inst.run(&["--resync"]).status.code(), Some(1));
    assert!(client.request(2, Method::StateSnapshot).await["error"].is_null());

    let quit = inst.run(&["--quit"]);
    assert_eq!((quit.status.code(), String::from_utf8_lossy(&quit.stderr).as_ref()), (Some(0), ""));
    assert!(!inst.socket().exists());
    assert_eq!(core.ended().code(), Some(0));
    assert!(client.said_bye().await);
    assert!(!inst.session_kept(), "Exit forgets the session");
}

#[tokio::test(flavor = "current_thread")]
async fn sigterm_ends_the_core_and_keeps_the_session() {
    let inst = Instance::new("term");
    inst.save_session();
    let mut core = inst.start(&["--headless"]);
    let client = Client::connect(&inst.socket()).await;
    core.signal("-TERM");
    assert_eq!(core.ended().code(), Some(0));
    assert!(client.said_bye().await);
    assert!(!inst.socket().exists());
    assert!(inst.session_kept(), "the next start connects it again");
}

#[tokio::test(flavor = "current_thread")]
async fn a_killed_core_does_not_keep_the_next_one_from_starting() {
    let inst = Instance::new("kill");
    let mut core = inst.start(&["--background"]);
    drop(Client::connect(&inst.socket()).await);
    core.signal("-KILL");
    core.ended();
    assert!(inst.socket().exists(), "left behind");
    assert_eq!(inst.run(&["--quit"]).status.code(), Some(2), "nobody answers");
    let _next = inst.start(&["--background"]);
    let mut client = Client::connect(&inst.socket()).await;
    assert!(client.request(1, Method::StateSnapshot).await["error"].is_null());
}

/// As after restored settings: the new core starts while the old one is
/// still exiting
#[tokio::test(flavor = "current_thread")]
async fn a_restarted_core_waits_for_the_one_before_it() {
    let inst = Instance::new("again");
    let mut first = inst.start(&["--background"]);
    let client = Client::connect(&inst.socket()).await;
    let mut second = inst.start(&["--background", "--restarted"]);
    std::thread::sleep(Duration::from_millis(500));
    assert!(second.0.try_wait().unwrap().is_none(), "it waits");
    first.signal("-TERM");
    assert_eq!(first.ended().code(), Some(0));
    drop(client);
    let mut client = Client::connect(&inst.socket()).await;
    assert!(client.request(1, Method::StateSnapshot).await["error"].is_null());
    assert_eq!(inst.run(&["--quit"]).status.code(), Some(0));
    assert_eq!(second.ended().code(), Some(0));
}
