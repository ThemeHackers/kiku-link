//! Adapters whose chip did not answer at the last start of the stack.
//! Windows sees nothing wrong with one, so its card would offer no repair
//! (issue #1162). Kept for this run of the core.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

/// What the adapter's card tells of a chip that does not answer
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Silent {
    /// The message key of the failed start
    pub message: &'static str,
    /// Its USB port was reset since it last answered: that did not help
    pub reset: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct State {
    /// The last start's message; None: no start failed since the reset or
    /// the replug
    message: Option<&'static str>,
    reset: bool,
}

/// By instance ID, in capitals
#[derive(Default)]
struct Adapters(BTreeMap<String, State>);

impl Adapters {
    fn did_not_answer(&mut self, id: &str, message: &'static str) {
        self.0.entry(id.to_ascii_uppercase()).or_default().message = Some(message);
    }

    fn answered(&mut self, id: &str) {
        self.0.remove(&id.to_ascii_uppercase());
    }

    fn was_reset(&mut self, id: &str) {
        self.0.insert(id.to_ascii_uppercase(), State { message: None, reset: true });
    }

    fn reset_failed(&mut self, id: &str) {
        self.0.entry(id.to_ascii_uppercase()).or_default().reset = true;
    }

    fn arrived(&mut self) {
        // A reset is an arrival too: that it was tried stays known
        self.0.retain(|_, s| {
            s.message = None;
            s.reset
        });
    }

    fn get(&self, id: &str) -> Option<Silent> {
        let s = self.0.get(&id.to_ascii_uppercase())?;
        s.message.map(|message| Silent { message, reset: s.reset })
    }
}

static ADAPTERS: Mutex<Adapters> = Mutex::new(Adapters(BTreeMap::new()));

fn adapters() -> MutexGuard<'static, Adapters> {
    ADAPTERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A start on the adapter failed with `message`, in a way a replug may end
pub(crate) fn did_not_answer(instance_id: &str, message: &'static str) {
    adapters().did_not_answer(instance_id, message);
}

/// The stack runs on the adapter
pub(crate) fn answered(instance_id: &str) {
    adapters().answered(instance_id);
}

/// A repair reset the adapter's USB port: the next start tells whether
/// that helped
pub fn was_reset(instance_id: &str) {
    adapters().was_reset(instance_id);
}

/// A repair could not reset the adapter's USB port: it is not offered again
pub fn reset_failed(instance_id: &str) {
    adapters().reset_failed(instance_id);
}

/// An adapter was plugged in: what the last start told may be out of date
pub(crate) fn arrived() {
    adapters().arrived();
}

/// What there is to tell of the adapter, if its chip did not answer
pub fn silent(instance_id: &str) -> Option<Silent> {
    adapters().get(instance_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = r"USB\VID_8087&PID_0032\5&1&0&14";
    const MESSAGE: &str = "error.btstack_no_answer";

    #[test]
    fn one_reset_is_offered_until_the_adapter_answers_again() {
        let mut a = Adapters::default();
        assert_eq!(a.get(ID), None);
        a.did_not_answer(ID, MESSAGE);
        assert_eq!(a.get(&ID.to_lowercase()), Some(Silent { message: MESSAGE, reset: false }));
        // Reset, and it arrives again: nothing to tell until the next start
        a.was_reset(ID);
        a.arrived();
        assert_eq!(a.get(ID), None);
        a.did_not_answer(ID, MESSAGE);
        assert_eq!(a.get(ID), Some(Silent { message: MESSAGE, reset: true }));
        a.answered(ID);
        a.did_not_answer(ID, MESSAGE);
        assert_eq!(a.get(ID), Some(Silent { message: MESSAGE, reset: false }));
        // Replugged by the user
        a.arrived();
        assert_eq!(a.get(ID), None);
    }

    #[test]
    fn a_reset_windows_refused_is_not_offered_again() {
        let mut a = Adapters::default();
        a.did_not_answer(ID, MESSAGE);
        a.reset_failed(ID);
        assert_eq!(a.get(ID), Some(Silent { message: MESSAGE, reset: true }));
    }
}
