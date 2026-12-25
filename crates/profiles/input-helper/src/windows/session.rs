//! Starting the helper in the session at the console
//! (win_sys::session_launch)

use std::io;
use std::path::Path;

use crate::client::{HelperProcess, Launcher};

/// Why [`SessionLauncher::session`] may name none, for the log
pub const NO_SESSION: &str = "nobody at the console";

impl HelperProcess for win_sys::session_launch::Child {
    fn pid(&self) -> u32 {
        win_sys::session_launch::Child::pid(self)
    }

    fn exited(&self) -> bool {
        !matches!(self.try_wait(), Ok(None))
    }

    fn kill(&self) {
        let _ = win_sys::session_launch::Child::kill(self);
    }
}

/// The real one: win_sys::session_launch with [`Identity::System`]. In a
/// service, the console session; as an ordinary process, its own session
/// (the helper is then a plain child running as this user).
///
/// [`Identity::System`]: win_sys::session_launch::Identity::System
pub struct SessionLauncher;

impl Launcher for SessionLauncher {
    fn session(&self) -> Option<u32> {
        if win_sys::session_launch::in_service_session() {
            win_sys::session_launch::active_session()
        } else {
            win_sys::session_launch::own_session()
        }
    }

    fn launch(&self, exe: &Path, args: Vec<String>, session: u32) -> io::Result<Box<dyn HelperProcess>> {
        let l = win_sys::session_launch::Launch {
            exe: exe.to_path_buf(),
            args,
            session,
            identity: win_sys::session_launch::Identity::System,
        };
        Ok(Box::new(win_sys::session_launch::launch(&l)?))
    }
}
