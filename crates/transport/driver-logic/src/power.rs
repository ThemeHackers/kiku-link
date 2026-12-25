//! Whether the adapter is there, and which open handles may still use it.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The adapter's presence and power generation.
///
/// - a D0 entry begins a new generation ([`Power::enter`]) and, once the
///   pipes run, makes the adapter usable again ([`Power::ready`])
/// - a D0 exit, a surprise removal or a hardware release makes it unusable
///   ([`Power::leave`])
/// - a handle belongs to the generation it was opened in; one from an older
///   generation is dead, because its claims and settings may not have
///   survived the power cycle
///
/// Valid when zeroed: present, generation 0.
#[derive(Debug, Default)]
pub struct Power {
    gone: AtomicBool,
    generation: AtomicU32,
}

impl Power {
    pub fn is_gone(&self) -> bool {
        self.gone.load(Ordering::Acquire)
    }

    /// The adapter leaves D0 or the bus: new requests fail from here on
    pub fn leave(&self) {
        self.gone.store(true, Ordering::Release);
    }

    /// A D0 entry starts: handles opened before it are dead. The adapter
    /// stays unusable until [`Power::ready`].
    pub fn enter(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// The D0 entry succeeded
    pub fn ready(&self) {
        self.gone.store(false, Ordering::Release);
    }

    pub fn generation(&self) -> u32 {
        self.generation.load(Ordering::Acquire)
    }

    /// Whether `generation` (a handle's) is the current one
    pub fn is_current(&self, generation: u32) -> bool {
        self.generation() == generation
    }

    /// Whether a handle opened in `generation` may use the adapter now
    pub fn admits(&self, generation: u32) -> bool {
        !self.is_gone() && self.is_current(generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_lives_for_one_power_generation() {
        let p = Power::default();
        p.enter();
        p.ready();
        let handle = p.generation();
        assert!(p.admits(handle));
        // Sleep: dead at once, and still dead after the resume
        p.leave();
        assert!(!p.admits(handle));
        p.enter();
        assert!(!p.admits(handle) && !p.admits(p.generation()), "not usable before ready");
        p.ready();
        assert!(!p.admits(handle));
        assert!(p.admits(p.generation()));
    }

    #[test]
    fn a_failed_d0_entry_leaves_the_adapter_gone() {
        let p = Power::default();
        p.leave();
        p.enter();
        // start_all failed: no ready()
        assert!(p.is_gone());
        assert!(!p.admits(p.generation()));
    }

    #[test]
    fn leaving_twice_is_harmless() {
        let p = Power::default();
        let handle = p.generation();
        // Surprise removal, then D0 exit, then release
        p.leave();
        p.leave();
        p.leave();
        assert!(p.is_gone() && p.is_current(handle) && !p.admits(handle));
    }
}
