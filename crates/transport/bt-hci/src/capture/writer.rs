//! The thread that writes a capture's file.
//!
//! A disk can hold up a single write for hundreds of milliseconds, and the
//! records come from the thread that runs the Bluetooth links: it only
//! queues them. What does not fit into the queue is left out of the file,
//! which says so.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use super::{LOG_TARGET, record};

/// Bytes that may wait for the disk: a minute of the fastest stream (LDAC
/// at 990 kbps)
const QUEUE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default)]
struct Queue {
    records: VecDeque<Vec<u8>>,
    /// Bytes in `records`
    waiting: usize,
    /// Records left out since the queue was full. Once some are, all are
    /// until half of it is free: one gap in the file, not many small ones
    missed: u64,
    /// ... which the thread still has to log
    unlogged: u64,
    /// How many records were ever queued, and how many of them the thread is
    /// done with
    queued: u64,
    done: u64,
    closed: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    limit: usize,
    /// There are records, or no more will come
    filled: Condvar,
    /// `done` has changed
    advanced: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Queue {
    fn add(&mut self, record: Vec<u8>) {
        self.waiting += record.len();
        self.queued += 1;
        self.records.push_back(record);
    }

    /// Says in the file how many records are missing before `next`, whose time
    /// the note has
    fn mark_missed(&mut self, next: &[u8]) {
        let missed = std::mem::take(&mut self.missed);
        if missed > 0 {
            let note = format!("BlueCaster: packets missing here: {missed} (the disk was too slow)");
            let time = next.get(4..).and_then(|r| r.first_chunk()).copied().unwrap_or_default();
            self.add(record(time, 0xFC, note.as_bytes()));
            self.unlogged += missed;
        }
    }
}

/// An open capture file. Dropped, it is written to its end.
pub(super) struct Writer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    /// `written`: counts the bytes that are in the file
    pub fn start(file: impl Write + Send + 'static, written: Arc<AtomicU64>) -> std::io::Result<Writer> {
        Writer::with_limit(file, written, QUEUE_BYTES)
    }

    fn with_limit(file: impl Write + Send + 'static, written: Arc<AtomicU64>, limit: usize) -> std::io::Result<Writer> {
        let shared =
            Arc::new(Shared { queue: Mutex::default(), limit, filled: Condvar::new(), advanced: Condvar::new() });
        let its = shared.clone();
        let thread = std::thread::Builder::new().name("hci-capture".into()).spawn(move || run(&its, file, &written))?;
        Ok(Writer { shared, thread: Some(thread) })
    }

    /// Queues a record; never waits for the disk
    pub fn push(&self, record: Vec<u8>) {
        let mut q = self.shared.lock();
        let room = if q.missed > 0 { self.shared.limit / 2 } else { self.shared.limit };
        if q.waiting + record.len() > room {
            q.missed += 1;
            return;
        }
        q.mark_missed(&record);
        q.add(record);
        self.shared.filled.notify_one();
    }

    /// The last record, whatever waits already
    pub fn push_last(&self, record: Vec<u8>) {
        let mut q = self.shared.lock();
        q.mark_missed(&record);
        q.add(record);
        self.shared.filled.notify_one();
    }

    /// Waits until everything queued so far is in the file. Not for the
    /// thread the records come from.
    pub fn flusher(&self) -> impl FnOnce() + use<> {
        let shared = self.shared.clone();
        let last = shared.lock().queued;
        move || {
            let q = shared.lock();
            let _q = shared.advanced.wait_while(q, |q| q.done < last).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.filled.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(shared: &Shared, mut file: impl Write, written: &AtomicU64) {
    loop {
        let (record, missed) = {
            let q = shared.lock();
            let mut q =
                shared.filled.wait_while(q, |q| q.records.is_empty() && !q.closed).unwrap_or_else(|e| e.into_inner());
            let Some(record) = q.records.pop_front() else { break };
            (record, std::mem::take(&mut q.unlogged))
        };
        if missed > 0 {
            tracing::warn!(target: LOG_TARGET, "HCI capture: packets left out, the disk was too slow: {missed}");
        }
        // One write each: the file does not end inside a record for long
        if file.write_all(&record).is_ok() {
            written.fetch_add(record.len() as u64, Ordering::Relaxed);
        }
        let mut q = shared.lock();
        q.waiting -= record.len();
        q.done += 1;
        shared.advanced.notify_all();
    }
    let _ = file.flush();
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    use super::*;

    /// A disk that writes a record when it is told to
    struct Disk {
        go: Receiver<()>,
        started: Sender<()>,
        file: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for Disk {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            let _ = self.started.send(());
            // Nobody holds it up any more
            let _ = self.go.recv();
            self.file.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct Test {
        writer: Writer,
        go: Sender<()>,
        started: Receiver<()>,
        file: Arc<Mutex<Vec<u8>>>,
        written: Arc<AtomicU64>,
    }

    /// Room for this many records of [`numbered`]
    fn with_room(records: usize) -> Test {
        let (go, wait) = channel();
        let (starts, started) = channel();
        let file = Arc::new(Mutex::new(Vec::new()));
        let written = Arc::new(AtomicU64::new(0));
        let disk = Disk { go: wait, started: starts, file: file.clone() };
        let writer = Writer::with_limit(disk, written.clone(), records * numbered(0).len()).unwrap();
        Test { writer, go, started, file, written }
    }

    fn numbered(n: u8) -> Vec<u8> {
        record([n; 8], 0x01, &[n])
    }

    /// The payloads of the records in a file
    fn payloads(mut data: &[u8]) -> Vec<Vec<u8>> {
        let mut found = Vec::new();
        while let Some((length, rest)) = data.split_first_chunk::<4>() {
            let (record, rest) = rest.split_at(u32::from_be_bytes(*length) as usize);
            found.push(record[9..].to_vec());
            data = rest;
        }
        found
    }

    #[test]
    fn a_blocked_disk_holds_nobody_up_and_the_order_stays() {
        let Test { writer, go, file, written, .. } = with_room(100);
        for n in 0..50 {
            writer.push(numbered(n));
        }
        assert_eq!((file.lock().unwrap().len(), written.load(Ordering::Relaxed)), (0, 0));
        drop(go);
        // Closing writes what waits
        drop(writer);
        let file = file.lock().unwrap();
        assert_eq!(payloads(&file), (0..50).map(|n| vec![n]).collect::<Vec<_>>());
        assert_eq!(written.load(Ordering::Relaxed), file.len() as u64);
    }

    #[test]
    fn a_full_queue_leaves_one_gap_that_says_how_much_is_missing() {
        let Test { writer, go, started, file, written } = with_room(4);
        // 0 is being written and still counts; 1 to 3 wait, 4 to 9 do not fit
        writer.push(numbered(0));
        started.recv().unwrap();
        for n in 1..10 {
            writer.push(numbered(n));
        }
        // One is written: still not half free
        go.send(()).unwrap();
        started.recv().unwrap();
        writer.push(numbered(10));
        // Two more: 3 is under way
        for _ in 0..2 {
            go.send(()).unwrap();
            started.recv().unwrap();
        }
        writer.push(numbered(11));
        writer.push_last(numbered(12));
        drop(go);
        drop(writer);
        let file = file.lock().unwrap();
        let found = payloads(&file);
        let note = b"BlueCaster: packets missing here: 7 (the disk was too slow)".to_vec();
        assert_eq!(found, [vec![0], vec![1], vec![2], vec![3], note, vec![11], vec![12]]);
        assert_eq!(written.load(Ordering::Relaxed), file.len() as u64);
    }

    #[test]
    fn what_is_missing_at_the_end_is_said_too() {
        let Test { writer, go, started, file, .. } = with_room(1);
        writer.push(numbered(0));
        started.recv().unwrap();
        writer.push(numbered(1));
        writer.push_last(numbered(2));
        drop(go);
        drop(writer);
        let found = payloads(&file.lock().unwrap());
        assert!(found[1].starts_with(b"BlueCaster: packets missing here: 1 "), "{found:?}");
        assert_eq!((found.len(), &found[2]), (3, &vec![2]));
    }

    #[test]
    fn a_flush_waits_for_the_disk() {
        let Test { writer, go, started, file, .. } = with_room(10);
        writer.flusher()();
        writer.push(numbered(0));
        started.recv().unwrap();
        let flush = writer.flusher();
        // What comes after it does not count
        writer.push(numbered(1));
        let (done, flushed) = channel();
        std::thread::spawn(move || {
            flush();
            done.send(()).unwrap();
        });
        assert!(flushed.recv_timeout(Duration::from_millis(50)).is_err());
        go.send(()).unwrap();
        flushed.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(payloads(&file.lock().unwrap()), [[0]]);
        // The disk is not held up any more
        drop(go);
    }
}
