//! Saves the files of this crate on a thread of its own. A save waits for the
//! disk, for milliseconds as a rule and longer while other programs write.
//! The threads that pace audio cannot wait that long, and they hand their
//! files over here.
//!
//! The process has one such thread, whichever stack hands files over: two
//! would not keep the order of the files. The disk gets the changes in the
//! order they were made, so after a crash no file is ahead of one it relies
//! on. A file is only ever changed by one thread at a time, also when a
//! program without a [`Saver`] does it ([`write`], [`delete`]).
//!
//! While there is a [`Saver`], what waits for the disk is what this crate
//! reads ([`read`]), so nobody sees a file as it was before. Many changes
//! begin with a read of the same file. That can take as long as a write: a
//! virus scanner looks at a file that was just written, and a secret one is
//! decrypted. So what was read or written stays in memory, too, until the
//! file on the disk is another one or the stack stops. Without a [`Saver`]
//! every read is one of the disk, except of a file that still waits for it.
//!
//! A disk may hang. A stack that stops and a call of the user wait for it
//! only so long ([`STOP_LIMIT`], [`SAVE_LIMIT`]). The changes still wait for
//! the disk then, and the thread goes on with them. Until that is done
//! everybody, also the next stack, reads them and not the older files.
//! Queued changes survive only within the same process: when it exits while
//! the disk hangs, they are lost. Their count is in the log.
//!
//! A device is forgotten in the files of every adapter, and only one of them
//! is the running stack's. A stack that stops or starts waits for that, too
//! ([`Forgetting`]): the next one may be another adapter's, and would keep
//! the old key of a file it read too early.
//!
//! Another process may write a file so soon after this one that its time and
//! size stay the same. So the thread reads a file that is that new once more
//! a little later ([`READ_AGAIN`]).

use std::cell::Cell;
use std::collections::VecDeque;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant, SystemTime};

/// Writes a file, or logs why it cannot
pub(crate) type Write = fn(&Path, &[u8]) -> Result<(), ()>;

/// Reads a file from the disk
pub(crate) type Disk = fn(&Path) -> io::Result<Vec<u8>>;

/// A file's content; None: the file goes
type Content = Option<Arc<[u8]>>;

/// What happens to a file
#[derive(Clone)]
struct Step {
    /// In the order the changes were made ([`State::next_number`])
    number: u64,
    path: PathBuf,
    content: Content,
    /// The content's file until now, which goes once this one is written
    from: Option<PathBuf>,
}

impl Step {
    fn is_of(&self, path: &Path) -> bool {
        self.path == path || self.from.as_deref() == Some(path)
    }
}

/// When a file was written, and its size
type Version = (SystemTime, u64);

/// Two writes this close may give a file the same time (FAT counts in 2 s)
const SAME_TIME: Duration = Duration::from_secs(2);
/// When a file is read again that was that new
const READ_AGAIN: Duration = Duration::from_secs(5);

/// How long a stack that stops waits for the disk
pub const STOP_LIMIT: Duration = Duration::from_secs(3);
/// How long a call that changes a pairing for the user waits for the disk
pub const SAVE_LIMIT: Duration = Duration::from_secs(2);
/// How long the process waits for the disk when it ends by a crash
const CRASH_LIMIT: Duration = Duration::from_secs(1);

/// A file that was read
struct Known {
    path: PathBuf,
    disk: Disk,
    /// Another one after every change: what was read before it is not kept
    generation: u64,
    content: Option<(Version, Arc<[u8]>)>,
}

struct State {
    /// What waits for the disk, the oldest first
    changes: VecDeque<(Step, Write)>,
    /// What is being done, by the thread or a caller of [`write`]. Never two
    /// of the same file.
    writing: Vec<Step>,
    /// The newest change's
    number: u64,
    /// The files that are read under [`alone`]
    reading: Vec<PathBuf>,
    /// The thread runs
    started: bool,
    /// How many [`Forgetting`]s there are
    forgetting: usize,
    /// How many [`Saver`]s there are
    savers: usize,
    /// How many of them belong to a running stack. 0: nothing is kept.
    keepers: usize,
    known: Vec<Known>,
    generation: u64,
    read_again: Vec<(PathBuf, Instant)>,
}

impl State {
    /// The latest change of a file that is not done; None: there is none
    fn change_of(&self, path: &Path) -> Option<Content> {
        let step = self.changes.iter().rev().map(|c| &c.0).chain(&self.writing).find(|s| s.is_of(path))?;
        Some(step.content.clone().filter(|_| step.path == path))
    }

    /// Somebody writes the file, or reads it alone
    fn is_busy(&self, path: &Path) -> bool {
        self.writing.iter().any(|w| w.is_of(path)) || self.reading.iter().any(|r| r == path)
    }

    fn can_begin(&self, step: &Step) -> bool {
        !self.is_busy(&step.path) && !step.from.as_deref().is_some_and(|f| self.is_busy(f))
    }

    fn next_number(&mut self) -> u64 {
        self.number += 1;
        self.number
    }

    /// How many changes up to this one are not on the disk
    fn waiting(&self, number: u64) -> usize {
        self.changes.iter().map(|c| &c.0).chain(&self.writing).filter(|s| s.number <= number).count()
    }

    fn next_generation(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    fn known(&mut self, path: &Path, disk: Disk) -> &mut Known {
        let i = self.known.iter().position(|k| k.path == path).unwrap_or_else(|| {
            let generation = self.next_generation();
            self.known.push(Known { path: path.to_path_buf(), disk, generation, content: None });
            self.known.len() - 1
        });
        &mut self.known[i]
    }

    /// This is on the disk now; None: it is not known what is
    fn changed(&mut self, path: &Path, content: Option<(Version, Arc<[u8]>)>) {
        let generation = self.next_generation();
        let Some(k) = self.known.iter_mut().find(|k| k.path == path) else { return };
        k.generation = generation;
        self.keep(path, generation, content);
    }

    /// Unless the file was changed after that `generation`
    fn keep(&mut self, path: &Path, generation: u64, content: Option<(Version, Arc<[u8]>)>) {
        let Some(k) = self.known.iter_mut().find(|k| k.path == path && k.generation == generation) else { return };
        self.read_again.retain(|r| r.0 != path);
        if content.as_ref().is_some_and(|(version, _)| !is_settled(version)) {
            self.read_again.push((path.to_path_buf(), Instant::now() + READ_AGAIN));
            SHARED.moved.notify_all();
        }
        k.content = content;
    }

    fn clear(&mut self) {
        self.known.clear();
        self.read_again.clear();
    }
}

struct Shared {
    state: Mutex<State>,
    moved: Condvar,
}

static SHARED: Shared = Shared {
    state: Mutex::new(State {
        changes: VecDeque::new(),
        writing: Vec::new(),
        number: 0,
        reading: Vec::new(),
        started: false,
        forgetting: 0,
        savers: 0,
        keepers: 0,
        known: Vec::new(),
        generation: 0,
        read_again: Vec::new(),
    }),
    moved: Condvar::new(),
};

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait_while(&self, busy: impl Fn(&State) -> bool) -> MutexGuard<'_, State> {
        self.moved.wait_while(self.lock(), |s| busy(s)).unwrap_or_else(|e| e.into_inner())
    }
}

/// A device is being forgotten in files that the running stack does not hold.
/// Dropped before anything waits for the disk, and never held by a stack that
/// stops: that waits for it.
#[must_use]
pub struct Forgetting(());

impl Forgetting {
    pub fn begin() -> Forgetting {
        SHARED.lock().forgetting += 1;
        Forgetting(())
    }
}

impl Drop for Forgetting {
    fn drop(&mut self) {
        SHARED.lock().forgetting -= 1;
        SHARED.moved.notify_all();
    }
}

fn wait_for_the_forgotten(limit: Duration) {
    let s = SHARED.moved.wait_timeout_while(SHARED.lock(), limit, |s| s.forgetting > 0);
    let left = s.unwrap_or_else(|e| e.into_inner()).0.forgetting;
    if left > 0 {
        tracing::error!("pairing files: {left} forget request(s) still running, the disk is slow");
    }
}

/// The right to hand files over: the thread runs. Everything handed over is
/// on the disk once this is dropped, unless the disk took too long.
pub struct Saver {
    /// The files stay in memory for this one ([`State::keepers`])
    keeps: AtomicBool,
    /// How long the last one waits, once
    waits: Mutex<Option<Duration>>,
}

impl Saver {
    /// For a stack that starts, before it reads its files
    pub fn start() -> io::Result<Saver> {
        wait_for_the_forgotten(SAVE_LIMIT);
        let mut s = SHARED.lock();
        if !s.started {
            std::thread::Builder::new().name("pairing-saver".into()).spawn(run)?;
            s.started = true;
        }
        s.savers += 1;
        s.keepers += 1;
        Ok(Saver { keeps: AtomicBool::new(true), waits: Mutex::new(Some(STOP_LIMIT)) })
    }

    /// For a caller without one: if there is any, or a stopped stack left
    /// changes behind, the disk is waited for when this is dropped
    /// ([`SAVE_LIMIT`] at most), and not under the caller's locks
    pub(crate) fn running() -> Option<Arc<Saver>> {
        let mut s = SHARED.lock();
        (s.savers > 0 || (s.started && s.waiting(u64::MAX) > 0)).then(|| {
            s.savers += 1;
            Arc::new(Saver { keeps: AtomicBool::new(false), waits: Mutex::new(Some(SAVE_LIMIT)) })
        })
    }

    /// Waits until everything handed over so far is on the disk, until
    /// `deadline` at most. Not for a thread that paces audio.
    pub fn wait_until(&self, deadline: Instant) {
        settle_or_log(deadline.saturating_duration_since(Instant::now()));
    }

    /// Waits for the devices that are being forgotten and then for the disk,
    /// [`STOP_LIMIT`] at most and only the first time, and nothing of the files
    /// is kept in memory for this one any more: the stack stops
    pub fn finish(&self) {
        let limit = self.waits.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(limit) = limit {
            let until = Instant::now() + limit;
            if self.keeps.load(Ordering::Relaxed) {
                wait_for_the_forgotten(limit);
            }
            self.wait_until(until);
        }
        let mut s = SHARED.lock();
        if self.keeps.swap(false, Ordering::Relaxed) {
            s.keepers -= 1;
            if s.keepers == 0 {
                s.clear();
            }
        }
    }

    /// Never waits for the disk
    fn hand_over(&self, path: &Path, content: Content, from: Option<&Path>, write: Write) {
        let mut s = SHARED.lock();
        match s.changes.back_mut() {
            // Only the newest change: another file's may rely on an older
            // one. It keeps its number: somebody may wait for that.
            Some((last, w)) if last.path == path && last.from.is_none() && from.is_none() => {
                (last.content, *w) = (content, write);
            }
            _ => {
                let number = s.next_number();
                let step = Step { number, path: path.to_path_buf(), content, from: from.map(Path::to_path_buf) };
                s.changes.push_back((step, write));
            }
        }
        SHARED.moved.notify_all();
    }

    /// The file `from` gets the name `to` and the content `data`, which is
    /// its own. If that cannot be written, `from` stays.
    pub(crate) fn rename(&self, from: &Path, to: &Path, data: Vec<u8>, write: Write) {
        self.hand_over(to, Some(data.into()), Some(from), write);
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.finish();
        SHARED.lock().savers -= 1;
    }
}

/// A step that is being done. It ends with this, also if a write panics.
struct Doing {
    step: Step,
    /// The disk has it now
    done: bool,
}

impl Doing {
    fn begin(s: &mut State, step: Step) -> Doing {
        s.writing.push(step.clone());
        Doing { step, done: false }
    }
}

impl Drop for Doing {
    fn drop(&mut self) {
        let Step { path, content, from, .. } = &self.step;
        let on_disk = content.clone().filter(|_| self.done).and_then(|data| Some((version(path)?, data)));
        let mut s = SHARED.lock();
        s.changed(path, on_disk);
        if let Some(from) = from {
            s.changed(from, None);
        }
        s.writing.retain(|w| w.path != *path);
        SHARED.moved.notify_all();
    }
}

thread_local! {
    /// This is the thread that saves
    static SAVES: Cell<bool> = const { Cell::new(false) };
}

fn run() {
    SAVES.set(true);
    loop {
        let (mut doing, write) = next();
        let Step { path, content, from, .. } = &doing.step;
        let done = catch_unwind(AssertUnwindSafe(|| match content {
            Some(data) => {
                let done = write(path, data).is_ok();
                if let Some(from) = from.as_ref().filter(|_| done) {
                    let _ = std::fs::remove_file(from);
                }
                done
            }
            None => match std::fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    tracing::warn!("pairing files: one cannot be removed ({})", e.kind());
                    false
                }
                _ => true,
            },
        }));
        doing.done = done.unwrap_or_else(|_| {
            tracing::error!("pairing files: the write of one failed inside the program");
            false
        });
    }
}

/// Waits for the next change. Reads files again meanwhile.
fn next() -> (Doing, Write) {
    let mut s = SHARED.lock();
    loop {
        if s.changes.front().is_some_and(|c| s.can_begin(&c.0))
            && let Some((step, write)) = s.changes.pop_front()
        {
            return (Doing::begin(&mut s, step), write);
        }
        let now = Instant::now();
        // The oldest is the first
        let due = s.read_again.first().map(|r| r.1.saturating_duration_since(now));
        s = match due {
            Some(Duration::ZERO) => {
                let (path, _) = s.read_again.remove(0);
                let known = s.known.iter().find(|k| k.path == path).map(|k| (k.disk, k.generation));
                drop(s);
                if let Some((disk, generation)) = known {
                    let _ = catch_unwind(|| read_disk(&path, disk, generation));
                }
                SHARED.lock()
            }
            Some(due) => SHARED.moved.wait_timeout(s, due).unwrap_or_else(|e| e.into_inner()).0,
            None => SHARED.moved.wait(s).unwrap_or_else(|e| e.into_inner()),
        };
    }
}

/// Waits until every change made before this call is on the disk, however
/// long that takes: before the files are listed, or read without this crate
pub fn settle() {
    let s = SHARED.lock();
    let number = s.number;
    drop(SHARED.moved.wait_while(s, |s| s.waiting(number) > 0).unwrap_or_else(|e| e.into_inner()));
}

/// [`settle`], but not for longer than this. How many of the changes still
/// wait for the disk then.
pub fn settle_within(limit: Duration) -> usize {
    let s = SHARED.lock();
    let number = s.number;
    let waited = SHARED.moved.wait_timeout_while(s, limit, |s| s.waiting(number) > 0);
    waited.unwrap_or_else(|e| e.into_inner()).0.waiting(number)
}

fn settle_or_log(limit: Duration) {
    let left = settle_within(limit);
    if left > 0 {
        tracing::error!("pairing files: the disk is busy, {left} change(s) are not saved yet");
    }
}

/// Waits for the disk before the process ends by a crash, for a short time
/// that begins with the first call: another thread that crashes meanwhile
/// waits for the rest of it, and does not end the process too early. False:
/// not everything was written in that time.
///
/// It may be called by the thread that crashed, whatever that held: nothing
/// here allocates, logs or waits for a lock.
pub fn settle_in_a_crash() -> bool {
    /// In milliseconds since 1970; 0: not yet
    static BEGAN: AtomicU64 = AtomicU64::new(0);
    settle_without_a_lock(rest_of(CRASH_LIMIT, &BEGAN, SystemTime::now()))
}

/// What is left of `limit` since the first call. A clock set back gives the
/// whole limit again, never more.
fn rest_of(limit: Duration, began: &AtomicU64, now: SystemTime) -> Duration {
    let now = now.duration_since(SystemTime::UNIX_EPOCH).map_or(1, |d| d.as_millis() as u64);
    let began = began.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed).unwrap_or_else(|b| b);
    let began = if began == 0 { now } else { began };
    limit.saturating_sub(Duration::from_millis(now.saturating_sub(began)))
}

fn settle_without_a_lock(limit: Duration) -> bool {
    // It is this thread that would write
    if SAVES.try_with(Cell::get).unwrap_or(true) {
        return false;
    }
    let began = Instant::now();
    loop {
        let done = match SHARED.state.try_lock() {
            Ok(s) => s.waiting(u64::MAX) == 0,
            Err(TryLockError::Poisoned(s)) => s.into_inner().waiting(u64::MAX) == 0,
            Err(TryLockError::WouldBlock) => false,
        };
        if done || began.elapsed() >= limit {
            return done;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The files that get a content and wait for the disk: they may not be in
/// their folder yet
pub(crate) fn not_written_yet() -> Vec<PathBuf> {
    let s = SHARED.lock();
    s.changes.iter().map(|c| &c.0).chain(&s.writing).filter(|s| s.content.is_some()).map(|s| s.path.clone()).collect()
}

/// Begins a change on the caller's thread, after the ones that wait for the
/// disk or are being made
fn begin(path: &Path, content: Content) -> Doing {
    let mut s = SHARED.wait_while(|s| s.change_of(path).is_some() || s.is_busy(path));
    let number = s.next_number();
    Doing::begin(&mut s, Step { number, path: path.to_path_buf(), content, from: None })
}

/// Here and now
pub(crate) fn write<E>(path: &Path, data: &[u8], write: impl FnOnce(&Path, &[u8]) -> Result<(), E>) -> Result<(), E> {
    let mut doing = begin(path, Some(data.into()));
    write(path, data).inspect(|()| doing.done = true)
}

/// Removes the file, here and now
pub fn delete(path: &Path) -> io::Result<()> {
    let _doing = begin(path, None);
    std::fs::remove_file(path)
}

/// Through the thread, or without one here and now
pub(crate) fn save(saver: Option<&Arc<Saver>>, path: &Path, data: Vec<u8>, by: Write) {
    match saver {
        Some(saver) => {
            saver.hand_over(path, Some(data.into()), None, by);
        }
        None => drop(write(path, &data, by)),
    }
}

/// Removes the file through the thread, after the changes so far
pub(crate) fn delete_later(saver: &Saver, path: &Path) {
    saver.hand_over(path, None, None, |_, _| Ok(()));
}

/// Writes a file that is not secret: a temporary one that gets its name, so
/// that no end of the process leaves half of it
pub(crate) fn replace(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = temporary(path);
    std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// The temporary file of [`replace`]
pub(crate) fn temporary(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    name.into()
}

/// What waits for the disk; None: nothing of this file
fn waiting(path: &Path) -> Option<Content> {
    SHARED.lock().change_of(path)
}

fn version(path: &Path) -> Option<Version> {
    let file = std::fs::metadata(path).ok()?;
    Some((file.modified().ok()?, file.len()))
}

/// A write from now on gives the file another time
fn is_settled(version: &Version) -> bool {
    let now = SystemTime::now();
    now.duration_since(version.0).unwrap_or_else(|e| e.duration()) > SAME_TIME
}

/// The file's latest content: what waits for the disk, what is known of the
/// file, or else what `disk` reads
pub(crate) fn read(path: &Path, disk: Disk) -> io::Result<Vec<u8>> {
    let mut before = None;
    loop {
        let version = version(path);
        let mut s = SHARED.lock();
        if let Some(content) = s.change_of(path) {
            return content.map(|data| data.to_vec()).ok_or_else(|| io::ErrorKind::NotFound.into());
        }
        if s.keepers == 0 {
            break;
        }
        let known = s.known(path, disk);
        match &known.content {
            Some((v, data)) if Some(*v) == version => return Ok(data.to_vec()),
            // Written since its version was asked for
            _ if before != Some(known.generation) => before = Some(known.generation),
            _ => {
                known.content = None;
                let generation = known.generation;
                drop(s);
                return read_disk(path, disk, generation);
            }
        }
    }
    disk(path)
}

/// Reads the file, and keeps it unless it was changed after `generation`
fn read_disk(path: &Path, disk: Disk, generation: u64) -> io::Result<Vec<u8>> {
    let before = version(path);
    let data = disk(path);
    // The read may have encrypted an old file
    let after = version(path).filter(|v| before == Some(*v) || !is_settled(v));
    let content = data.as_ref().ok().and_then(|data| Some((after?, data.as_slice().into())));
    SHARED.lock().keep(path, generation, content);
    data
}

/// Reads the file while nobody writes it: `read` may write it itself, but
/// not through this crate, which would wait for itself. What waits for the
/// disk is written after it.
pub fn alone<R>(path: &Path, read: impl FnOnce() -> R) -> R {
    struct Reading<'a>(&'a Path);
    impl Drop for Reading<'_> {
        fn drop(&mut self) {
            SHARED.lock().reading.retain(|r| r != self.0);
            SHARED.moved.notify_all();
        }
    }
    SHARED.wait_while(|s| s.is_busy(path)).reading.push(path.to_path_buf());
    let _reading = Reading(path);
    read()
}

pub(crate) fn exists(path: &Path) -> bool {
    waiting(path).map_or_else(|| path.exists(), |content| content.is_some())
}

/// For the tests of the stores
#[cfg(test)]
pub(crate) mod busy_disk {
    use std::sync::mpsc::{Receiver, Sender, channel};

    use super::*;

    const WAIT: Duration = Duration::from_secs(10);

    type Ends = (Sender<()>, Receiver<()>);
    static ENDS: Mutex<Option<Ends>> = Mutex::new(None);
    /// One test at a time
    static TURN: Mutex<()> = Mutex::new(());

    /// The disk takes nothing until this is dropped
    pub struct BusyDisk {
        go: Option<Sender<()>>,
        _turn: MutexGuard<'static, ()>,
    }

    impl BusyDisk {
        pub fn new(saver: &Arc<Saver>) -> BusyDisk {
            let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
            let (begun, begins) = channel();
            let (go, may_go) = channel();
            *ENDS.lock().unwrap() = Some((begun, may_go));
            save(Some(saver), Path::new("busy disk"), Vec::new(), |_, _| {
                let ends = ENDS.lock().unwrap().take();
                if let Some((begun, may_go)) = ends {
                    let _ = begun.send(());
                    let _ = may_go.recv();
                }
                Ok(())
            });
            begins.recv_timeout(WAIT).unwrap();
            BusyDisk { go: Some(go), _turn: turn }
        }
    }

    impl Drop for BusyDisk {
        fn drop(&mut self) {
            self.go = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::busy_disk::BusyDisk;
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("bluecaster-{name}-{}", std::process::id()))
    }

    fn to_disk(path: &Path, data: &[u8]) -> Result<(), ()> {
        std::fs::write(path, data).map_err(|_| ())
    }

    fn started() -> Arc<Saver> {
        Arc::new(Saver::start().unwrap())
    }

    /// The file has this time of writing from now on
    fn dated(file: &Path, time: SystemTime) {
        File::options().write(true).open(file).unwrap().set_modified(time).unwrap();
    }

    #[test]
    fn a_file_stays_in_memory_until_it_changes() {
        static READS: AtomicU32 = AtomicU32::new(0);
        let (file, _saver) = (temp("known"), started());
        let get = || {
            let read = read(&file, |path| {
                READS.fetch_add(1, Ordering::Relaxed);
                std::fs::read(path)
            });
            (read.ok(), READS.swap(0, Ordering::Relaxed))
        };
        let of = |data: &[u8]| Some(data.to_vec());
        let before = SystemTime::now() - Duration::from_secs(60);
        assert_eq!(get(), (None, 1));
        std::fs::write(&file, [1]).unwrap();
        assert_eq!((get(), get()), ((of(&[1]), 1), (of(&[1]), 0)));
        dated(&file, before);
        assert_eq!((get(), get()), ((of(&[1]), 1), (of(&[1]), 0)));
        // By another process, with another size or time
        std::fs::write(&file, [2, 3]).unwrap();
        dated(&file, before);
        assert_eq!((get(), get()), ((of(&[2, 3]), 1), (of(&[2, 3]), 0)));
        dated(&file, before + Duration::from_secs(1));
        assert_eq!((get(), get()), ((of(&[2, 3]), 1), (of(&[2, 3]), 0)));
        // Here, with neither
        write(&file, &[4, 5], |path, data| {
            to_disk(path, data)?;
            dated(path, before + Duration::from_secs(1));
            Ok::<(), ()>(())
        })
        .unwrap();
        assert_eq!(get(), (of(&[4, 5]), 0));
        // Not what a write had that failed
        write(&file, &[6, 7], |_, _| Err(())).unwrap_err();
        assert_eq!((get(), get()), ((of(&[4, 5]), 1), (of(&[4, 5]), 0)));
        // Gone, and nothing of it is left in memory
        std::fs::remove_file(&file).unwrap();
        assert_eq!(get(), (None, 1));
        assert!(SHARED.lock().known.iter().all(|k| k.path != file || k.content.is_none()));
    }

    /// Two writes with the same size and time, one of them during a read
    #[test]
    fn a_read_that_a_change_overtook_is_not_kept() {
        let (file, _saver) = (temp("overtaken"), started());
        fn old_time(file: &Path) {
            dated(file, SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000));
        }
        std::fs::write(&file, [1]).unwrap();
        old_time(&file);
        let overtaken = read(&file, |path| {
            let data = std::fs::read(path);
            write(path, &[2], |path, data| {
                to_disk(path, data)?;
                old_time(path);
                Ok::<(), ()>(())
            })
            .unwrap();
            data
        });
        assert_eq!(overtaken.unwrap(), [1]);
        assert_eq!(read(&file, |path| std::fs::read(path)).unwrap(), [2]);
        let _ = std::fs::remove_file(&file);
    }

    /// Another process's write that no time and size shows
    #[test]
    fn a_new_file_is_read_again_a_little_later() {
        let (file, saver) = (temp("again"), started());
        let get = || read(&file, |path| std::fs::read(path)).ok();
        assert_eq!(get(), None);
        save(Some(&saver), &file, vec![1], to_disk);
        settle();
        let time = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::fs::write(&file, [2]).unwrap();
        dated(&file, time);
        let until = Instant::now() + 4 * READ_AGAIN;
        while get() != Some(vec![2]) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(get(), Some(vec![2]));
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_program_that_must_end_waits_for_the_disk_only_so_long() {
        let (file, saver) = (temp("within"), started());
        let busy = BusyDisk::new(&saver);
        save(Some(&saver), &file, vec![1], to_disk);
        // The one the disk is busy with, and this one
        assert!(settle_within(Duration::from_millis(20)) >= 2);
        assert!(!settle_without_a_lock(Duration::from_millis(20)));
        drop(busy);
        assert_eq!(settle_within(Duration::from_secs(10)), 0);
        assert!(settle_without_a_lock(Duration::from_secs(10)));
        assert_eq!(std::fs::read(&file).unwrap(), [1]);
        let _ = std::fs::remove_file(&file);
    }

    /// The thread that crashed may hold the lock, or be the one that saves
    #[test]
    fn a_crash_waits_for_no_lock_and_not_for_itself() {
        static BY_THE_THREAD: Mutex<Option<bool>> = Mutex::new(None);
        let (file, saver) = (temp("crash"), started());
        let locked = SHARED.lock();
        let began = Instant::now();
        assert!(!settle_without_a_lock(Duration::from_millis(50)));
        assert!(began.elapsed() < Duration::from_secs(5));
        drop(locked);
        save(Some(&saver), &file, vec![1], |_, _| {
            *BY_THE_THREAD.lock().unwrap() = Some(settle_without_a_lock(Duration::from_secs(3600)));
            Ok(())
        });
        assert_eq!(settle_within(Duration::from_secs(10)), 0);
        assert_eq!(*BY_THE_THREAD.lock().unwrap(), Some(false));
    }

    /// A stack that stops, and the next one that starts, but no other saver
    #[test]
    fn a_stack_waits_for_a_device_that_is_being_forgotten() {
        let stops = started();
        let other = Saver::running().unwrap();
        let forgetting = Forgetting::begin();
        std::thread::scope(|s| {
            let stops = s.spawn(|| stops.finish());
            let starts = s.spawn(started);
            other.finish();
            std::thread::sleep(Duration::from_millis(200));
            assert!(!stops.is_finished() && !starts.is_finished());
            drop(forgetting);
            stops.join().unwrap();
            starts.join().unwrap();
        });
        // Not for longer than its limit
        let _forgetting = Forgetting::begin();
        let stops = {
            let mut s = SHARED.lock();
            s.savers += 1;
            s.keepers += 1;
            Saver { keeps: AtomicBool::new(true), waits: Mutex::new(Some(Duration::from_millis(20))) }
        };
        let began = Instant::now();
        drop(stops);
        assert!(began.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_second_crash_waits_for_the_rest_of_the_time() {
        let (began, limit) = (AtomicU64::new(0), Duration::from_secs(1));
        let at = |ms| SystemTime::UNIX_EPOCH + Duration::from_millis(ms);
        let rest = |ms| rest_of(limit, &began, at(ms)).as_millis();
        assert_eq!([rest(5000), rest(5300), rest(6000), rest(9000), rest(4000)], [1000, 700, 0, 0, 1000]);
    }

    /// Changes that go on being made hold nobody up
    #[test]
    fn whoever_waits_gets_the_changes_so_far_and_no_later_ones() {
        static LATER: Mutex<()> = Mutex::new(());
        let ([first, later], saver) = (["so-far", "later"].map(temp), started());
        let held = LATER.lock().unwrap();
        let busy = BusyDisk::new(&saver);
        save(Some(&saver), &first, vec![1], to_disk);
        std::thread::scope(|s| {
            let waits = s.spawn(|| settle_within(Duration::from_secs(10)));
            std::thread::sleep(Duration::from_millis(100));
            save(Some(&saver), &later, vec![2], |_, _| {
                drop(LATER.lock());
                Ok(())
            });
            drop(busy);
            assert_eq!(waits.join().unwrap(), 0);
        });
        assert_eq!(std::fs::read(&first).unwrap(), [1]);
        assert!(settle_within(Duration::ZERO) > 0);
        drop(held);
        settle();
        let _ = std::fs::remove_file(&first);
    }

    /// The stack gave up on the disk. The next one reads what still waits.
    #[test]
    fn a_change_the_stack_did_not_wait_for_is_not_lost() {
        let (file, saver) = (temp("gave-up"), started());
        std::fs::write(&file, [1]).unwrap();
        let busy = BusyDisk::new(&saver);
        save(Some(&saver), &file, vec![2], to_disk);
        *saver.waits.lock().unwrap() = Some(Duration::from_millis(20));
        drop(saver);
        assert_eq!(std::fs::read(&file).unwrap(), [1]);
        assert_eq!(read(&file, |path| std::fs::read(path)).unwrap(), [2]);
        assert_eq!(not_written_yet().iter().filter(|p| **p == file).count(), 1);
        drop(busy);
        settle();
        assert_eq!(std::fs::read(&file).unwrap(), [2]);
        let _ = std::fs::remove_file(&file);
    }

    static WRITTEN: Mutex<Vec<(PathBuf, Vec<u8>)>> = Mutex::new(Vec::new());

    fn note(path: &Path, data: &[u8]) -> Result<(), ()> {
        WRITTEN.lock().unwrap().push((path.into(), data.into()));
        Ok(())
    }

    #[test]
    fn a_slow_disk_holds_nobody_up_and_gets_the_changes_in_order() {
        let saver = started();
        let [a, b, c] = ["a", "b", "c"].map(Path::new);
        let put = |path, data| save(Some(&saver), path, vec![data], note);
        let latest = |path| read(path, |_| Ok(vec![0])).ok();
        let busy = BusyDisk::new(&saver);
        put(a, 1);
        put(b, 2);
        // b may rely on the first one of a
        put(a, 3);
        put(a, 4);
        saver.rename(b, c, vec![5], note);
        assert!(WRITTEN.lock().unwrap().is_empty());
        // Readers get what waits
        assert_eq!((latest(a), latest(b), latest(c)), (Some(vec![4]), None, Some(vec![5])));
        assert!(exists(a) && !exists(b));
        drop(busy);
        settle();
        let file = |path: &Path, data: u8| (path.to_path_buf(), vec![data]);
        assert_eq!(*WRITTEN.lock().unwrap(), [file(a, 1), file(b, 2), file(a, 4), file(c, 5)]);
    }

    #[test]
    fn a_file_keeps_its_name_if_the_new_one_cannot_be_written() {
        let ([old, new], saver) = (["kept-name", "new-name"].map(temp), started());
        std::fs::write(&old, [1]).unwrap();
        let get = |path| read(path, |path| std::fs::read(path)).ok();
        let busy = BusyDisk::new(&saver);
        saver.rename(&old, &new, vec![1], |_, _| Err(()));
        assert_eq!((get(&old), get(&new)), (None, Some(vec![1])));
        drop(busy);
        settle();
        assert_eq!((get(&old), get(&new)), (Some(vec![1]), None));
        saver.rename(&old, &new, vec![1], to_disk);
        settle();
        assert_eq!((get(&old), get(&new)), (None, Some(vec![1])));
        let _ = std::fs::remove_file(&new);
    }

    /// Whoever waits for the disk would wait forever
    #[test]
    fn a_write_that_panics_ends_too() {
        let (file, saver) = (temp("panics"), started());
        save(Some(&saver), &file, vec![1], |_, _| panic!("on purpose"));
        settle();
        assert!(catch_unwind(|| write(&file, &[1], |_, _| -> Result<(), ()> { panic!("on purpose") })).is_err());
        save(Some(&saver), &file, vec![2], to_disk);
        settle();
        assert_eq!(std::fs::read(&file).unwrap(), [2]);
        delete(&file).unwrap();
    }

    /// A caller without a saver writes a file while the thread gets a newer
    /// content of it: the newer one is on the disk in the end
    #[test]
    fn a_direct_write_and_the_thread_never_write_a_file_at_once() {
        static WRITERS: AtomicU32 = AtomicU32::new(0);
        fn alone(path: &Path, data: &[u8]) -> Result<(), ()> {
            assert_eq!(WRITERS.fetch_add(1, Ordering::SeqCst), 0);
            let done = to_disk(path, data);
            std::thread::sleep(Duration::from_millis(1));
            WRITERS.fetch_sub(1, Ordering::SeqCst);
            done
        }
        let (file, saver) = (temp("at-once"), started());
        for round in 0..50 {
            write(&file, &[round, 0], |path, data| {
                save(Some(&saver), path, vec![round, 1], alone);
                alone(path, data)
            })
            .unwrap();
            assert_eq!(read(&file, |path| std::fs::read(path)).unwrap(), [round, 1]);
            write(&file, &[round, 2], alone).unwrap();
            settle();
            assert_eq!(std::fs::read(&file).unwrap(), [round, 2]);
        }
        assert_eq!(WRITERS.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_file(&file);
    }
}
