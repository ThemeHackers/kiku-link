//! The user's cores on Windows: a new one is told by its mutex and reached
//! over its pipe. A 2.0.x core (A2DPWB) has its own mutex and serves only
//! the old pipe name.

use std::time::{Duration, Instant};

use ipc::Method;
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};

use super::{Cores, REQUEST_TIMEOUT, ask};

/// All pipe instances busy: try again shortly
const ERROR_PIPE_BUSY: i32 = 231;

/// One of `cores` runs for this user
pub(crate) fn core_running(cores: Cores) -> bool {
    use win_sys::single_instance::is_held;
    is_held(&ipc::core_mutex_name()) || (cores == Cores::AndOld && old_core_running())
}

/// A 2.0.x core runs (or a new one holding its mutex, see resident.rs)
fn old_core_running() -> bool {
    win_sys::single_instance::is_held(&ipc::old_core_mutex_name())
}

/// Connects to one of `cores`, the new one first
pub(crate) async fn connect(cores: Cores) -> std::io::Result<NamedPipeClient> {
    let sid = win_sys::pipe::current_user_sid().map_err(|e| std::io::Error::other(format!("user SID: {e}")))?;
    let mut names = vec![ipc::pipe_name(&sid)];
    if cores == Cores::AndOld {
        names.push(ipc::old_pipe_name(&sid));
    }
    open_first(&names).await
}

/// Opens the first of `names` that exists
async fn open_first(names: &[String]) -> std::io::Result<NamedPipeClient> {
    let mut last = std::io::Error::from(std::io::ErrorKind::NotFound);
    for name in names {
        loop {
            match ClientOptions::new().open(name) {
                Ok(p) => return Ok(p),
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                // Not served under this name: the next one
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    last = e;
                    break;
                }
                Err(e) => return Err(e),
            }
        }
    }
    Err(last)
}

/// Replaces a 2.0.x core that still runs (its mutex is held): asks it to
/// exit over the old pipe name, as `--quit` does, and waits up to `wait`
/// for its mutex to go. True if no old core runs any more.
pub(crate) fn stop_old_core(wait: Duration) -> bool {
    if !old_core_running() {
        return true;
    }
    let names = match win_sys::pipe::current_user_sid() {
        Ok(sid) => [ipc::old_pipe_name(&sid)],
        Err(e) => {
            tracing::warn!("2.0.x core: user SID: {e}");
            return false;
        }
    };
    tracing::info!("a 2.0.x core runs: asking it to exit over {}", names[0]);
    let quit = async { ask(open_first(&names).await?, "bluecaster-quit", Method::AppQuit).await };
    let asked = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt.block_on(async { tokio::time::timeout(REQUEST_TIMEOUT, quit).await }),
        Err(e) => Ok(Err(std::io::Error::other(e))),
    };
    match asked {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => tracing::warn!("2.0.x core: app.quit: {e}"),
        Err(_) => tracing::warn!("2.0.x core: no answer to app.quit"),
    }
    let start = Instant::now();
    while old_core_running() {
        if start.elapsed() >= wait {
            tracing::warn!("the 2.0.x core still runs after {wait:?}: it may hold the Bluetooth adapter");
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    tracing::info!("the 2.0.x core has exited after {} ms", start.elapsed().as_millis());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The new name first, then the old one (a 2.0.x core serves only that)
    #[test]
    fn falls_back_to_the_old_pipe_name() {
        let pid = std::process::id();
        let new = format!(r"\\.\pipe\bluecaster-test-quit-{pid}");
        let old = format!(r"\\.\pipe\a2dpwb-test-quit-{pid}");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let names = [new.clone(), old.clone()];
            let e = open_first(&names).await.unwrap_err();
            assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
            let _old_server = win_sys::pipe::create_server(&old, true).unwrap();
            open_first(&names).await.unwrap();
            let _new_server = win_sys::pipe::create_server(&new, true).unwrap();
            open_first(&names).await.unwrap();
        });
    }
}
