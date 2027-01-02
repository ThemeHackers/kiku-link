//! Takes the user to a window on Wayland, with the token of the program or the
//! desktop where the user asked for it (the xdg-activation protocol).
//!
//! The window is its toolkit's, which uses a token only for the first window
//! of a process. This speaks to the compositor on the toolkit's connection,
//! through a queue of its own: the toolkit's events stay the toolkit's.
//!
//! Also asks before the toolkit starts whether the compositor has what the
//! toolkit needs ([`usable`]).
//!
//! Tested with a compositor of the tests' own. Not yet tried on a real one.

use std::ffi::OsString;
use std::fmt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

/// Why the compositor was not asked
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotAsked {
    /// The window is not one of Wayland's
    NotWayland,
    /// The compositor does not have the protocol
    NoProtocol,
    /// The connection failed
    Connection,
}

impl fmt::Display for NotAsked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            NotAsked::NotWayland => "not a Wayland window",
            NotAsked::NoProtocol => "the desktop does not support it",
            NotAsked::Connection => "the connection to the desktop failed",
        })
    }
}

impl std::error::Error for NotAsked {}

/// The state of the queue: nothing that arrives there matters
struct Nothing;

impl Dispatch<WlRegistry, GlobalListContents> for Nothing {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Nothing: ignore XdgActivationV1);

/// Asks the compositor to activate `window` with `token`. The compositor does
/// not say whether it did: a token that is too old does nothing.
///
/// Waits for one answer of the compositor's. Call it on the window's thread.
pub fn activate(window: &(impl HasWindowHandle + HasDisplayHandle), token: &str) -> Result<(), NotAsked> {
    let (Ok(surface), Ok(display)) = (window.window_handle(), window.display_handle()) else {
        return Err(NotAsked::NotWayland);
    };
    let (RawWindowHandle::Wayland(raw_surface), RawDisplayHandle::Wayland(raw_display)) =
        (surface.as_raw(), display.as_raw())
    else {
        return Err(NotAsked::NotWayland);
    };
    // SAFETY: by the contract of raw-window-handle the pointer is a wl_display
    // that stays valid while `display` is borrowed, which outlives all that is
    // made from the backend here. The backend does not close it.
    let backend = unsafe { Backend::from_foreign_display(raw_display.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    let (globals, queue) = registry_queue_init::<Nothing>(&connection).map_err(|_| NotAsked::Connection)?;
    let activation: XdgActivationV1 = globals.bind(&queue.handle(), 1..=1, ()).map_err(|_| NotAsked::NoProtocol)?;
    // SAFETY: by the same contract the pointer is a wl_surface of that
    // display, valid while `surface` is borrowed.
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), raw_surface.surface.as_ptr().cast()) };
    let to = id.ok().and_then(|id| WlSurface::from_id(&connection, id).ok()).ok_or(NotAsked::NotWayland)?;
    activation.activate(token.to_owned(), &to);
    activation.destroy();
    connection.flush().map_err(|_| NotAsked::Connection)
}

/// The oldest wl_seat the toolkit takes
const SEAT_VERSION: u32 = 5;

/// Whether the window can open on the compositor of the session (`display`:
/// `WAYLAND_DISPLAY`): it answers and has a seat, a keyboard and pointer. The
/// toolkit panics without either. True when another program handed over its
/// connection (`WAYLAND_SOCKET`): only one can use that.
pub fn usable(display: &Path) -> bool {
    if std::env::var_os("WAYLAND_SOCKET").is_some() {
        return true;
    }
    let socket = socket_path(display, std::env::var_os("XDG_RUNTIME_DIR"));
    socket.and_then(|path| UnixStream::connect(path).ok()).is_some_and(has_seat)
}

/// The compositor's socket: `display` is its path, or its name in the
/// session's folder
fn socket_path(display: &Path, runtime_dir: Option<OsString>) -> Option<PathBuf> {
    if display.is_absolute() {
        return Some(display.to_owned());
    }
    runtime_dir.filter(|dir| !dir.is_empty()).map(|dir| Path::new(&dir).join(display))
}

fn has_seat(compositor: UnixStream) -> bool {
    let Ok(connection) = Connection::from_socket(compositor) else { return false };
    let Ok((globals, _queue)) = registry_queue_init::<Nothing>(&connection) else { return false };
    globals.contents().with_list(|list| {
        let mut seats = list.iter().filter(|g| g.interface == WlSeat::interface().name).peekable();
        seats.peek().is_some() && seats.all(|g| g.version >= SEAT_VERSION)
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;
    use std::ptr::NonNull;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use raw_window_handle::{
        DisplayHandle, HandleError, WaylandDisplayHandle, WaylandWindowHandle, WindowHandle, XlibDisplayHandle,
        XlibWindowHandle,
    };
    use wayland_client::protocol::wl_compositor::WlCompositor;
    use wayland_protocols::xdg::activation::v1::server as activation;
    use wayland_server::protocol::{wl_compositor, wl_region, wl_seat, wl_surface};
    use wayland_server::{Client, DataInit, Display, DisplayHandle as Server, GlobalDispatch, New, Resource};

    use super::*;

    const SOON: Duration = Duration::from_secs(5);

    /// A compositor that has surfaces and tells who asked to be activated
    struct Compositor(Sender<(String, u32)>);

    macro_rules! global {
        ($global:ty) => {
            impl GlobalDispatch<$global, ()> for Compositor {
                fn bind(
                    _: &mut Self,
                    _: &Server,
                    _: &Client,
                    new: New<$global>,
                    _: &(),
                    init: &mut DataInit<'_, Self>,
                ) {
                    init.init(new, ());
                }
            }
        };
    }
    global!(wl_compositor::WlCompositor);
    global!(activation::xdg_activation_v1::XdgActivationV1);
    global!(wl_seat::WlSeat);

    macro_rules! requests {
        ($object:ty, |$its:ident, $request:ident, $init:ident| $does:expr) => {
            impl wayland_server::Dispatch<$object, ()> for Compositor {
                fn request(
                    $its: &mut Self,
                    _: &Client,
                    _: &$object,
                    $request: <$object as Resource>::Request,
                    _: &(),
                    _: &Server,
                    $init: &mut DataInit<'_, Self>,
                ) {
                    $does
                }
            }
        };
    }
    requests!(wl_compositor::WlCompositor, |_its, request, init| match request {
        wl_compositor::Request::CreateSurface { id } => {
            init.init(id, ());
        }
        wl_compositor::Request::CreateRegion { id } => {
            init.init(id, ());
        }
        _ => {}
    });
    requests!(wl_surface::WlSurface, |_its, _request, _init| ());
    requests!(wl_region::WlRegion, |_its, _request, _init| ());
    requests!(wl_seat::WlSeat, |_its, _request, _init| ());
    requests!(activation::xdg_activation_v1::XdgActivationV1, |its, request, init| match request {
        activation::xdg_activation_v1::Request::Activate { token, surface } => {
            its.0.send((token, surface.id().protocol_id())).unwrap();
        }
        activation::xdg_activation_v1::Request::GetActivationToken { id } => {
            init.init(id, ());
        }
        _ => {}
    });
    requests!(activation::xdg_activation_token_v1::XdgActivationTokenV1, |_its, _request, _init| ());

    /// The compositor on a thread, and a window as a toolkit has it
    struct Desktop {
        window: WlSurface,
        connection: Connection,
        activated: Receiver<(String, u32)>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    struct Toolkit;
    delegate_noop!(Toolkit: WlCompositor);
    delegate_noop!(Toolkit: ignore WlSurface);
    impl Dispatch<WlRegistry, GlobalListContents> for Toolkit {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Desktop {
        /// None: this computer has no libwayland
        fn start(with_activation: bool) -> Option<Desktop> {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let (tx, activated) = channel();
            let stop = Arc::new(AtomicBool::new(false));
            let stops = stop.clone();
            let thread = std::thread::spawn(move || {
                let mut display = Display::<Compositor>::new().unwrap();
                let mut server = display.handle();
                server.create_global::<Compositor, wl_compositor::WlCompositor, ()>(4, ());
                if with_activation {
                    server.create_global::<Compositor, activation::xdg_activation_v1::XdgActivationV1, ()>(1, ());
                }
                server.insert_client(theirs, Arc::new(())).unwrap();
                let mut compositor = Compositor(tx);
                while !stops.load(Ordering::Acquire) {
                    display.dispatch_clients(&mut compositor).unwrap();
                    display.flush_clients().unwrap();
                    std::thread::sleep(Duration::from_millis(2));
                }
            });
            let started = Connection::from_socket(ours).ok().map(|connection| {
                let (globals, queue) = registry_queue_init::<Toolkit>(&connection).unwrap();
                let compositor: WlCompositor = globals.bind(&queue.handle(), 1..=4, ()).unwrap();
                // Not the first: another number than the compositor's others
                let _other = compositor.create_surface(&queue.handle(), ());
                (compositor.create_surface(&queue.handle(), ()), connection)
            });
            let Some((window, connection)) = started else {
                eprintln!("skipped: no libwayland here");
                stop.store(true, Ordering::Release);
                thread.join().unwrap();
                return None;
            };
            Some(Desktop { window, connection, activated, stop, thread: Some(thread) })
        }
    }

    impl Drop for Desktop {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            let _ = self.thread.take().unwrap().join();
        }
    }

    impl HasWindowHandle for Desktop {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let surface = NonNull::new(self.window.id().as_ptr().cast::<c_void>()).unwrap();
            // SAFETY: the surface is there as long as `self`
            Ok(unsafe { WindowHandle::borrow_raw(WaylandWindowHandle::new(surface).into()) })
        }
    }

    impl HasDisplayHandle for Desktop {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            let display = NonNull::new(self.connection.backend().display_ptr().cast::<c_void>()).unwrap();
            // SAFETY: the connection is there as long as `self`
            Ok(unsafe { DisplayHandle::borrow_raw(WaylandDisplayHandle::new(display).into()) })
        }
    }

    #[test]
    fn the_window_is_activated_with_the_token() {
        let Some(desktop) = Desktop::start(true) else { return };
        let window = desktop.window.id().protocol_id();
        for token in ["first", "second"] {
            assert_eq!(activate(&desktop, token), Ok(()));
            assert_eq!(desktop.activated.recv_timeout(SOON), Ok((token.to_owned(), window)));
        }
        // The toolkit's connection still works
        assert!(registry_queue_init::<Toolkit>(&desktop.connection).is_ok());
        assert!(desktop.connection.protocol_error().is_none());
    }

    #[test]
    fn a_desktop_without_the_protocol_is_not_asked() {
        let Some(desktop) = Desktop::start(false) else { return };
        assert_eq!(activate(&desktop, "token"), Err(NotAsked::NoProtocol));
        assert!(desktop.connection.protocol_error().is_none());
    }

    /// [`has_seat`] of a compositor with a seat of this version; None: it has
    /// none
    fn seat(version: Option<u32>) -> bool {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (tx, _rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stops = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut display = Display::<Compositor>::new().unwrap();
            let mut server = display.handle();
            server.create_global::<Compositor, wl_compositor::WlCompositor, ()>(4, ());
            if let Some(version) = version {
                server.create_global::<Compositor, wl_seat::WlSeat, ()>(version, ());
            }
            server.insert_client(theirs, Arc::new(())).unwrap();
            let mut compositor = Compositor(tx);
            while !stops.load(Ordering::Acquire) {
                display.dispatch_clients(&mut compositor).unwrap();
                display.flush_clients().unwrap();
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        let found = has_seat(ours);
        stop.store(true, Ordering::Release);
        thread.join().unwrap();
        found
    }

    #[test]
    fn a_compositor_needs_a_seat_the_toolkit_takes() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        if Connection::from_socket(ours).is_err() {
            eprintln!("skipped: no libwayland here");
            return;
        }
        assert!(seat(Some(SEAT_VERSION)));
        assert!(!seat(Some(SEAT_VERSION - 1)));
        assert!(!seat(None));
        // One that hangs up
        let (ours, theirs) = UnixStream::pair().unwrap();
        drop(theirs);
        assert!(!has_seat(ours));
    }

    #[test]
    fn the_socket_is_a_path_or_a_name_in_the_sessions_folder() {
        let path = |display: &str, dir: Option<&str>| socket_path(Path::new(display), dir.map(OsString::from));
        assert_eq!(path("wayland-0", Some("/run/user/1000")), Some("/run/user/1000/wayland-0".into()));
        assert_eq!(path("/tmp/wl", None), Some("/tmp/wl".into()));
        assert_eq!(path("wayland-0", None), None);
        assert_eq!(path("wayland-0", Some("")), None);
    }

    #[test]
    fn a_window_of_x11_is_left_alone() {
        struct X11;
        impl HasWindowHandle for X11 {
            fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
                // SAFETY: a number, which nothing here uses
                Ok(unsafe { WindowHandle::borrow_raw(XlibWindowHandle::new(1).into()) })
            }
        }
        impl HasDisplayHandle for X11 {
            fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
                // SAFETY: names no display
                Ok(unsafe { DisplayHandle::borrow_raw(XlibDisplayHandle::new(None, 0).into()) })
            }
        }
        assert_eq!(activate(&X11, "token"), Err(NotAsked::NotWayland));
    }
}
