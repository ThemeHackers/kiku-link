//! The IPC's transport on every system but Windows: a Unix domain socket
//! with the same frames as the Named Pipe on Windows.
//!
//! Only the user the core runs as gets in. The socket is in a folder that
//! only this user can enter (0700), its own mode is 0600, and [`accept`]
//! refuses a client that runs as another user.
//!
//! The file stays behind when a core is killed. [`bind`] therefore connects
//! first: a core that answers keeps its socket, and a file nobody answers on
//! is replaced.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener as StdUnixListener;
use std::path::{Path, PathBuf};

use tokio::net::{UnixListener, UnixStream};

/// The longest path a socket address holds, in bytes (`sun_path` without the
/// zero that ends it): 104 on macOS and the BSDs, 108 on Linux
const MAX_PATH: usize = if cfg!(target_os = "linux") { 107 } else { 103 };

/// The socket of the core with the data folder `data_dir` and the instance
/// `suffix` ([`crate::instance_suffix`]).
///
/// Linux: `$XDG_RUNTIME_DIR/bluecaster/core<suffix>.sock`. macOS, and Linux
/// without that variable: `<data_dir>/run/core<suffix>.sock`.
pub fn path(data_dir: &Path, suffix: &str) -> PathBuf {
    path_in(std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from), data_dir, suffix)
}

/// [`path`] of a core whose XDG_RUNTIME_DIR is `runtime`. It counts only when
/// it is an absolute path, by the XDG rules, and never on macOS.
pub fn path_in(runtime: Option<PathBuf>, data_dir: &Path, suffix: &str) -> PathBuf {
    let folder = match runtime.filter(|d| d.is_absolute() && !cfg!(target_os = "macos")) {
        Some(d) => d.join("bluecaster"),
        None => data_dir.join("run"),
    };
    folder.join(format!("core{suffix}.sock"))
}

/// The file of a socket this process listens on; dropping it removes the
/// file. Drop it before the listener: a socket that answers is never taken
/// over, so the file is then still this one's.
#[derive(Debug)]
pub struct SocketFile {
    path: PathBuf,
    /// The user this process runs as, who owns the file
    owner: u32,
}

impl SocketFile {
    /// The user whose clients [`accept`] lets in
    pub fn owner(&self) -> u32 {
        self.owner
    }
}

impl Drop for SocketFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Listens at `path`, whose folder is made when it is missing. AddrInUse
/// when a core answers there already.
pub fn bind(path: &Path) -> io::Result<(StdUnixListener, SocketFile)> {
    fits(path)?;
    let folder = path.parent().ok_or(ErrorKind::InvalidInput)?;
    DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    // Also a folder that was there. It fails for another user's folder.
    fs::set_permissions(folder, Permissions::from_mode(0o700))?;
    // Two cores that start together do not both replace a file left behind
    let _turn = turn(&path.with_extension("lock"))?;
    remove_stale(path)?;
    let listener = StdUnixListener::bind(path)?;
    let file = SocketFile { path: path.to_owned(), owner: fs::symlink_metadata(path)?.uid() };
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok((listener, file))
}

/// Waits for the lock file `path`; closing it gives the lock back
fn turn(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(path)?;
    file.lock()?;
    Ok(file)
}

/// Removes a socket nobody listens on any more
fn remove_stale(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        // Not ours to delete
        Ok(m) if !m.file_type().is_socket() => return Err(ErrorKind::AlreadyExists.into()),
        Ok(_) => {}
    }
    match std::os::unix::net::UnixStream::connect(path) {
        Ok(_) => Err(ErrorKind::AddrInUse.into()),
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => fs::remove_file(path),
        // Its core removed it a moment ago
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// The next client of the user `owner` ([`SocketFile::owner`]); others are
/// disconnected
pub async fn accept(listener: &UnixListener, owner: u32) -> io::Result<UnixStream> {
    loop {
        let (stream, _) = listener.accept().await?;
        // An error: the client is gone already
        if stream.peer_cred().is_ok_and(|peer| peer.uid() == owner) {
            return Ok(stream);
        }
    }
}

/// Connects to the core that listens at `path`. NotFound or
/// ConnectionRefused when none does.
pub async fn connect(path: &Path) -> io::Result<UnixStream> {
    fits(path)?;
    UnixStream::connect(path).await
}

/// A path that is too long as an error that says so (without the path,
/// which names the user)
fn fits(path: &Path) -> io::Result<()> {
    let length = path.as_os_str().len();
    if length <= MAX_PATH {
        return Ok(());
    }
    Err(io::Error::new(
        ErrorKind::InvalidInput,
        format!(
            "the path of the settings folder is too long ({length} bytes with the file name, at most {MAX_PATH}). \
             Use a settings folder with a shorter path or a shorter instance name"
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClientMessage, PROTOCOL_VERSION, read_frame, write_frame};

    /// A new folder, removed at the end of the test. In /tmp: macOS' own
    /// temporary folder has a long path.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = PathBuf::from(format!("/tmp/bc-ipc-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir(&dir).unwrap();
            Folder(dir)
        }

        fn socket(&self) -> PathBuf {
            path_in(None, &self.0, "-test")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().mode() & 0o777
    }

    #[test]
    fn each_instance_has_its_own_path() {
        let data = Path::new("/data");
        assert_eq!(path_in(None, data, ""), Path::new("/data/run/core.sock"));
        assert_eq!(path_in(None, data, "-emu"), Path::new("/data/run/core-emu.sock"));
        let runtime = if cfg!(target_os = "macos") { "/data/run" } else { "/run/user/1/bluecaster" };
        assert_eq!(path_in(Some("/run/user/1".into()), data, "-emu"), Path::new(runtime).join("core-emu.sock"));
        assert_eq!(path_in(Some("run".into()), data, ""), Path::new("/data/run/core.sock"));
        assert_eq!(path_in(Some("".into()), data, ""), Path::new("/data/run/core.sock"));
    }

    #[test]
    fn only_the_user_gets_in() {
        let dir = Folder::new("modes");
        let path = dir.socket();
        // A folder that was there with other rights
        let run = path.parent().unwrap();
        fs::create_dir(run).unwrap();
        fs::set_permissions(run, Permissions::from_mode(0o755)).unwrap();
        let (_listener, file) = bind(&path).unwrap();
        assert_eq!((mode(run), mode(&path)), (0o700, 0o600));
        assert_eq!(file.owner(), fs::metadata(&dir.0).unwrap().uid());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_client_of_the_user_is_let_in_and_another_is_not() {
        let dir = Folder::new("frames");
        let (listener, file) = bind(&dir.socket()).unwrap();
        let listener = UnixListener::from_std(listener).unwrap();
        let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: "test".into() };
        let mut client = connect(&dir.socket()).await.unwrap();
        write_frame(&mut client, &hello).await.unwrap();
        let mut served = accept(&listener, file.owner()).await.unwrap();
        assert_eq!(read_frame::<_, ClientMessage>(&mut served).await.unwrap(), Some(hello));

        // The same client, to a server that expects another user
        let mut stranger = connect(&dir.socket()).await.unwrap();
        let other = file.owner().wrapping_add(1);
        let waited = std::time::Duration::from_millis(200);
        assert!(tokio::time::timeout(waited, accept(&listener, other)).await.is_err());
        assert_eq!(read_frame::<_, ClientMessage>(&mut stranger).await.unwrap(), None);
    }

    #[test]
    fn a_live_socket_stays_and_a_stale_one_is_replaced() {
        let dir = Folder::new("stale");
        let path = dir.socket();
        let (listener, file) = bind(&path).unwrap();
        assert_eq!(bind(&path).unwrap_err().kind(), ErrorKind::AddrInUse);
        assert!(path.exists());
        // Killed: the listener is gone, the file is not
        drop(listener);
        std::mem::forget(file);
        assert!(path.exists());
        let (_listener, file) = bind(&path).unwrap();
        std::os::unix::net::UnixStream::connect(&path).unwrap();
        drop(file);
        assert!(!path.exists());
    }

    #[test]
    fn another_file_is_not_deleted() {
        let dir = Folder::new("file");
        let path = dir.socket();
        fs::create_dir(path.parent().unwrap()).unwrap();
        fs::write(&path, "x").unwrap();
        assert_eq!(bind(&path).unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"x");
    }

    #[test]
    fn a_path_that_is_too_long_is_refused_with_its_length() {
        let path = path_in(None, Path::new(&format!("/tmp/{}", "x".repeat(200))), "");
        let e = bind(&path).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        assert!(e.to_string().contains(&format!("{} bytes", path.as_os_str().len())), "{e}");
        assert!(!path.parent().unwrap().exists());
    }
}
