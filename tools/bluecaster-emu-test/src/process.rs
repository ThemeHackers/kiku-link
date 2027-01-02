//! The programs of a case. Whatever happens to the case or to the test
//! runner, none of them, nor anything they started, outlives it.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use crate::os;

/// How long a stopped program may take to end before it is killed
const STOP_LIMIT: Duration = Duration::from_secs(10);
/// How long what a program started may take to end after it
const LEFT_LIMIT: Duration = Duration::from_secs(5);
/// How long the last output of a program that ended may take to reach its file
const LOG_LIMIT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(20);

/// A program to start: its file, arguments, and variables beside the
/// runner's own
#[derive(Debug, Clone, Default)]
pub struct Command {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: BTreeMap<String, OsString>,
    pub folder: Option<PathBuf>,
    /// The runner's variables that begin with one of these are left out
    without: Vec<&'static str>,
    /// Or all of them
    only_env: bool,
    /// Whom it runs as, if not as the runner
    user: Option<u32>,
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

    /// Without the runner's own variables that begin with one of these
    pub fn without(mut self, beginnings: &[&'static str]) -> Command {
        self.without.extend(beginnings);
        self
    }

    /// Without any of the runner's own variables
    pub fn only_env(mut self) -> Command {
        self.only_env = true;
        self
    }

    /// As another user, which takes root's rights
    pub fn user(mut self, id: u32) -> Command {
        self.user = Some(id);
        self
    }

    fn std(&self) -> std::process::Command {
        let mut command = std::process::Command::new(&self.program);
        for (name, _) in std::env::vars_os() {
            if self.without.iter().any(|start| name.to_string_lossy().starts_with(start)) {
                command.env_remove(name);
            }
        }
        if self.only_env {
            command.env_clear();
        }
        if let Some(user) = self.user {
            os::as_user(&mut command, user);
        }
        command.args(&self.args).envs(&self.env).stdin(Stdio::null());
        if let Some(folder) = &self.folder {
            command.current_dir(folder);
        }
        command
    }

    /// Runs it to its end, with the runner's own output
    pub fn status(&self) -> Result<ExitStatus, String> {
        self.std().status().map_err(|e| self.failed(e))
    }

    fn failed(&self, e: io::Error) -> String {
        format!("{} did not start: {e}", self.program.display())
    }
}

/// What a program is to the operating system
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Normal,
    /// It stands for a device, which a busy PC does not slow down: on Windows
    /// it goes before other programs
    Device,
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
        self.start_in(command, File::create(log).map_err(|e| format!("{}: {e}", log.display()))?)
    }

    /// The same with an open file
    pub fn start_in(&self, command: &Command, log: File) -> Result<Running, String> {
        let (reader, writer) = os::log_pipe().map_err(|e| command.failed(e))?;
        let copy = writer.try_clone().map_err(|e| command.failed(e))?;
        let mut std = command.std();
        let child =
            self.group.spawn(std.stdout(writer).stderr(copy), Priority::Normal).map_err(|e| command.failed(e))?;
        Ok(Running { child, log: Some(write_log(reader, log)) })
    }

    /// Starts a program on a terminal
    #[cfg(target_os = "linux")]
    pub fn start_on(&self, command: &Command, terminal: File) -> Result<Running, String> {
        let copy = || terminal.try_clone().map_err(|e| command.failed(e));
        let mut std = command.std();
        std.stdin(copy()?).stdout(copy()?).stderr(copy()?);
        let child = self.group.spawn(&mut std, Priority::Normal).map_err(|e| command.failed(e))?;
        Ok(Running { child, log: None })
    }

    /// Starts an emulated device with its output in a file, and waits for the
    /// line with which it says that it can be used
    pub fn start_ready(&self, command: &Command, log: &Path, limit: Duration) -> Result<(Running, String), String> {
        let mut file = File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
        let (reader, writer) = os::log_pipe().map_err(|e| command.failed(e))?;
        let copy = writer.try_clone().map_err(|e| command.failed(e))?;
        let mut std = command.std();
        let child =
            self.group.spawn(std.stdout(writer).stderr(copy), Priority::Device).map_err(|e| command.failed(e))?;
        // Its copies of the pipe's end go, or the pipe would never end
        drop(std);
        let mut running = Running { child, log: None };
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
        let child = self.group.spawn(std.stdout(Stdio::piped()).stderr(Stdio::piped()), Priority::Normal);
        let output = child.and_then(Child::wait_with_output).map_err(|e| command.failed(e))?;
        Ok(crate::text_of(&output.stdout))
    }

    /// What runs now, also what the started programs started: name and number
    pub fn running(&self) -> Vec<String> {
        self.group.left()
    }

    /// Ends everything at once
    pub fn kill(&self) {
        self.group.kill_all();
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

/// Writes a program's output to its file. The program itself never waits for
/// the disk, which can hold up a single write for hundreds of milliseconds:
/// BlueCaster would send its audio late. The answer ends once the file has
/// everything
fn write_log(mut output: impl io::Read + Send + 'static, mut log: impl Write + Send + 'static) -> Receiver<()> {
    let (writing, written) = channel();
    std::thread::spawn(move || {
        let _writing = writing;
        let _ = io::copy(&mut output, &mut log);
    });
    written
}

fn name_of(command: &Command) -> String {
    let path = &command.program;
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// A program that was started
pub struct Running {
    child: Child,
    /// Ends once its log file has everything
    log: Option<Receiver<()>>,
}

impl Running {
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// How it ended, or None while it runs. Once it has ended, its log file
    /// is complete
    pub fn ended(&mut self) -> Option<Exit> {
        let exit = self.child.try_wait().ok().flatten().map(Exit::of)?;
        self.wait_for_log();
        Some(exit)
    }

    /// Only for a while: a program that it started may still have the pipe
    fn wait_for_log(&mut self) {
        if let Some(log) = self.log.take() {
            let _ = log.recv_timeout(LOG_LIMIT);
        }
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
        self.wait_for_log();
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A disk that is stuck until the sender is dropped
    struct Stuck(Receiver<()>, std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl Write for Stuck {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let _ = self.0.recv();
            self.1.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// The test would hang if the program waited for the disk
    #[test]
    fn a_stuck_disk_does_not_hold_up_a_program() {
        // What every system's pipe has room for
        const OUTPUT: usize = 16 * 1024;
        let (let_go, stuck) = channel();
        let file = std::sync::Arc::<std::sync::Mutex<Vec<u8>>>::default();
        let (reader, mut writer) = os::log_pipe().unwrap();
        let written = write_log(reader, Stuck(stuck, file.clone()));
        writer.write_all(&[b'x'; OUTPUT]).unwrap();
        drop(writer);
        assert!(file.lock().unwrap().is_empty());
        drop(let_go);
        assert_eq!(written.recv(), Err(std::sync::mpsc::RecvError));
        assert_eq!(file.lock().unwrap().len(), OUTPUT);
    }
}
