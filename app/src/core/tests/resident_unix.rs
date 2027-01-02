//! The core that keeps running on Linux and macOS (`bluecaster-core` without
//! an option), as the real program: a client over its socket, a second start,
//! `--quit`, `--resync`, SIGTERM, and a start after a core was killed.
//!
//! Each test has its own instance and folder. The settings have no device and
//! no check for updates, so the core connects to nothing and stores no key. Only processes these tests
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
        std::fs::write(dir.join("settings.json"), r#"{"check_updates_on_startup": false}"#).unwrap();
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
            // No icon in the tray of the desktop the tests run on
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus")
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
        let settings = r#"{"check_updates_on_startup": false, "resume_session": true}"#;
        std::fs::write(self.dir.join("settings.json"), settings).unwrap();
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

/// The open files, sockets and pipes a process would pass on to a program it
/// starts, by number and what they are
#[cfg(target_os = "linux")]
fn passed_on(pid: u32) -> Vec<(String, PathBuf)> {
    const CLOSE_ON_EXEC: u32 = 0o2_000_000;
    let process = PathBuf::from(format!("/proc/{pid}"));
    let numbers = std::fs::read_dir(process.join("fdinfo")).unwrap();
    let numbers = numbers.map(|n| n.unwrap().file_name().into_string().unwrap());
    // One that is closed by now is left out
    let open = numbers.filter_map(|n| {
        let info = std::fs::read_to_string(process.join("fdinfo").join(&n)).ok()?;
        let flags = info.lines().find_map(|l| l.strip_prefix("flags:"))?;
        let kept = u32::from_str_radix(flags.trim(), 8).unwrap() & CLOSE_ON_EXEC == 0;
        let what = std::fs::read_link(process.join("fd").join(&n)).ok()?;
        kept.then_some((n, what))
    });
    open.collect()
}

/// The window and the second adapter's core outlive what the core closes: an
/// adapter or a socket they had inherited would stay in use
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "current_thread")]
async fn the_core_passes_nothing_it_opened_on_to_the_programs_it_starts() {
    let inst = Instance::new("inherit");
    let bus = linux_sys::test_bus::Bus::start();
    let mut command = inst.command(&["--background"]);
    if let Some(bus) = &bus {
        command.env("DBUS_SESSION_BUS_ADDRESS", bus.address());
    }
    let core = Core(command.stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("the core starts"));
    let mut client = Client::connect(&inst.socket()).await;
    assert!(client.request(1, Method::StateSnapshot).await["error"].is_null());
    // What this test was started with, the core has too
    let from_here = passed_on(std::process::id());
    let mut opened = passed_on(core.0.id());
    opened.retain(|o| !["0", "1", "2"].contains(&o.0.as_str()) && !from_here.contains(o));
    assert_eq!(opened, []);
}

/// The core that keeps running asks GitHub for a newer release when it starts:
/// once a day, and never with the setting off. Its way there is a proxy of the
/// test's own, so nothing leaves the computer.
#[test]
fn the_start_looks_for_an_update_once_a_day() {
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    let (tx, asked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for connection in proxy.incoming().flatten() {
            let mut line = String::new();
            let _ = std::io::BufRead::read_line(&mut std::io::BufReader::new(connection), &mut line);
            let _ = tx.send(line);
        }
    });
    let start = |inst: &Instance| {
        let mut command = inst.command(&["--background"]);
        for name in ["ALL_PROXY", "HTTPS_PROXY", "https_proxy", "all_proxy"] {
            command.env(name, &address);
        }
        command.env_remove("NO_PROXY").env_remove("no_proxy");
        Core(command.stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("the core starts"))
    };
    let quiet = |why: &str| {
        let line = asked.recv_timeout(Duration::from_secs(3));
        assert!(line.is_err(), "{why}: {line:?}");
    };
    let inst = Instance::new("update");
    std::fs::write(inst.dir.join("settings.json"), "{}").unwrap();
    let core = start(&inst);
    let line = asked.recv_timeout(WAIT).expect("a question");
    assert!(line.starts_with("CONNECT api.github.com:443"), "{line}");
    drop(core);
    // The proxy gave no answer: that counts too.
    while asked.recv_timeout(Duration::from_secs(1)).is_ok() {}
    let text = std::fs::read_to_string(inst.dir.join("settings.json")).unwrap();
    let saved = serde_json::from_str::<Value>(&text).unwrap()["last_update_check"].clone();
    assert_eq!(saved.as_str().map(str::len), Some(10), "{saved}");
    let again = start(&inst);
    quiet("a second start on the same day");
    drop(again);
    let off = Instance::new("no-update");
    let _core = start(&off);
    quiet("the setting off");
}

/// The core's balloon arrives at a desktop of the test's own, on a D-Bus of
/// its own: the real desktop shows nothing
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "current_thread")]
async fn a_balloon_is_a_notification_of_the_desktop() {
    use linux_sys::test_bus::{Bus, answer, member, service, unknown};
    use std::collections::HashMap;
    type Notify = (String, u32, String, String, String, Vec<String>, HashMap<String, zbus::OwnedVariant>, i32);

    let Some(bus) = Bus::start() else { return };
    let (tx, shown) = std::sync::mpsc::channel();
    let _desktop = service(&bus, "org.freedesktop.Notifications", move |call| {
        Some(match member(call).as_str() {
            "GetCapabilities" => answer(call, &["body"].as_slice()),
            "Notify" => {
                let (app, _, _, summary, body, ..) = call.body().deserialize::<Notify>().unwrap();
                tx.send((app, summary, body)).unwrap();
                answer(call, &1u32)
            }
            _ => unknown(call),
        })
    });
    let inst = Instance::new("notify");
    let mut command = inst.command(&["--background"]);
    command.env("DBUS_SESSION_BUS_ADDRESS", bus.address()).stdout(Stdio::null()).stderr(Stdio::null());
    let _core = Core(command.spawn().expect("the core starts"));
    let mut client = Client::connect(&inst.socket()).await;
    // The one balloon that needs no headphones
    assert!(client.request(1, Method::AppHiddenToTray).await["error"].is_null());
    let (app, summary, body) = shown.recv_timeout(WAIT).expect("a notification");
    assert_eq!((app.as_str(), body.as_str()), ("BlueCaster", ""));
    assert!(summary.contains("BlueCaster"), "{summary}");
}

/// The core's icon in a tray of the test's own: it comes with the desktop's
/// tray, the clients are told, start at sign-in depends on it, and its menu
/// ends the core
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "current_thread")]
async fn the_tray_icon_comes_with_the_desktops_tray_and_quits() {
    use linux_sys::test_bus::{Bus, answer, member, service};
    use std::collections::HashMap;
    use zbus::{OwnedVariant, Variant};
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    const MENU: &str = "com.canonical.dbusmenu";
    type Entry = (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>);

    async fn told(client: &mut Client) -> bool {
        loop {
            let m = client.next().await.expect("the connection ended");
            if m["event"]["kind"] == "tray" {
                return m["event"]["value"].as_bool().unwrap();
            }
        }
    }

    let Some(bus) = Bus::start() else { return };
    let inst = Instance::new("tray");
    let mut command = inst.command(&["--background"]);
    command
        .env("DBUS_SESSION_BUS_ADDRESS", bus.address())
        .env("XDG_CONFIG_HOME", inst.dir.join("config"))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut core = Core(command.spawn().expect("the core starts"));
    let mut client = Client::connect(&inst.socket()).await;
    let r = client.request(1, Method::StateSnapshot).await;
    assert_eq!(r["result"]["tray"], false, "a desktop without a tray");
    let mut settings: ipc::Settings = serde_json::from_value(r["result"]["settings"].clone()).unwrap();

    let (tx, items) = std::sync::mpsc::channel();
    let start = || {
        let tx = tx.clone();
        service(&bus, WATCHER, move |call| {
            Some(match member(call).as_str() {
                "RegisterStatusNotifierItem" => {
                    tx.send(call.body().deserialize::<String>().unwrap()).unwrap();
                    answer(call, &())
                }
                _ => answer(call, &Variant::from(true)),
            })
        })
    };
    let panel = start();
    assert!(told(&mut client).await);
    let item = items.recv_timeout(WAIT).unwrap();

    // Start at sign-in, in the tray
    let entry = inst.dir.join("config/autostart/BlueCaster.desktop");
    (settings.start_with_windows, settings.start_minimized) = (true, true);
    let r = client.request(2, Method::SettingsSet { settings: Box::new(settings.clone()) }).await;
    assert!(r["error"].is_null(), "{r}");
    let exec = std::fs::read_to_string(&entry).unwrap();
    assert!(exec.contains("bluecaster-core\" --tray\n"), "{exec}");
    settings.start_with_windows = false;
    let r = client.request(3, Method::SettingsSet { settings: Box::new(settings.clone()) }).await;
    assert!(r["error"].is_null() && !entry.exists(), "{r}");

    zbus::block_on(panel.close()).unwrap();
    assert!(!told(&mut client).await);
    // The same without a tray: the core looks for one when it starts
    settings.start_with_windows = true;
    let r = client.request(4, Method::SettingsSet { settings: Box::new(settings) }).await;
    assert!(r["error"].is_null(), "{r}");
    assert_eq!(std::fs::read_to_string(&entry).unwrap(), exec);

    let _panel = start();
    assert!(told(&mut client).await);
    assert_eq!(items.recv_timeout(WAIT).unwrap(), item, "the same icon again");
    let desktop = bus.connect();
    let menu = |method: &'static str, body: zbus::Structure<'static>| {
        zbus::block_on(desktop.call_method(Some(item.as_str()), "/MenuBar", Some(MENU), method, &body))
    };
    let everything = zbus::Structure::from((0i32, -1i32, Vec::<String>::new()));
    let layout = menu("GetLayout", everything).unwrap();
    let (_, (_, _, entries)): (u32, Entry) = layout.body().deserialize().unwrap();
    let quit = entries.into_iter().map(|e| Entry::try_from(e).unwrap()).next_back().unwrap();
    assert_eq!(quit.1["label"], OwnedVariant::try_from(Variant::from("Quit BlueCaster")).unwrap());
    let click = zbus::Structure::from((quit.0, "clicked".to_string(), Variant::from(0i32), 0u32));
    menu("Event", click).unwrap();
    assert_eq!(core.ended().code(), Some(0));
    assert!(client.said_bye().await);
}

/// A copy of the core with a script beside it for the window, which writes
/// down the token and its arguments
#[cfg(target_os = "linux")]
struct Program {
    inst: Instance,
    opened: PathBuf,
}

#[cfg(target_os = "linux")]
impl Program {
    fn new(test: &str) -> Program {
        use std::os::unix::fs::PermissionsExt;
        let inst = Instance::new(test);
        let bin = inst.dir.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let core = bin.join("bluecaster-core");
        // Not by this process: a program that another test starts has a
        // copy of everything open here until it runs, and a file that is
        // open for writing cannot be started
        if std::fs::hard_link(EXE, &core).is_err() {
            assert!(Command::new("cp").arg(EXE).arg(&core).status().unwrap().success());
        }
        let opened = inst.dir.join("opened");
        let window = bin.join("bluecaster");
        let script = "#!/bin/sh\necho \"[$XDG_ACTIVATION_TOKEN][$*]\" >> \"$BLUECASTER_CONFIG_DIR/opened\"\n";
        std::fs::write(&window, script).unwrap();
        std::fs::set_permissions(&window, std::fs::Permissions::from_mode(0o755)).unwrap();
        Program { inst, opened }
    }

    fn start(&self, how: &str, bus: Option<&str>) -> Core {
        let mut command = Command::new(self.inst.dir.join("bin/bluecaster-core"));
        let like = self.inst.command(&[how]);
        command.args(like.get_args());
        for (name, value) in like.get_envs() {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        if let Some(bus) = bus {
            command.env("DBUS_SESSION_BUS_ADDRESS", bus);
        }
        // Another program's, which the window must not get
        command.env("XDG_ACTIVATION_TOKEN", "old");
        Core(command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap())
    }

    fn wait_opened(&self) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            match std::fs::read_to_string(&self.opened) {
                Ok(text) if text.ends_with('\n') => return text,
                _ => assert!(Instant::now() < deadline, "no window opened"),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// "Start in the tray": without a tray the window opens, and with one only a
/// click opens it, with the desktop's token
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "current_thread")]
async fn the_window_opens_without_a_tray_or_by_a_click() {
    use linux_sys::test_bus::{Bus, answer, member, service};
    use zbus::Variant;
    const ITEM: &str = "org.kde.StatusNotifierItem";

    // No tray, and none can come: at once
    let program = Program::new("no-tray");
    let core = program.start("--tray", None);
    assert_eq!(program.wait_opened(), "[][]\n");
    drop(core);

    let Some(bus) = Bus::start() else { return };
    let (tx, items) = std::sync::mpsc::channel();
    let _panel = service(&bus, "org.kde.StatusNotifierWatcher", move |call| {
        Some(match member(call).as_str() {
            "RegisterStatusNotifierItem" => {
                tx.send(call.body().deserialize::<String>().unwrap()).unwrap();
                answer(call, &())
            }
            _ => answer(call, &Variant::from(true)),
        })
    });
    let program = Program::new("with-tray");
    let _core = program.start("--tray", Some(bus.address()));
    let item = items.recv_timeout(WAIT).unwrap();
    let mut client = Client::connect(&program.inst.socket()).await;
    let deadline = Instant::now() + WAIT;
    while client.request(1, Method::StateSnapshot).await["result"]["tray"] != true {
        assert!(Instant::now() < deadline, "no icon");
    }
    assert!(!program.opened.exists(), "only the icon shows");
    let desktop = bus.connect();
    let call = |method: &str, body: zbus::Structure<'static>| {
        zbus::block_on(desktop.call_method(Some(item.as_str()), "/StatusNotifierItem", Some(ITEM), method, &body))
            .unwrap();
    };
    call("ProvideXdgActivationToken", zbus::Structure::from(("click-1".to_string(),)));
    call("Activate", zbus::Structure::from((0i32, 0i32)));
    assert_eq!(program.wait_opened(), "[click-1][]\n");
}

/// Settings > Shortcut keys with a desktop's portal of the test's own: the
/// clients are told whether there is one and which keys it holds, and a press
/// does what the key is for
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "current_thread")]
async fn the_desktop_holds_the_shortcut_keys() {
    use linux_sys::test_bus::{Bus, answer, member, service};
    use std::collections::HashMap;
    use std::sync::mpsc;
    use zbus::{Connection, ObjectPath, OwnedObjectPath, OwnedVariant, Variant};
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const REQUEST: &str = "org.freedesktop.portal.Request";
    type About = HashMap<String, OwnedVariant>;
    type Bind = (OwnedObjectPath, Vec<(String, About)>, String, About);

    async fn told(client: &mut Client, kind: &str) -> Value {
        loop {
            let m = client.next().await.expect("the connection ended");
            if m["event"]["kind"] == kind {
                return m["event"]["value"].clone();
            }
        }
    }

    fn done(portal: &Connection, request: &str, name: &str, result: Variant<'_>) {
        let body = (0u32, HashMap::from([(name, result)]));
        zbus::block_on(portal.emit_signal(None::<&str>, request, REQUEST, "Response", &body)).unwrap();
    }

    let Some(bus) = Bus::start() else { return };
    let program = Program::new("keys");
    let mut core = program.start("--background", Some(bus.address()));
    let mut client = Client::connect(&program.inst.socket()).await;
    let r = client.request(1, Method::StateSnapshot).await;
    assert!(r["result"]["desktop_keys"].is_null(), "a desktop without a portal");
    let mut settings: ipc::Settings = serde_json::from_value(r["result"]["settings"].clone()).unwrap();

    let (tx, asked) = mpsc::channel();
    let portal = service(&bus, "org.freedesktop.portal.Desktop", move |call| {
        Some(match member(call).as_str() {
            "Get" => answer(call, &Variant::from(1u32)),
            "CreateSession" => {
                tx.send(Vec::new()).unwrap();
                answer(call, &ObjectPath::try_from("/create").unwrap())
            }
            "BindShortcuts" => {
                let (_, shortcuts, ..) = call.body().deserialize::<Bind>().unwrap();
                let text = |v: &OwnedVariant| String::try_from(v.try_clone().unwrap()).unwrap();
                let list = shortcuts
                    .iter()
                    .map(|(id, about)| (id.clone(), text(&about["description"]), text(&about["preferred_trigger"])));
                tx.send(list.collect()).unwrap();
                answer(call, &ObjectPath::try_from("/bind").unwrap())
            }
            _ => answer(call, &()),
        })
    });
    assert_eq!(told(&mut client, "desktop_keys").await, serde_json::json!({}));

    settings.hotkeys = [("open_window", "ctrl+alt+m"), ("resync", "ctrl+alt+r"), ("connect_toggle", "alt+f9")]
        .map(|(action, key)| (action.to_owned(), key.to_owned()))
        .into();
    settings.hotkeys.insert("adapter_connect".into(), "ctrl+alt+a".into());
    let r = client.request(2, Method::SettingsSet { settings: Box::new(settings) }).await;
    assert!(r["error"].is_null(), "{r}");
    assert_eq!(asked.recv_timeout(WAIT).unwrap(), []);
    done(&portal, "/create", "session_handle", "/session".into());
    let want = [
        ("connect_toggle", "Connect or disconnect", "ALT+F9"),
        ("resync", "Reset audio delay", "CTRL+ALT+r"),
        ("open_window", "Open BlueCaster", "CTRL+ALT+m"),
    ];
    let want = want.map(|(id, what, key)| (id.to_owned(), what.to_owned(), key.to_owned()));
    assert_eq!(asked.recv_timeout(WAIT).unwrap(), want);
    let on = |key: &'static str| HashMap::from([("trigger_description", Variant::from(key))]);
    done(&portal, "/bind", "shortcuts", vec![("connect_toggle", on("Alt+F9")), ("open_window", on("Meta+M"))].into());
    let held = serde_json::json!({ "connect_toggle": "Alt+F9", "open_window": "Meta+M" });
    assert_eq!(told(&mut client, "desktop_keys").await, held);
    assert_eq!(told(&mut client, "hotkeys_failed").await, serde_json::json!(["resync"]));

    let token = HashMap::from([("activation_token", Variant::from("key-1"))]);
    let press = (ObjectPath::try_from("/session").unwrap(), "open_window", 1u64, token);
    let interface = "org.freedesktop.portal.GlobalShortcuts";
    zbus::block_on(portal.emit_signal(None::<&str>, PATH, interface, "Activated", &press)).unwrap();
    assert_eq!(program.wait_opened(), "[key-1][]\n");

    zbus::block_on(portal.clone().close()).unwrap();
    assert!(told(&mut client, "desktop_keys").await.is_null());
    assert_eq!(program.inst.run(&["--quit"]).status.code(), Some(0));
    assert_eq!(core.ended().code(), Some(0));
}
