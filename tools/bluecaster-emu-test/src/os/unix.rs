use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, MutexGuard};

use crate::process::Priority;

#[cfg(target_os = "linux")]
const SIGINT: i32 = 2;
const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;

/// Kills the process groups it was told of once its input ends, however the
/// test runner ended. In a group of its own, so Ctrl+C does not end it too
const REAPER: &str = r#"
groups=" "
while read -r change group; do
    case $change in
        +) groups="$groups$group " ;;
        -) groups="${groups%% $group *} ${groups#* $group }" ;;
    esac
done
for group in $groups; do kill -KILL -- "-$group" 2>/dev/null; done
"#;

unsafe extern "C" {
    #[link_name = "kill"]
    fn send_signal(process: i32, signal: i32) -> i32;
}

fn signal(process: i32, signal: i32) -> io::Result<()> {
    // SAFETY: takes no pointer
    if unsafe { send_signal(process, signal) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// A pipe for a program's output. The system gives it room for 64 KiB (less
/// on macOS)
pub fn log_pipe() -> io::Result<(io::PipeReader, io::PipeWriter)> {
    io::pipe()
}

/// The processes of a case, with those they start themselves: a process
/// group for each program, and those that its children made for themselves
pub struct Group {
    groups: Mutex<Vec<i32>>,
    reaper: Mutex<(Child, ChildStdin)>,
}

impl Group {
    pub fn new() -> io::Result<Group> {
        let mut reaper = Command::new("/bin/sh")
            .args(["-c", REAPER])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        let told = reaper.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(Group { groups: Mutex::default(), reaper: Mutex::new((reaper, told)) })
    }

    pub fn spawn(&self, command: &mut Command, _: Priority) -> io::Result<Child> {
        let child = command.process_group(0).spawn()?;
        let id = child.id() as i32;
        self.tell('+', id);
        self.groups.lock().unwrap_or_else(|e| e.into_inner()).push(id);
        Ok(child)
    }

    fn tell(&self, change: char, group: i32) {
        let mut reaper = self.reaper.lock().unwrap_or_else(|e| e.into_inner());
        let _ = writeln!(reaper.1, "{change} {group}");
    }

    /// What still runs of the group. A group that is gone is forgotten: its
    /// number may be given out again
    pub fn left(&self) -> Vec<String> {
        let processes = processes();
        let mut groups = self.adopt(&processes);
        groups.retain(|&g| {
            let alive = signal(-g, 0).is_ok();
            if !alive {
                self.tell('-', g);
            }
            alive
        });
        let Some(processes) = processes else {
            return groups.iter().map(|g| format!("process group {g}")).collect();
        };
        let left = processes.iter().filter(|p| groups.contains(&p.group));
        left.map(|p| format!("{} (process {})", p.name, p.id)).collect()
    }

    /// Adds the groups of what the known groups started. The parent has to be
    /// there still: later, nothing tells where a process came from
    fn adopt(&self, processes: &Option<Vec<Process>>) -> MutexGuard<'_, Vec<i32>> {
        let mut groups = self.groups.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(new) = processes.as_deref().and_then(|all| started_by(&groups, all)) {
            self.tell('+', new);
            groups.push(new);
        }
        groups
    }

    pub fn kill_all(&self) {
        for g in self.adopt(&processes()).iter() {
            let _ = signal(-g, SIGKILL);
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.kill_all();
        // The reaper's input stays open until the fields go: end it here
        let reaper = self.reaper.get_mut().unwrap_or_else(|e| e.into_inner());
        let _ = reaper.0.kill();
        let _ = reaper.0.wait();
    }
}

struct Process {
    id: i32,
    parent: i32,
    group: i32,
    name: String,
}

/// What runs, from /proc. None where there is none (macOS)
fn processes() -> Option<Vec<Process>> {
    let read = |entry: std::fs::DirEntry| {
        let id = entry.file_name().to_str()?.parse().ok()?;
        let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
        // "id (name) state parent group ...": the name may hold anything
        let (head, tail) = stat.rsplit_once(") ")?;
        let fields: Vec<&str> = tail.split(' ').take(3).collect();
        let [state, parent, group] = fields[..] else { return None };
        let name = head.split_once('(')?.1.to_string();
        (state != "Z").then_some(Process { id, parent: parent.parse().ok()?, group: group.parse().ok()?, name })
    };
    Some(std::fs::read_dir("/proc").ok()?.flatten().filter_map(read).collect())
}

/// A group outside `groups` whose first process was started by one of them
fn started_by(groups: &[i32], processes: &[Process]) -> Option<i32> {
    let known = |id| processes.iter().any(|p| p.id == id && groups.contains(&p.group));
    let new = |p: &&Process| p.id == p.group && !groups.contains(&p.group) && known(p.parent);
    processes.iter().find(new).map(|p| p.group)
}

/// Ends a process by its number
pub fn kill(id: u32) -> io::Result<()> {
    signal(id as i32, SIGTERM)
}

/// Ctrl+C for a process
#[cfg(target_os = "linux")]
pub fn interrupt(id: u32) -> io::Result<()> {
    signal(id as i32, SIGINT)
}

/// The command runs as this user and its group, and in no other group
pub fn as_user(command: &mut Command, id: u32) {
    command.uid(id).gid(id);
}

/// Asks a program to end
pub fn terminate(child: &mut Child) {
    let _ = signal(child.id() as i32, SIGTERM);
}

/// A file of the pairing folder; empty if there is none
pub fn read_secret(path: &Path) -> Result<Vec<u8>, String> {
    Ok(std::fs::read(path).unwrap_or_default())
}

/// The socket of a core with this instance, XDG_RUNTIME_DIR and settings
/// folder
pub fn socket(instance: &str, runtime: &Path, settings: &Path) -> PathBuf {
    ipc::socket::path_in(Some(runtime.to_owned()), settings, &format!("-{instance}"))
}

/// The core's Unix domain socket
pub struct Connection(UnixStream);

impl Connection {
    pub fn open(_instance: &str, socket: &Path) -> io::Result<Connection> {
        Ok(Connection(UnixStream::connect(socket)?))
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.set_nonblocking(false)?;
        self.0.write_all(bytes)
    }

    /// What has arrived, maybe nothing
    pub fn read_waiting(&mut self) -> io::Result<Vec<u8>> {
        self.0.set_nonblocking(true)?;
        let mut bytes = vec![0; 65536];
        match self.0.read(&mut bytes) {
            Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => {
                bytes.truncate(count);
                Ok(bytes)
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }
}

// Only Linux can tell which programs a case left
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_child_in_a_group_of_its_own_belongs_to_the_case() {
        let group = Group::new().unwrap();
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", "setsid sleep 60 & wait"]).stdout(Stdio::null()).stderr(Stdio::null());
        let mut shell = group.spawn(&mut shell, Priority::Normal).unwrap();
        let sleeps = || group.left().iter().any(|line| line.starts_with("sleep "));
        let soon = |look: &dyn Fn() -> bool| {
            (0..100).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(50));
                look()
            })
        };
        assert!(soon(&sleeps));
        shell.kill().unwrap();
        shell.wait().unwrap();
        assert!(sleeps(), "it is still known once its parent is gone");
        group.kill_all();
        assert!(soon(&|| !sleeps()));
    }
}
