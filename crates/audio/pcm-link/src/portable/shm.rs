//! The memory and the event of a link outside Windows, with the functions of
//! `win_sys::shm`. Memory shared with another process needs system calls
//! this crate may not make itself and is still to come, so everything that
//! takes a name is refused; inside one process plain atomics do.

use std::io::{Error, ErrorKind, Result};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

fn unsupported() -> Error {
    Error::new(ErrorKind::Unsupported, "shared memory: not supported on this system yet")
}

/// The header words and the byte area of a ring
#[derive(Debug)]
pub(crate) struct SharedMemory {
    words: [AtomicU64; Self::HEADER / 8],
    /// Atomic bytes, as both ends hold a shared reference. Relaxed is
    /// enough: the ring's positions order the copies
    data: Box<[AtomicU8]>,
}

impl SharedMemory {
    /// Bytes at the start that are 64-bit atomic words
    pub const HEADER: usize = 512;

    pub fn create(_name: &str, _len: usize) -> Result<SharedMemory> {
        Err(unsupported())
    }

    pub fn open(_name: &str) -> Result<SharedMemory> {
        Err(unsupported())
    }

    pub fn from_handle_value(_value: u64) -> Result<SharedMemory> {
        Err(unsupported())
    }

    /// `len` zeroed bytes, the header included
    pub fn in_process(len: usize) -> SharedMemory {
        assert!(len > Self::HEADER, "memory too small");
        SharedMemory {
            words: std::array::from_fn(|_| AtomicU64::new(0)),
            data: (Self::HEADER..len).map(|_| AtomicU8::new(0)).collect(),
        }
    }

    /// The header's 64-bit word `index`
    pub fn word(&self, index: usize) -> &AtomicU64 {
        &self.words[index]
    }

    /// Bytes after the header
    pub fn data_len(&self) -> usize {
        self.data.len()
    }

    /// Copies `data` to data offset `offset`. Panics if it does not fit.
    pub fn write(&self, offset: usize, data: &[u8]) {
        for (to, from) in self.data[offset..offset + data.len()].iter().zip(data) {
            to.store(*from, Ordering::Relaxed);
        }
    }

    /// Copies data offset `offset` into `out`. Panics if it does not fit.
    pub fn read(&self, offset: usize, out: &mut [u8]) {
        let len = out.len();
        for (to, from) in out.iter_mut().zip(&self.data[offset..offset + len]) {
            *to = from.load(Ordering::Relaxed);
        }
    }
}

/// An auto-reset event: a wait that sees it set clears it
#[derive(Debug)]
pub(crate) struct Event {
    set: Mutex<bool>,
    changed: Condvar,
}

impl Event {
    pub fn create(_name: &str) -> Result<Event> {
        Err(unsupported())
    }

    pub fn open(_name: &str) -> Result<Event> {
        Err(unsupported())
    }

    pub fn from_handle_value(_value: u64) -> Result<Event> {
        Err(unsupported())
    }

    pub fn in_process() -> Event {
        Event { set: Mutex::new(false), changed: Condvar::new() }
    }

    pub fn set(&self) {
        *self.set.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.changed.notify_one();
    }

    /// Waits up to `timeout_ms` for the event; true if it was set
    pub fn wait(&self, timeout_ms: u32) -> bool {
        let set = self.set.lock().unwrap_or_else(|e| e.into_inner());
        let timeout = Duration::from_millis(u64::from(timeout_ms));
        let (mut set, _) =
            self.changed.wait_timeout_while(set, timeout, |set| !*set).unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *set)
    }
}
