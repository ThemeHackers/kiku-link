//! The programs of a case. Whatever happens to the case or to the test
//! runner, none of them, nor anything they started, outlives it.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use crate::os;

/// How long a stopped program may take to end before it is killed
const STOP_LIMIT: Duration = Duration::from_secs(10);
/// How long what a program started may take to end after it
const LEFT_LIMIT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(20);

/// A program to start: its file, arguments, and variables beside the
/// runner's own
#[derive(Debug, Clone, Default)]
pub struct Command {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: BTreeMap<String, OsString>,
    pub folder: Option<PathBuf>,
}

impl Command {
    pub fn new(program: impl Into<PathBuf>) -> Command {
        Command { program: program.into(), ..Command::default() }
    }

    pub fn args(mut self, args: impl IntoIterator<Item = impl Into<OsString>>) -> Command {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn env(mut self, name: &str, value: impl Into<OsString>) -> Command {
        self.env.insert(name.to_string(), value.into());
        self
    }

    pub fn folder(mut self, folder: impl Into<PathBuf>) -> Command {
        self.folder = Some(folder.into());
        self
    }

    fn std(&self) -> std::process::Command {
        let mut command = std::process::Command::new(&self.program);
        command.args(&self.args).envs(&self.env).stdin(Stdio::null());
        if let Some(folder) = &self.folder {
            command.current_dir(folder);
        }
        command
    }

    fn failed(&self, e: io::Error) -> String {
        format!("{} did not start: {e}", self.program.display())
    }
}

/// How a program ended
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// Its exit code; None: ended by a signal
    Code(Option<i32>),
    /// Killed: it ran longer than it may
    Timeout,
}

impl Exit {
    pub fn ok(self) -> bool {
        self == Exit::Code(Some(0))
    }

    fn of(status: ExitStatus) -> Exit {
        Exit::Code(status.code())
    }
}

impl std::fmt::Display for Exit {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Exit::Code(Some(code)) => write!(f, "{code}"),
            Exit::Code(None) => f.write_str("a signal"),
            Exit::Timeout => f.write_str("timeout"),
        }
    }
}

/// The programs of one case. Dropping it ends them all
pub struct Programs {
    group: os::Group,
}

impl Programs {
    pub fn new() -> Result<Programs, String> {
        let group = os::Group::new().map_err(|e| format!("no process group: {e}"))?;
        Ok(Programs { group })
    }

    /// Starts a program with its output in a file
    pub fn start(&self, command: &Command, log: &Path) -> Result<Running, String> {
        let log = File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
        let copy = log.try_clone().map_err(|e| command.failed(e))?;
        let mut std = command.std();
        let child = self.group.spawn(std.stdout(log).stderr(copy)).map_err(|e| command.failed(e))?;
        Ok(Running { child })
    }

    /// Starts a program with its output in a file, and waits for the line
    /// with which it says that it can be used
    pub fn start_ready(&self, command: &Command, log: &Path, limit: Duration) -> Result<(Running, String), String> {
        let mut file = File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
        let (reader, writer) = io::pipe().map_err(|e| command.failed(e))?;
        let copy = writer.try_clone().map_err(|e| command.failed(e))?;
        let mut std = command.std();
        let child = self.group.spawn(std.stdout(writer).stderr(copy)).map_err(|e| command.failed(e))?;
        // Its copies of the pipe's end go, or the pipe would never end
        drop(std);
        let mut running = Running { child };
        let (lines, ready) = channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            let mut line = Vec::new();
            while matches!(reader.read_until(b'\n', &mut line), Ok(n) if n > 0) {
                let _ = file.write_all(&line);
                if line.starts_with(b"READY") {
                    let _ = lines.send(String::from_utf8_lossy(&line).trim().to_string());
                }
                line.clear();
            }
        });
        match ready.recv_timeout(limit) {
            Ok(line) => Ok((running, line)),
            Err(e) => {
                running.kill();
                let what = if e == RecvTimeoutError::Timeout { "was not ready in time" } else { "did not start" };
                Err(format!("{} {what}, see {}", name_of(command), log.display()))
            }
        }
    }

    /// Runs a program to its end and returns its output (standard output
    /// only, as the reports of `bluecaster_decode`)
    pub fn output(&self, command: &Command) -> Result<String, String> {
        let mut std = command.std();
        let child = self.group.spawn(std.stdout(Stdio::piped()).stderr(Stdio::piped()));
        let output = child.and_then(Child::wait_with_output).map_err(|e| command.failed(e))?;
        Ok(crate::text_of(&output.stdout))
    }

    /// Once every program of the case was stopped: ends what they left
    /// behind, and says what that was
    pub fn end(&self) -> Vec<String> {
        let deadline = Instant::now() + LEFT_LIMIT;
        loop {
            let left = self.group.left();
            if left.is_empty() || Instant::now() >= deadline {
                self.group.kill_all();
                return left;
            }
            std::thread::sleep(POLL);
        }
    }
}

/// The program, or the script it runs
fn name_of(command: &Command) -> String {
    let script = command.args.iter().map(Path::new).find(|a| a.extension().is_some_and(|e| e == "py"));
    let path = script.unwrap_or(&command.program);
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// A program that was started
pub struct Running {
    child: Child,
}

impl Running {
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// How it ended, or None while it runs
    pub fn ended(&mut self) -> Option<Exit> {
        self.child.try_wait().ok().flatten().map(Exit::of)
    }

    /// Waits for its end; None after `limit`
    pub fn wait(&mut self, limit: Duration) -> Option<Exit> {
        let deadline = Instant::now() + limit;
        loop {
            let ended = self.ended();
            if ended.is_some() || Instant::now() >= deadline {
                return ended;
            }
            std::thread::sleep(POLL);
        }
    }

    /// Waits for its end, and kills it after `limit`
    pub fn finish(&mut self, limit: Duration) -> Exit {
        self.wait(limit).unwrap_or_else(|| {
            self.kill();
            Exit::Timeout
        })
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Asks it to end, and kills it if it does not
    pub fn stop(&mut self) {
        if self.ended().is_none() {
            os::terminate(&mut self.child);
            self.finish(STOP_LIMIT);
        }
    }
}

/// Ends a process by its number
pub fn kill(id: u32) -> io::Result<()> {
    os::kill(id)
}

/// Waits until `found` has a value; None after `limit`
pub fn wait_for<T>(limit: Duration, mut found: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + limit;
    loop {
        let value = found();
        if value.is_some() || Instant::now() >= deadline {
            return value;
        }
        std::thread::sleep(POLL);
    }
}
