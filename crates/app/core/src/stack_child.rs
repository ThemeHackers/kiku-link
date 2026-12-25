//! A child process of the core that runs a Bluetooth stack on an adapter of
//! its own: one process runs one stack, so a role that needs a second adapter
//! gets a process. Its users are the A2DP sink tool ([`crate::sink_child`])
//! and the Auracast assistants ([`crate::assist_child`]).
//!
//! Here is what such children share, for both sides of the pipe:
//! - what the core starts one with ([`ChildSpec`]) and the command line that
//!   carries it, written by [`ChildKind::command`] and read by [`parse_args`];
//! - its instance name and its data folder;
//! - starting the process, its log lines into the core's log, the wait until
//!   its stack is up, its end;
//! - inside the child, the stack on the adapter named.
//!
//! What sets two children apart in this is data in their [`ChildKind`].
//!
//! Never add what a child and the core say to each other (frames, messages,
//! how a child is asked to stop), what a child does with its stack, how long
//! one may take to stop, or a rule which role takes which adapter: the
//! adapter comes with the spec, the claims are in [`crate::adapter_registry`].
//! Locks stay with the children too: their threads share the process
//! differently.

use std::ffi::OsString;
use std::fmt::Arguments;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use bt_api::{Host, InitFailure};
use bt_config::HostConfig;
use hci_transport::{Transport, TransportConfig};

use crate::messages::Msg;
use crate::stack::StackConfig;

/// The relayed log lines and the adapter check have this target for every
/// kind of child: the code was in sink_child.rs
const LOG_TARGET: &str = "bluecaster_core::sink_child";
/// The child's stack is up: a firmware download comes first. Off Windows
/// the system may ask the user to let the child read the pairings, too.
pub const READY_WAIT: Duration = Duration::from_secs(if cfg!(windows) { 45 } else { 45 + 75 });
/// A child resets the USB port of an adapter that did not start only when
/// its start failed within this: the core waits [`READY_WAIT`] for it
const RESET_WITHIN: Duration = Duration::from_secs(10);
/// No console window for the child (the core has none)
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// The error for an adapter that did not open
pub const UNAVAILABLE: &str = "error.sink_adapter_unavailable";

/// What sets one kind of child apart from another
pub struct ChildKind {
    /// Its first argument, which the program's main looks for
    pub arg: &'static str,
    /// Appended to the core's instance name for the child's
    pub tag: &'static str,
    /// The folder of its own data, in the core's
    pub folder: &'static str,
    /// What the core's log lines about it begin with
    pub name: &'static str,
    /// What its own lines begin with in the core's log
    pub log_prefix: &'static str,
    /// The core's thread that writes them there
    pub log_thread: &'static str,
    /// What the lines about its own start begin with, inside the child
    pub host_name: &'static str,
    /// Log a line from the child's own module, whose target it gets
    /// (tracing takes no target at run time)
    pub info: fn(Arguments<'_>),
    pub warn: fn(Arguments<'_>),
}

/// The adapter the child opens
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildTransport {
    /// A USB adapter on WinUSB, by its Windows device instance ID
    Usb(String),
    /// H4 over TCP to a virtual controller (tools/emu)
    Tcp(String),
}

/// What the core starts a child with
#[derive(Debug, Clone)]
pub struct ChildSpec {
    pub transport: ChildTransport,
    /// The core's data folder: the child keeps its own data in a folder in
    /// it ([`ChildKind::dir`]) and reads the firmware folder
    pub config_dir: PathBuf,
}

/// [`ChildSpec`] as the child reads it from its command line
#[derive(Debug, PartialEq)]
pub struct ChildArgs {
    pub transport: ChildTransport,
    pub config: PathBuf,
    pub service_scope: bool,
}

/// A child process just started
pub struct Started {
    pub process: Child,
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
}

/// Why a child is not ready
#[derive(Debug, PartialEq)]
pub enum NotReady {
    /// It said why, or its output ended before a word
    Refused(Msg),
    /// It said nothing in time
    NoAnswer,
}

/// The child's one word whether its stack is up (None) or why not, from the
/// thread that reads its output to the one that waits for it
pub struct ReadyReport(Option<mpsc::Sender<Option<Msg>>>);

pub fn ready_channel() -> (ReadyReport, mpsc::Receiver<Option<Msg>>) {
    let (tx, rx) = mpsc::channel();
    (ReadyReport(Some(tx)), rx)
}

impl ReadyReport {
    /// The child said it (only the first time counts)
    pub fn tell(&mut self, msg: Option<Msg>) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(msg);
        }
    }
}

/// The child's word as it came over the pipe: `error` a message key
pub fn ready_message(error: Option<String>, args: Vec<String>) -> Option<Msg> {
    error.map(|key| {
        let mut m = Msg::new(known_key(&key));
        m.args = args;
        m
    })
}

/// A message key the child sent, as the core's own (unknown: the adapter
/// did not open)
fn known_key(key: &str) -> &'static str {
    match key {
        "error.btstack_init" => "error.btstack_init",
        "error.adapter_no_access" => "error.adapter_no_access",
        "error.btstack_no_answer" => "error.btstack_no_answer",
        "error.btstack_not_supported" => "error.btstack_not_supported",
        "error.firmware_missing" => "error.firmware_missing",
        "error.firmware_driver_missing" => "error.firmware_driver_missing",
        "error.firmware_not_in_driver" => "error.firmware_not_in_driver",
        "error.firmware_invalid" => "error.firmware_invalid",
        "error.firmware_load_failed" => "error.firmware_load_failed",
        _ => UNAVAILABLE,
    }
}

// ---- The core's side ---------------------------------------------------

impl ChildKind {
    /// The child's folder for its own data
    pub fn dir(&self, config: &Path) -> PathBuf {
        config.join(self.folder)
    }

    /// BLUECASTER_INSTANCE of the child: the core's own with "-<tag>" (its
    /// named objects never meet the core's)
    fn instance(&self, core_suffix: &str) -> String {
        let core = core_suffix.trim_start_matches('-');
        let mut v = if core.is_empty() { self.tag.to_string() } else { format!("{core}-{}", self.tag) };
        // ipc::instance_suffix takes at most 32 characters
        if v.len() > 32 {
            v = v[v.len() - 32..].to_string();
        }
        v
    }

    /// The child's command line, `own` being the options only this kind has
    pub fn arguments(&self, spec: &ChildSpec, own: &[(&str, String)], service_scope: bool) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![self.arg.into()];
        match &spec.transport {
            ChildTransport::Usb(id) => args.extend(["--usb".into(), id.into()]),
            ChildTransport::Tcp(addr) => args.extend(["--hci-tcp".into(), addr.into()]),
        }
        args.extend(["--config".into(), spec.config_dir.clone().into()]);
        for (option, value) in own {
            args.extend([option.into(), value.into()]);
        }
        if service_scope {
            args.push("--service-scope".into());
        }
        args
    }

    /// The child's process, not started yet
    pub fn command(&self, spec: &ChildSpec, own: &[(&str, String)]) -> Result<Command, Msg> {
        let exe = std::env::current_exe().map_err(|e| {
            (self.warn)(format_args!("{}: the core's own program was not found: {e}", self.name));
            Msg::new(UNAVAILABLE)
        })?;
        let service_scope = crate::os_hooks::os().secret_scope() == os_api::secrets::Scope::Service;
        let mut cmd = Command::new(exe);
        cmd.args(self.arguments(spec, own, service_scope))
            .env("BLUECASTER_INSTANCE", self.instance(&ipc::instance_suffix()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, CREATE_NO_WINDOW);
        // A terminal's Ctrl+C goes to the core alone, which stops the child
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        Ok(cmd)
    }

    /// Starts the process; its log lines go into the core's log from now on
    pub fn spawn(&self, mut cmd: Command) -> Result<Started, Msg> {
        let mut process = cmd.spawn().map_err(|e| {
            (self.warn)(format_args!("{}: the process for the second adapter did not start: {e}", self.name));
            Msg::new(UNAVAILABLE)
        })?;
        (self.info)(format_args!("{}: the second adapter's process started (pid {})", self.name, process.id()));
        let (stdout, stderr, stdin) = (process.stdout.take(), process.stderr.take(), process.stdin.take());
        if let Some(err) = stderr {
            let prefix = self.log_prefix;
            let _ = std::thread::Builder::new().name(self.log_thread.into()).spawn(move || relay_log(err, prefix));
        }
        Ok(Started { process, stdin, stdout })
    }

    /// Waits until the child said that its stack is up, or why not. One that
    /// is not ready still runs: how it ends is the caller's.
    pub fn wait_ready(&self, ready: &mpsc::Receiver<Option<Msg>>) -> Result<(), NotReady> {
        match ready.recv_timeout(READY_WAIT) {
            Ok(None) => {
                (self.info)(format_args!("{}: on, on the second adapter", self.name));
                Ok(())
            }
            Ok(Some(msg)) => {
                (self.warn)(format_args!("{}: the second adapter did not open ({})", self.name, msg.key));
                Err(NotReady::Refused(msg))
            }
            Err(_) => {
                let limit = READY_WAIT.as_secs();
                (self.warn)(format_args!("{}: the second adapter did not open within {limit} s", self.name));
                Err(NotReady::NoAnswer)
            }
        }
    }

    /// The child's output ended: without a word before, its adapter did not
    /// open
    pub fn output_ended(&self, ready: &mut ReadyReport) {
        ready.tell(Some(Msg::new(UNAVAILABLE)));
        (self.info)(format_args!("{}: the second adapter's process closed its output", self.name));
    }

    /// One look at a child told to stop: true once it is gone, ended by
    /// force past `deadline`
    pub fn gone(&self, process: &mut Child, deadline: Instant) -> bool {
        match process.try_wait() {
            Ok(Some(status)) => {
                (self.info)(format_args!("{}: the second adapter's process ended ({status})", self.name));
                true
            }
            Ok(None) if Instant::now() < deadline => false,
            _ => {
                (self.warn)(format_args!("{}: the second adapter's process did not end in time, ending it", self.name));
                end_by_force(process);
                true
            }
        }
    }
}

/// One start of a child's stack
struct Attempt {
    stack: Result<Arc<dyn Host>, InitFailure>,
    /// It went through BlueCaster's own driver
    own_driver: bool,
}

/// The child still runs
pub fn running(process: &mut Child) -> bool {
    matches!(process.try_wait(), Ok(None))
}

/// Ends the child and waits until it is gone
pub fn end_by_force(process: &mut Child) {
    let _ = process.kill();
    let _ = process.wait();
}

/// A child's log lines into the core's log, at their level, each after
/// `prefix`
fn relay_log(err: impl Read, prefix: &str) {
    for line in BufReader::new(err).lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let line: String = line.chars().take(2000).collect();
        let (level, text) = split_level(&line);
        match level {
            tracing::Level::ERROR => tracing::error!(target: LOG_TARGET, "{prefix}: {text}"),
            tracing::Level::WARN => tracing::warn!(target: LOG_TARGET, "{prefix}: {text}"),
            tracing::Level::INFO => tracing::info!(target: LOG_TARGET, "{prefix}: {text}"),
            tracing::Level::DEBUG => tracing::debug!(target: LOG_TARGET, "{prefix}: {text}"),
            tracing::Level::TRACE => tracing::trace!(target: LOG_TARGET, "{prefix}: {text}"),
        }
    }
}

/// "  INFO text" (the child's format) -> (INFO, "text"); a line without a
/// level (a panic) is a warning
fn split_level(line: &str) -> (tracing::Level, &str) {
    let trimmed = line.trim_start();
    for (name, level) in [
        ("ERROR", tracing::Level::ERROR),
        ("WARN", tracing::Level::WARN),
        ("INFO", tracing::Level::INFO),
        ("DEBUG", tracing::Level::DEBUG),
        ("TRACE", tracing::Level::TRACE),
    ] {
        if let Some(rest) = trimmed.strip_prefix(name)
            && rest.starts_with(' ')
        {
            return (level, rest.trim_start());
        }
    }
    (tracing::Level::WARN, trimmed)
}

// ---- The child ---------------------------------------------------------

/// The child's command line after its first argument. An option that is not
/// shared goes to `own` with the arguments after it; false: unknown there
/// too.
pub fn parse_args(
    args: &[String],
    mut own: impl FnMut(&str, &mut std::slice::Iter<'_, String>) -> Result<bool, String>,
) -> Result<ChildArgs, String> {
    let (mut transport, mut config, mut service_scope) = (None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--usb" => transport = it.next().map(|v| ChildTransport::Usb(v.clone())),
            "--hci-tcp" => transport = it.next().map(|v| ChildTransport::Tcp(v.clone())),
            "--config" => config = it.next().map(PathBuf::from),
            "--service-scope" => service_scope = true,
            other => {
                if !own(other, &mut it)? {
                    return Err(format!("unknown argument {other}"));
                }
            }
        }
    }
    Ok(ChildArgs {
        transport: transport.ok_or("--usb or --hci-tcp missing")?,
        config: config.ok_or("--config missing")?,
        service_scope,
    })
}

impl ChildKind {
    /// Gives the child's process the core's secret scope and full speed
    pub fn set_up_process(&self, args: &ChildArgs) {
        if args.service_scope {
            crate::os_hooks::os().use_service_scope();
        }
        // As the core (PR #761): Windows throttles a service's threads, which
        // delays the USB completions
        if let Err(e) = crate::os_hooks::os().run_at_full_speed() {
            (self.warn)(format_args!("power throttling could not be turned off: {e}"));
        }
    }

    /// The child's stack on the adapter named. `adjust` changes its
    /// configuration last; it gets the child's own folder. An adapter on
    /// BlueCaster's own driver that hangs is started once more after a reset
    /// of its USB port ([`crate::port_cycle`]): this process had it open, so
    /// this process resets it.
    pub fn start_stack(&self, args: &ChildArgs, adjust: impl Fn(&mut HostConfig, &Path)) -> Result<Arc<dyn Host>, Msg> {
        let started = Instant::now();
        let mut attempt = self.try_start(args, &adjust)?;
        if let Err(f) = attempt.stack
            && started.elapsed() < RESET_WITHIN
            && crate::port_cycle::after_failed_start(f, attempt.own_driver, &|| false)
        {
            attempt = self.try_start(args, &adjust)?;
        }
        attempt.stack.map_err(|f| crate::service::start_failure_message(f, crate::stack::firmware_failure()))
    }

    /// One start of [`ChildKind::start_stack`]. Err: the adapter was not
    /// opened at all.
    fn try_start(&self, args: &ChildArgs, adjust: &impl Fn(&mut HostConfig, &Path)) -> Result<Attempt, Msg> {
        let own = self.dir(&args.config);
        let _ = std::fs::create_dir_all(crate::paths::pairing_dir(&own));
        let mut settings = crate::settings::Settings::default();
        let mut transport = match &args.transport {
            ChildTransport::Tcp(addr) => TransportConfig::Tcp(addr.clone()),
            ChildTransport::Usb(id) => {
                // The main settings' own-driver switch: an adapter on
                // BlueCaster's own driver is this child's only while it is on
                let saved = crate::settings::Settings::load(&args.config);
                settings.debug_mode = saved.debug_mode;
                settings.own_driver = saved.own_driver;
                crate::adapter_way::set(&saved.adapter_way, &args.config);
                let system = check_adapter(id, settings.own_driver())?;
                settings.adapter_id = id.clone();
                match system {
                    Some(controller) => TransportConfig::SystemController(controller),
                    None => TransportConfig::Usb(hci_transport::usb::UsbSelector {
                        instance_id: Some(id.clone()),
                        preferred: Some(id.clone()),
                        ..Default::default()
                    }),
                }
            }
        };
        let mut c = HostConfig::new(crate::a2dp_stack::setup());
        c.link_key_file = Some(crate::paths::link_keys_file(&own));
        c.firmware_dir = Some(crate::paths::firmware_dir(&args.config));
        crate::adapter::configure(&mut c, &mut transport, &settings, &own);
        c.local_name = bt_config::local_name(&crate::os_hooks::os().computer_name().unwrap_or_default());
        adjust(&mut c, &own);
        // Its own keys and the core's; without them it starts as the core
        // does
        for dir in [&own, &args.config] {
            crate::os_hooks::unlock_secrets(dir);
        }
        let c = StackConfig {
            host: c,
            transport: Transport { config: transport, on_shared_radio: None, audio_devices: None },
        };
        let own_driver = crate::port_cycle::on_own_driver(&c.transport.config);
        let stack = crate::stack::start(c, Arc::new(media_queue::stats::LinkStats::default()));
        if let Err(f) = &stack {
            (self.warn)(format_args!("{}: the stack did not start ({f:?})", self.host_name));
        }
        Ok(Attempt { stack, own_driver })
    }
}

/// The adapter is there, on WinUSB (or BlueCaster's own driver while
/// `own_driver` is on), and no other program has it. Its instance ID is not
/// logged (it holds the serial number or address). The controller to open
/// where its way is the system's driver (Linux).
fn check_adapter(id: &str, own_driver: bool) -> Result<Option<String>, Msg> {
    let present = crate::adapter::adapters(false, false);
    let Some(a) = present.iter().find(|a| a.device.instance_id.eq_ignore_ascii_case(id.trim())) else {
        tracing::warn!(target: LOG_TARGET, "second adapter: not connected");
        return Err(Msg::new(UNAVAILABLE));
    };
    let (vid, pid) = (a.device.vid, a.device.pid);
    if !crate::adapter::usable(a, own_driver) {
        tracing::warn!(
            target: LOG_TARGET,
            "second adapter: {vid:04X}:{pid:04X} uses driver {:?}, not WinUSB",
            a.device.driver_kind
        );
        return Err(Msg::new(UNAVAILABLE));
    }
    if a.device.in_use() {
        tracing::warn!(target: LOG_TARGET, "second adapter: {vid:04X}:{pid:04X} is in use by another program");
        return Err(Msg::new(UNAVAILABLE));
    }
    Ok(crate::adapter_way::controller_of(id, &present))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const KIND: ChildKind = ChildKind {
        arg: "--test-host",
        tag: "sink",
        folder: "test-adapter",
        name: "Test",
        log_prefix: "test adapter",
        log_thread: "test-child-log",
        host_name: "test host",
        info: |m| tracing::info!("{m}"),
        warn: |m| tracing::warn!("{m}"),
    };

    #[test]
    fn instance_names() {
        assert_eq!(KIND.instance(""), "sink");
        assert_eq!(KIND.instance("-emu-9100"), "emu-9100-sink");
        let long = format!("-{}", "a".repeat(32));
        assert_eq!(KIND.instance(&long).len(), 32);
        assert!(KIND.instance(&long).ends_with("-sink"));
    }

    #[test]
    fn levels_of_the_childs_lines() {
        assert_eq!(split_level("  INFO A2DP sink: on"), (tracing::Level::INFO, "A2DP sink: on"));
        assert_eq!(split_level(" WARN x"), (tracing::Level::WARN, "x"));
        assert_eq!(split_level("thread 'main' panicked"), (tracing::Level::WARN, "thread 'main' panicked"));
    }

    #[test]
    fn options_of_one_kind_go_to_it() {
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let mut seen = None;
        let a = parse_args(&args("--hci-tcp x --own 5 --config C:/x"), |option, it| {
            seen = Some((option.to_string(), it.next().cloned()));
            Ok(true)
        });
        assert_eq!(a.unwrap().config, PathBuf::from("C:/x"));
        assert_eq!(seen, Some(("--own".into(), Some("5".into()))));
        assert_eq!(parse_args(&args("--other"), |_, _| Ok(false)), Err("unknown argument --other".into()));
        assert_eq!(parse_args(&args("--config"), |_, _| Ok(false)), Err("--usb or --hci-tcp missing".into()));
        assert_eq!(parse_args(&args("--usb x --config"), |_, _| Ok(false)), Err("--config missing".into()));
    }

    #[test]
    fn a_child_is_ready_refused_or_silent() {
        let (mut report, rx) = ready_channel();
        report.tell(ready_message(None, vec!["ignored".into()]));
        // Only its first word counts
        KIND.output_ended(&mut report);
        assert_eq!(KIND.wait_ready(&rx), Ok(()));

        let (mut report, rx) = ready_channel();
        report.tell(ready_message(Some("error.btstack_no_answer".into()), vec!["a".into()]));
        let Err(NotReady::Refused(m)) = KIND.wait_ready(&rx) else { panic!("not refused") };
        assert_eq!((m.key, m.args), ("error.btstack_no_answer", vec!["a".to_string()]));

        // Its output ended without a word, or it sent a key unknown here
        let (mut report, rx) = ready_channel();
        KIND.output_ended(&mut report);
        assert_eq!(KIND.wait_ready(&rx), Err(NotReady::Refused(Msg::new(UNAVAILABLE))));
        assert_eq!(ready_message(Some("something else".into()), Vec::new()), Some(Msg::new(UNAVAILABLE)));

        // The reading thread died: no waiting
        let (report, rx) = ready_channel();
        drop(report);
        assert_eq!(KIND.wait_ready(&rx), Err(NotReady::NoAnswer));
    }

    /// Target, level and text of every event on this thread
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<String>>>);

    impl tracing::Subscriber for Lines {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            struct Text(String);
            impl tracing::field::Visit for Text {
                fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                    if field.name() == "message" {
                        self.0 = format!("{value:?}");
                    }
                }
            }
            let mut text = Text(String::new());
            event.record(&mut text);
            let m = event.metadata();
            self.0.lock().unwrap().push(format!("{} {} {}", m.level(), m.target(), text.0));
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    /// Diagnostics and the emulator read these lines by text and target
    #[test]
    fn the_core_logs_each_child_under_its_own_name_and_target() {
        let expected = |target: &str, name: &str, prefix: &str| {
            vec![
                format!("INFO {target} {name}: on, on the second adapter"),
                format!("WARN {target} {name}: the second adapter did not open (error.sink_adapter_unavailable)"),
                format!("WARN {target} {name}: the second adapter did not open within {} s", READY_WAIT.as_secs()),
                format!("INFO {target} {name}: the second adapter's process closed its output"),
                format!("INFO bluecaster_core::sink_child {prefix}: Bluetooth stack: x"),
                format!("WARN bluecaster_core::sink_child {prefix}: thread 'main' panicked"),
            ]
        };
        for (kind, target, name, prefix) in [
            (&crate::sink_child::CHILD, "bluecaster_core::sink_child", "A2DP sink", "sink adapter"),
            (&crate::assist_child::CHILD, "bluecaster_core::assist_child", "Auracast assistant", "assist adapter"),
        ] {
            let lines = Lines::default();
            tracing::subscriber::with_default(lines.clone(), || {
                for word in [None, Some(Msg::new(UNAVAILABLE))] {
                    let (mut report, rx) = ready_channel();
                    report.tell(word);
                    let _ = kind.wait_ready(&rx);
                }
                let (report, rx) = ready_channel();
                drop(report);
                let _ = kind.wait_ready(&rx);
                kind.output_ended(&mut ready_channel().0);
                relay_log(&b"  INFO Bluetooth stack: x\n\nthread 'main' panicked\n"[..], kind.log_prefix);
            });
            assert_eq!(*lines.0.lock().unwrap(), expected(target, name, prefix));
        }
    }

    #[test]
    fn each_child_has_its_own_name_and_folder() {
        let config = Path::new("config");
        let (sink, assist) = (&crate::sink_child::CHILD, &crate::assist_child::CHILD);
        assert_eq!(sink.dir(config), config.join("sink-adapter"));
        assert_eq!(assist.dir(config), config.join("assist-adapter"));
        assert_eq!((sink.instance("-svc"), assist.instance("-svc")), ("svc-sink".into(), "svc-assist".into()));
    }
}
