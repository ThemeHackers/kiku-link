//! Parameters on their way from the control side to a stage that runs.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, TryLockError};

/// What a stage has seen of a [`ParamCell`] before it looked at it
pub const UNSEEN: u64 = u64::MAX;

/// The parameters in force, shared by the control side (which sets them)
/// and the thread that runs the stage (which takes them over between two
/// blocks). Share it in an `Arc`.
#[derive(Debug, Default)]
pub struct ParamCell<P> {
    version: AtomicU64,
    params: Mutex<P>,
}

impl<P: Copy + PartialEq> ParamCell<P> {
    pub const fn new(params: P) -> ParamCell<P> {
        ParamCell { version: AtomicU64::new(0), params: Mutex::new(params) }
    }

    /// Control side: new parameters, taken over from the stage's next block
    pub fn set(&self, params: P) {
        let mut p = self.params.lock().unwrap_or_else(|e| e.into_inner());
        if *p != params {
            *p = params;
            self.version.fetch_add(1, Ordering::Release);
        }
    }

    /// Control side: the parameters in force
    pub fn get(&self) -> P {
        *self.params.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Audio path: the parameters if they changed since `seen` (at first
    /// [`UNSEEN`]), which it brings up to date. Never waits: None while the
    /// control side is writing them, and the next block takes them.
    pub fn changed(&self, seen: &mut u64) -> Option<P> {
        let version = self.version.load(Ordering::Acquire);
        if version == *seen {
            return None;
        }
        let params = match self.params.try_lock() {
            Ok(p) => *p,
            Err(TryLockError::Poisoned(e)) => *e.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        *seen = version;
        Some(params)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_taken_once_and_never_waited_for() {
        let cell = ParamCell::new(1);
        let mut seen = UNSEEN;
        assert_eq!((cell.changed(&mut seen), cell.changed(&mut seen)), (Some(1), None));
        // The same again is no change
        cell.set(1);
        assert_eq!(cell.changed(&mut seen), None);
        cell.set(2);
        {
            // The control side holds them: left for the next block
            let _writing = cell.params.lock().unwrap();
            assert_eq!(cell.changed(&mut seen), None);
        }
        assert_eq!((cell.changed(&mut seen), cell.get()), (Some(2), 2));
    }
}
