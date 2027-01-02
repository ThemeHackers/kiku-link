//! Linux: `bluecaster-hci-open` opens the controller's user channel and
//! passes the socket here. Only it needs a privilege; reading and writing
//! the open socket takes none.

use std::io::{self, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use hci_open_proto::{Answer, MAX_ANSWER, PROGRAM, Refusal};
use rustix::event::{EventfdFlags, PollFd, PollFlags, eventfd, poll};
use rustix::fs::{Access, access, getxattr};
use rustix::io::Errno;
use rustix::net::sockopt::{Timeout, set_socket_timeout};
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recv, recvmsg};

use super::{HciSocket, Helper, OpenFailure, Opener, SEND_TIMEOUT};

/// Where packages and the install script put the helper
const INSTALLED: [&str; 2] = ["/usr/libexec/bluecaster", "/usr/local/libexec/bluecaster"];
/// The helper tries for about a second. Turning a controller off can take
/// the system longer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// It exits right after its answer
const EXIT_TIMEOUT: Duration = Duration::from_secs(1);

pub struct SystemOpener;

impl Opener for SystemOpener {
    type Socket = UserChannel;

    fn open(&mut self, controller: &str) -> Result<UserChannel, OpenFailure> {
        // Never handed to a program unchecked
        if hci_open_proto::controller_index(controller).is_none() {
            return Err(OpenFailure::Refused(Refusal::BadName));
        }
        open_with(&helpers(beside()), controller)
    }
}

/// The folder of this program
fn beside() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.to_path_buf())
}

/// The best of the helpers an open would ask
pub fn helper() -> Helper {
    state_of(&helpers(beside()), rustix::process::geteuid().is_root())
}

fn state_of(helpers: &[PathBuf], root: bool) -> Helper {
    let mut there = helpers.iter().filter(|h| h.is_file()).peekable();
    if there.peek().is_none() {
        Helper::Missing
    } else if there.any(|h| access(h, Access::EXEC_OK).is_ok() && (root || privileged(h))) {
        Helper::Ready
    } else {
        Helper::NotAllowed
    }
}

/// Whether the file gives its privilege to whoever starts it: a capability,
/// or root's own. One that cannot be told is taken to: the open says why it
/// fails.
fn privileged(helper: &Path) -> bool {
    let set_uid = std::fs::metadata(helper).is_ok_and(|m| m.uid() == 0 && m.mode() & 0o4000 != 0);
    set_uid || !matches!(getxattr(helper, "security.capability", &mut [0u8; 64]), Err(Errno::NODATA))
}

/// Where the helper may be, in the order asked. Never PATH or the current
/// folder: what is found there need not be BlueCaster's.
fn helpers(beside: Option<PathBuf>) -> Vec<PathBuf> {
    beside.into_iter().chain(INSTALLED.map(PathBuf::from)).map(|dir| dir.join(PROGRAM)).collect()
}

/// The kernel's node of virtual controllers, which only root may open unless
/// the system's rules say otherwise
pub(crate) fn open_virtual_node() -> Result<OwnedFd, OpenFailure> {
    ask_each(&helpers(beside()), hci_open_proto::VIRTUAL)
}

fn open_with(helpers: &[PathBuf], controller: &str) -> Result<UserChannel, OpenFailure> {
    UserChannel::new(ask_each(helpers, controller)?).map_err(|_| OpenFailure::HelperFailed)
}

/// The descriptor of the first helper that opens `controller` (or
/// hci-open-proto's `VIRTUAL`)
fn ask_each(helpers: &[PathBuf], controller: &str) -> Result<OwnedFd, OpenFailure> {
    let mut told = None;
    for helper in helpers.iter().filter(|h| h.is_file()) {
        match ask(helper, controller) {
            Ok(descriptor) => return Ok(descriptor),
            Err(e) => {
                tracing::debug!("HCI socket: {e}");
                // One that was built or unpacked has no privilege, and one
                // may be too old: the installed one can still do it
                let next = matches!(
                    e,
                    OpenFailure::Refused(Refusal::Permission | Refusal::Protocol | Refusal::BadName)
                        | OpenFailure::HelperFailed
                );
                if !next {
                    return Err(e);
                }
                told.get_or_insert(e);
            }
        }
    }
    Err(told.unwrap_or(OpenFailure::HelperMissing))
}

/// Runs one helper and takes the descriptor it opened
fn ask(helper: &Path, controller: &str) -> Result<OwnedFd, OpenFailure> {
    let failed = |what: &str, e: io::Error| {
        tracing::warn!("HCI socket: {PROGRAM}: {what}: {e}");
        OpenFailure::HelperFailed
    };
    let (ours, its) = UnixStream::pair().map_err(|e| failed("socket pair", e))?;
    let mut child = Command::new(helper)
        .args(hci_open_proto::arguments(controller))
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::from(OwnedFd::from(its)))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| failed("not started", e))?;
    let answer = receive(&ours, ANSWER_TIMEOUT);
    end(&mut child);
    match answer.map_err(|e| failed("no answer", e))? {
        (Some(Answer::Opened), Some(socket)) => Ok(socket),
        (Some(Answer::Refused(why)), None) => Err(OpenFailure::Refused(why)),
        _ => Err(failed("answer not understood", io::ErrorKind::InvalidData.into())),
    }
}

/// The helper's answer and the descriptor that came with it
fn receive(from: &UnixStream, timeout: Duration) -> io::Result<(Option<Answer>, Option<OwnedFd>)> {
    from.set_read_timeout(Some(timeout))?;
    let mut line = [0u8; MAX_ANSWER];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let got = loop {
        match recvmsg(from, &mut [IoSliceMut::new(&mut line)], &mut control, RecvFlags::CMSG_CLOEXEC) {
            Err(Errno::INTR) => {}
            r => break r?,
        }
    };
    let mut sockets = control.drain().filter_map(|m| match m {
        RecvAncillaryMessage::ScmRights(fds) => Some(fds),
        _ => None,
    });
    let socket = sockets.next().and_then(|mut fds| fds.next());
    Ok((Answer::parse(line.get(..got.bytes).unwrap_or_default()), socket))
}

/// Waits for the helper's end, and ends it if it does not come
fn end(child: &mut Child) {
    let until = Instant::now() + EXIT_TIMEOUT;
    let mut killed = false;
    loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
            Ok(None) if !killed => {
                killed = true;
                tracing::warn!("HCI socket: {PROGRAM} does not end by itself");
                if child.kill().is_err() {
                    return;
                }
                // Gone at once, unless the system holds it
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => return,
        }
    }
}

/// The controller's HCI socket
pub struct UserChannel {
    socket: OwnedFd,
    /// Readable once reading is to end
    stop: OwnedFd,
}

impl UserChannel {
    fn new(socket: OwnedFd) -> io::Result<UserChannel> {
        set_socket_timeout(&socket, Timeout::Send, Some(SEND_TIMEOUT))?;
        let stop = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?;
        Ok(UserChannel { socket, stop })
    }
}

impl HciSocket for UserChannel {
    fn write(&self, packet: &[u8]) -> io::Result<usize> {
        Ok(rustix::io::write(&self.socket, packet)?)
    }

    fn read(&self, buffer: &mut [u8]) -> io::Result<Option<usize>> {
        let mut fds = [
            PollFd::from_borrowed_fd(self.stop.as_fd(), PollFlags::IN),
            PollFd::from_borrowed_fd(self.socket.as_fd(), PollFlags::IN),
        ];
        poll(&mut fds, None)?;
        if !fds[0].revents().is_empty() {
            return Ok(None);
        }
        match recv(&self.socket, buffer, RecvFlags::DONTWAIT) {
            Ok((n, _)) => Ok(Some(n)),
            // Nothing left to read, and nothing will come: without this the
            // poll above returns at once for ever
            Err(Errno::AGAIN) if fds[1].revents().intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL) => {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            Err(e) => Err(e.into()),
        }
    }

    fn stop(&self) {
        let _ = rustix::io::write(&self.stop, &1u64.to_ne_bytes());
    }
}

#[cfg(test)]
mod tests {
    use std::io::IoSlice;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;

    use rustix::net::{
        AddressFamily, SendAncillaryBuffer, SendAncillaryMessage, SendFlags, Shutdown, SocketFlags, SocketType,
        sendmsg, shutdown, socketpair,
    };

    use super::*;

    /// A helper made of a shell script, in a folder of its own. Another
    /// process writes the file: a program that another test starts has a copy
    /// of everything this process has open until it runs, and a file that is
    /// open for writing cannot be started.
    struct Script(PathBuf);

    impl Script {
        fn new(name: &str, body: &str) -> Script {
            let dir = std::env::temp_dir().join(format!("bluecaster-hci-open-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join(PROGRAM);
            let made = Command::new("/bin/sh")
                .args(["-c", "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh"])
                .arg(format!("#!/bin/sh\n{body}\n"))
                .arg(&file)
                .status();
            assert!(made.unwrap().success());
            Script(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join(PROGRAM)
        }
    }

    impl Drop for Script {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn opened(helpers: &[PathBuf]) -> Option<OpenFailure> {
        open_with(helpers, "hci0").err()
    }

    #[test]
    fn the_helper_is_looked_for_in_three_places() {
        let found = helpers(Some("/opt/bc".into()));
        let places = ["/opt/bc", "/usr/libexec/bluecaster", "/usr/local/libexec/bluecaster"];
        assert_eq!(found, places.map(|p| Path::new(p).join("bluecaster-hci-open")));
        assert!(found.iter().all(|p| p.is_absolute()));
        assert_eq!(opened(&["/nonexistent/x".into()]), Some(OpenFailure::HelperMissing));
        assert_eq!(SystemOpener.open("eth0").err(), Some(OpenFailure::Refused(Refusal::BadName)));
    }

    #[test]
    fn a_helper_without_its_privilege_is_told_before_it_is_started() {
        let s = Script::new("state", "exit 3");
        let missing = PathBuf::from("/nonexistent/x");
        assert_eq!(state_of(std::slice::from_ref(&missing), true), Helper::Missing);
        assert_eq!(state_of(&[missing.clone(), s.file()], false), Helper::NotAllowed);
        assert_eq!(state_of(&[missing, s.file()], true), Helper::Ready);
        std::fs::set_permissions(s.file(), PermissionsExt::from_mode(0o644)).unwrap();
        assert_eq!(state_of(&[s.file()], true), Helper::NotAllowed);
    }

    #[test]
    fn its_refusal_is_taken_and_the_next_one_asked() {
        // The arguments, and an environment of nothing it was not given
        let check = r#"[ "$1 $2" = "1 hci0" ] && [ -z "$HOME" ] || exit 3"#;
        let busy = Script::new("busy", &format!("{check}\necho 'error busy' >&0; exit 1"));
        let denied = Script::new("denied", "echo 'error permission' >&0; exit 1");
        let (busy_is, denied_is) = (Refusal::Busy, Refusal::Permission);
        assert_eq!(opened(&[busy.file()]), Some(OpenFailure::Refused(busy_is)));
        // Without a privilege: the installed one is asked, and its answer
        // counts only if it is a better one
        assert_eq!(opened(&[denied.file(), busy.file()]), Some(OpenFailure::Refused(busy_is)));
        assert_eq!(opened(&[busy.file(), denied.file()]), Some(OpenFailure::Refused(busy_is)));
        assert_eq!(opened(&[denied.file(), "/nonexistent/x".into()]), Some(OpenFailure::Refused(denied_is)));
    }

    #[test]
    fn a_helper_that_says_nothing_useful_is_a_failure() {
        for (name, body) in [("silent", "exit 0"), ("odd", "echo hello >&0"), ("nothing-sent", "echo ok >&0")] {
            let s = Script::new(name, body);
            assert_eq!(opened(&[s.file()]), Some(OpenFailure::HelperFailed), "{name}");
        }
    }

    #[test]
    fn an_answer_is_not_waited_for_for_ever() {
        let (ours, _its) = UnixStream::pair().unwrap();
        let t = Instant::now();
        assert!(receive(&ours, Duration::from_millis(50)).is_err());
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn packets_stay_whole_and_a_stop_ends_the_read() {
        let (a, b) = socketpair(AddressFamily::UNIX, SocketType::SEQPACKET, SocketFlags::CLOEXEC, None).unwrap();
        let (a, b) = (UserChannel::new(a).unwrap(), UserChannel::new(b).unwrap());
        assert_eq!(a.write(&[1, 2, 3]).unwrap(), 3);
        assert_eq!(a.write(&[4, 5]).unwrap(), 2);
        let mut buffer = [0; 16];
        assert_eq!(b.read(&mut buffer).unwrap(), Some(3));
        assert_eq!(b.read(&mut buffer).unwrap(), Some(2));
        assert_eq!(buffer[..2], [4, 5]);
        std::thread::scope(|s| {
            let read = s.spawn(|| b.read(&mut [0; 16]).unwrap());
            std::thread::sleep(Duration::from_millis(20));
            b.stop();
            assert_eq!(read.join().unwrap(), None);
        });
        assert_eq!(b.read(&mut buffer).unwrap(), None, "for good");
        // The other end is gone. Closing it is not enough here: a program that
        // another test starts has a copy of it until it runs.
        shutdown(&b.socket, Shutdown::Both).unwrap();
        drop(b);
        assert_eq!(a.write(&[1]).unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert!(matches!(a.read(&mut buffer), Ok(Some(0)) | Err(_)));
    }

    /// Which of `descriptors` a program started now has
    fn inherited(descriptors: &[&OwnedFd]) -> Vec<bool> {
        let look = r#"for n in "$@"; do [ -e "/proc/self/fd/$n" ] && echo true || echo false; done"#;
        let numbers = descriptors.iter().map(|d| d.as_raw_fd().to_string());
        let out = Command::new("/bin/sh").args(["-c", look, "sh"]).args(numbers).output().unwrap();
        String::from_utf8(out.stdout).unwrap().lines().map(|l| l.parse().unwrap()).collect()
    }

    /// A window or a second core that outlives this one would hold the
    /// controller
    #[test]
    fn a_program_started_later_has_no_part_of_the_socket() {
        let (ours, its) = UnixStream::pair().unwrap();
        let (sent, _controller) =
            socketpair(AddressFamily::UNIX, SocketType::SEQPACKET, SocketFlags::CLOEXEC, None).unwrap();
        let sent = [sent.as_fd()];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        assert!(control.push(SendAncillaryMessage::ScmRights(&sent)));
        let line = Answer::Opened.line();
        sendmsg(&its, &[IoSlice::new(line.as_bytes())], &mut control, SendFlags::empty()).unwrap();
        let (answer, socket) = receive(&ours, ANSWER_TIMEOUT).unwrap();
        assert_eq!(answer, Some(Answer::Opened));
        let channel = UserChannel::new(socket.unwrap()).unwrap();
        // One that is inherited, to see that the look finds it
        let open = rustix::io::dup(std::fs::File::open("/dev/null").unwrap()).unwrap();
        assert_eq!(inherited(&[&open, &channel.socket, &channel.stop]), [true, false, false]);
    }
}
