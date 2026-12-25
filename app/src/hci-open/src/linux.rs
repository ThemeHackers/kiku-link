use std::io::IoSlice;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::process::ExitCode;
use std::time::Duration;

use hci_open_proto::{Answer, Refusal, Request, parse_arguments};
use hci_socket_sys::{Error, HciSocket};
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::net::sockopt::socket_domain;
use rustix::net::{AddressFamily, SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
use rustix::thread::{CapabilitySet, CapabilitySets, set_capabilities};

/// The system's Bluetooth service may turn the controller on again between
/// the two calls: they are tried so often, over about a second
const ATTEMPTS: u32 = 5;
const PAUSE: Duration = Duration::from_millis(250);
/// The kernel's node of virtual Bluetooth controllers (module hci_vhci):
/// each open file of it can become one controller, which is gone when the
/// file closes
const VIRTUAL_NODE: &str = "/dev/vhci";

pub fn main() -> ExitCode {
    let stdin = std::io::stdin();
    if !matches!(socket_domain(&stdin), Ok(AddressFamily::UNIX)) {
        eprintln!("bluecaster-hci-open is started by BlueCaster.");
        return ExitCode::FAILURE;
    }
    let arguments: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let opened = parse_arguments(&arguments).and_then(open);
    // From here on without the privilege. Should that fail, nothing is
    // handed over.
    let opened = give_up_privilege().and(opened);
    let (answer, socket) = match &opened {
        Ok(socket) => (Answer::Opened, Some(socket.as_fd())),
        Err(why) => (Answer::Refused(*why), None),
    };
    if send(stdin.as_fd(), answer, socket) && opened.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn open(request: Request) -> Result<Opened, Refusal> {
    let index = match request {
        Request::Controller(index) => index,
        Request::Virtual => return open_node(VIRTUAL_NODE).map(Opened::Node),
    };
    let socket = HciSocket::open().map_err(refusal)?;
    take(|| socket.bring_down(index), || socket.bind_user_channel(index), || std::thread::sleep(PAUSE))?;
    Ok(Opened::Controller(socket))
}

/// What the core gets
enum Opened {
    Controller(HciSocket),
    Node(OwnedFd),
}

impl AsFd for Opened {
    fn as_fd(&self) -> BorrowedFd<'_> {
        match self {
            Opened::Controller(socket) => socket.as_fd(),
            Opened::Node(node) => node.as_fd(),
        }
    }
}

/// Opens the node and writes nothing to it: the core makes the controller
fn open_node(path: &str) -> Result<OwnedFd, Refusal> {
    let flags = OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY;
    rustix::fs::open(path, flags, Mode::empty()).map_err(|e| match e {
        // No node, or one whose module is not there
        Errno::NOENT | Errno::NODEV | Errno::NXIO => Refusal::Missing,
        e => refusal(e.into()),
    })
}

/// Off, then bound, until nobody was faster
fn take(
    mut bring_down: impl FnMut() -> Result<(), Error>,
    mut bind: impl FnMut() -> Result<(), Error>,
    mut pause: impl FnMut(),
) -> Result<(), Refusal> {
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            pause();
        }
        // Any other error: it is off already, or the bind tells
        if let Err(e @ (Error::Permission | Error::Missing)) = bring_down() {
            return Err(refusal(e));
        }
        match bind() {
            Ok(()) => return Ok(()),
            Err(Error::Busy) => {}
            Err(e) => return Err(refusal(e)),
        }
    }
    Err(Refusal::Busy)
}

fn refusal(e: Error) -> Refusal {
    match e {
        Error::Permission => Refusal::Permission,
        Error::Busy => Refusal::Busy,
        Error::Missing => Refusal::Missing,
        Error::Blocked => Refusal::Blocked,
        Error::Unsupported => Refusal::Unsupported,
        Error::Other(errno) => Refusal::Other(errno),
    }
}

fn give_up_privilege() -> Result<(), Refusal> {
    let none = CapabilitySet::empty();
    set_capabilities(None, CapabilitySets { effective: none, permitted: none, inheritable: none })
        .map_err(|e| Refusal::Other(e.raw_os_error()))
}

/// One message, never waited for: the core reads, or is gone
fn send(to: BorrowedFd<'_>, answer: Answer, socket: Option<BorrowedFd<'_>>) -> bool {
    let line = answer.line();
    let descriptors = socket.map(|s| [s]);
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if let Some(d) = &descriptors
        && !control.push(SendAncillaryMessage::ScmRights(d))
    {
        return false;
    }
    let flags = SendFlags::DONTWAIT | SendFlags::NOSIGNAL;
    sendmsg(to, &[IoSlice::new(line.as_bytes())], &mut control, flags) == Ok(line.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How it ends, and how often it brought down, bound and paused
    fn taken(downs: &[Result<(), Error>], binds: &[Result<(), Error>]) -> (Result<(), Refusal>, [usize; 3]) {
        let (mut d, mut b, mut p) = (0, 0, 0);
        let next = |n: &mut usize, of: &[Result<(), Error>]| {
            *n += 1;
            of[(*n - 1).min(of.len() - 1)]
        };
        let result = take(|| next(&mut d, downs), || next(&mut b, binds), || p += 1);
        (result, [d, b, p])
    }

    #[test]
    fn a_controller_turned_on_again_is_tried_again() {
        assert_eq!(taken(&[Ok(())], &[Ok(())]), (Ok(()), [1, 1, 0]));
        let busy = Err(Error::Busy);
        assert_eq!(taken(&[Ok(())], &[busy, busy, Ok(())]), (Ok(()), [3, 3, 2]));
        assert_eq!(taken(&[Ok(())], &[busy]), (Err(Refusal::Busy), [5, 5, 4]));
        // Held by another program: it cannot be turned off either
        assert_eq!(taken(&[busy], &[busy]), (Err(Refusal::Busy), [5, 5, 4]));
        // Off already, whatever the system calls that
        assert_eq!(taken(&[Err(Error::Other(114))], &[Ok(())]), (Ok(()), [1, 1, 0]));
    }

    #[test]
    fn a_node_that_does_not_open_is_told() {
        assert_eq!(open_node("/dev/bluecaster-no-such-node").err(), Some(Refusal::Missing));
        assert!(open_node("/dev/null").is_ok());
        // A folder is no node
        assert_eq!(open_node("/dev").err(), Some(Refusal::Other(Errno::ISDIR.raw_os_error())));
    }

    #[test]
    fn what_no_second_try_changes_is_told_at_once() {
        for (e, why) in [(Error::Permission, Refusal::Permission), (Error::Missing, Refusal::Missing)] {
            assert_eq!(taken(&[Err(e)], &[Ok(())]), (Err(why), [1, 0, 0]));
            assert_eq!(taken(&[Ok(())], &[Err(e)]), (Err(why), [1, 1, 0]));
        }
        assert_eq!(taken(&[Ok(())], &[Err(Error::Blocked)]), (Err(Refusal::Blocked), [1, 1, 0]));
        assert_eq!(taken(&[Ok(())], &[Err(Error::Other(22))]), (Err(Refusal::Other(22)), [1, 1, 0]));
    }
}
