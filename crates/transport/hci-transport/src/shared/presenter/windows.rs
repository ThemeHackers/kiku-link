//! Windows gets the virtual controller through usbip-win2: this process
//! serves it on a loopback port, and `usbip.exe attach` has Windows import it.
//! `usb_hid` hands its virtual keyboard and mouse over the same way.

use std::io::Read;
use std::net::TcpStream;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use win_sys::tcp_owner::{self, SYSTEM_PID};

use super::super::SharedRadioState;
use super::super::usbip::{self, BUSID};
use super::{Presenter, Session, Start};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// usbip.exe has this long to attach
const ATTACH_TIMEOUT: Duration = Duration::from_secs(15);

/// Windows, through usbip-win2's client and driver
pub(in crate::shared) struct UsbIpWin2;

impl Presenter for UsbIpWin2 {
    fn prepare(&self) -> Result<Start, String> {
        // Found first: without usbip-win2 nothing is served
        let exe = usbip_exe()?;
        let (listener, port) = usbip::listen(0)?;
        Ok(Box::new(move |s| {
            let Session { radio, addressed, stop, status } = s;
            let serving = stop.clone();
            let attaching = Arc::new(AtomicBool::new(false));
            let serve_attaching = attaching.clone();
            vec![
                thread::spawn(move || {
                    usbip::serve(listener, radio, serving, move |client| {
                        serve_attaching.load(Ordering::Acquire) && windows_imports(client)
                    })
                }),
                thread::spawn(move || {
                    if let Err(e) = attach(exe, port, || addressed.load(Ordering::Acquire), &stop, &attaching) {
                        tracing::warn!(target: "shared_radio", "{e}");
                        status.update(|s| {
                            s.state = SharedRadioState::Stopped;
                            s.error = Some(e);
                        });
                    }
                }),
            ]
        }))
    }
}

/// Who may import our devices: usbip-win2's driver, whose socket belongs
/// to System. usbip.exe only asks the driver to attach; it never connects
/// itself, so its PID is never the owner.
pub(crate) const IMPORTERS: &[u32] = &[SYSTEM_PID];

/// Whether a connection may import a device, by the process that owns its
/// client end: one of `allowed`. An owner not found (None) is refused.
pub(crate) fn may_import(owner: Option<u32>, allowed: &[u32]) -> bool {
    owner.is_some_and(|pid| allowed.contains(&pid))
}

/// The process that owns the client end of a connection our loopback
/// server accepted (None: unknown)
pub(crate) fn client_owner(s: &TcpStream) -> Option<u32> {
    tcp_owner::loopback_client_pid(s.local_addr().ok()?.port(), s.peer_addr().ok()?.port())
}

/// The device of a real adapter: Windows' driver alone
fn windows_imports(client: &TcpStream) -> bool {
    may_import(client_owner(client), IMPORTERS)
}

/// usbip-win2's client, in its default installation directory
pub(crate) fn usbip_exe() -> Result<PathBuf, String> {
    let base = win_sys::service_files::program_files_dir()
        .map_err(|_| "shared radio requires the signed usbip-win2 controller and USBip client".to_owned())?;
    let exe = base.join("USBip").join("usbip.exe");
    if exe.is_absolute() && !win_sys::service_files::is_reparse_point(&exe).unwrap_or(true) && exe.is_file() {
        Ok(exe)
    } else {
        Err("shared radio requires the signed usbip-win2 controller and USBip client".into())
    }
}

/// Once `ready` (the adapter's address is known: Windows reads it at once),
/// has usbip.exe attach the device for Windows
fn attach(
    exe: PathBuf,
    port: u16,
    ready: impl Fn() -> bool,
    stop: &AtomicBool,
    attaching: &AtomicBool,
) -> Result<(), String> {
    attach_bus(exe, port, BUSID, ready, stop, attaching)
}

/// Same as [`attach`], for another exported bus id
pub(crate) fn attach_bus(
    exe: PathBuf,
    port: u16,
    busid: &str,
    ready: impl Fn() -> bool,
    stop: &AtomicBool,
    attaching: &AtomicBool,
) -> Result<(), String> {
    while !ready() {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    struct ClearOnDrop<'a>(&'a AtomicBool);
    impl Drop for ClearOnDrop<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    attaching.store(true, Ordering::Release);
    let _guard = ClearOnDrop(attaching);
    let mut command = Command::new(exe);
    command.creation_flags(CREATE_NO_WINDOW);
    let mut child = command
        .args(["-t", &port.to_string(), "attach", "-r", "127.0.0.1", "-b", busid])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("USB/IP attach failed: {e}"))?;
    let deadline = Instant::now() + ATTACH_TIMEOUT;
    let code = loop {
        if let Some(code) = child.try_wait().map_err(|e| format!("USB/IP attach failed: {e}"))? {
            break code;
        }
        if stop.load(Ordering::Acquire) || Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return if stop.load(Ordering::Acquire) { Ok(()) } else { Err("USB/IP attach timed out".into()) };
        }
        thread::sleep(Duration::from_millis(50));
    };
    if code.success() {
        return Ok(());
    }
    let mut error = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut error);
    }
    Err(format!("USB/IP attach failed: {}", error.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_driver_may_import() {
        assert!(may_import(Some(SYSTEM_PID), IMPORTERS));
        assert!(!may_import(Some(std::process::id()), IMPORTERS));
        assert!(!may_import(Some(0), IMPORTERS));
        assert!(!may_import(None, IMPORTERS));
        assert!(may_import(Some(7), &[SYSTEM_PID, 7]));
        assert!(!may_import(Some(7), &[]));
    }

    #[test]
    fn a_program_of_this_pc_may_not_import() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        assert_eq!(client_owner(&server), Some(std::process::id()));
        assert!(!windows_imports(&server));
    }
}
