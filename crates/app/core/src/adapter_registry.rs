//! Which adapter (USB instance ID) is taken by which role of the app: the
//! core's own stack, or one of the child processes that run a stack on an
//! adapter of their own. Each holder keeps a [`Claim`] while it has the
//! adapter open or is about to open it, and everyone who asks "who has which
//! adapter" asks here.
//!
//! The registry holds what this process and its children claimed, nothing
//! else: plain data behind a lock. Never add I/O, calls to the operating
//! system or to a stack, a check whether a holder still lives (the holder
//! drops its claim), or a rule which adapter a role should use: roles are
//! bound to adapters by the settings, no adapter belongs to a role.
//! `hci_transport::usb::last_opened_instance` stays what it is, the device
//! this process opened last; the core's stack makes its claim from it.

use std::sync::{Arc, Mutex, MutexGuard};

/// Who takes an adapter
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The core's own stack (headphones, or a broadcast)
    MainStack,
    /// The A2DP sink tool's process ([`crate::sink_child`])
    SinkTool,
    /// The Auracast assistants' process, also with the rear of a 5.1
    /// broadcast ([`crate::assist_child`])
    Assistant,
    /// The core of classic surround's rear pair
    ClassicRear,
}

#[derive(Debug)]
struct Entry {
    id: u64,
    role: Role,
    adapter: String,
}

#[derive(Debug, Default)]
struct State {
    next_id: u64,
    claims: Vec<Entry>,
    /// The adapter each role claimed last, also once that claim ended
    newest: Vec<(Role, String)>,
}

/// See the module's comment. A clone is the same registry.
#[derive(Debug, Clone, Default)]
pub struct AdapterRegistry(Arc<Mutex<State>>);

/// An adapter taken by a role until this drops
#[derive(Debug)]
pub struct Claim {
    registry: AdapterRegistry,
    id: u64,
    adapter: String,
}

/// The process's registry: its USB devices are the process's too
pub fn registry() -> &'static AdapterRegistry {
    static REGISTRY: std::sync::LazyLock<AdapterRegistry> = std::sync::LazyLock::new(AdapterRegistry::default);
    &REGISTRY
}

impl AdapterRegistry {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `role` takes `adapter` until the claim drops. Refuses nothing: a role
    /// may wait for an adapter another one still has.
    #[must_use = "the claim ends when it is dropped"]
    pub fn claim(&self, role: Role, adapter: &str) -> Claim {
        let mut s = self.lock();
        let id = s.next_id;
        s.next_id += 1;
        s.claims.push(Entry { id, role, adapter: adapter.to_string() });
        s.newest.retain(|(r, _)| *r != role);
        s.newest.push((role, adapter.to_string()));
        Claim { registry: self.clone(), id, adapter: adapter.to_string() }
    }

    /// The adapter `role` has: the one it claimed last, while a claim of the
    /// role on it lasts (a holder before may still be leaving the same one)
    pub fn current(&self, role: Role) -> Option<String> {
        let s = self.lock();
        let (_, adapter) = s.newest.iter().find(|(r, _)| *r == role)?;
        s.claims.iter().any(|c| c.role == role && c.adapter.eq_ignore_ascii_case(adapter)).then(|| adapter.clone())
    }

    /// The adapters other roles than `role` have, each with its role
    pub fn of_others(&self, role: Role) -> Vec<(Role, String)> {
        self.lock().claims.iter().filter(|c| c.role != role).map(|c| (c.role, c.adapter.clone())).collect()
    }
}

/// Which of `claimed` (other roles' adapters) a stack leaves alone when it
/// takes any adapter it finds: all but `chosen`, the one it is meant to open
/// (empty: none chosen). None of them when no other of `free` (the adapters
/// it could open) is left: an only adapter goes to whoever opens it first.
pub fn left_to_others(free: &[&str], chosen: &str, claimed: &[(Role, String)]) -> Vec<(Role, String)> {
    let left: Vec<_> = claimed.iter().filter(|(_, a)| !a.eq_ignore_ascii_case(chosen.trim())).cloned().collect();
    let another = free.iter().any(|f| !left.iter().any(|(_, a)| a.eq_ignore_ascii_case(f)));
    if another { left } else { Vec::new() }
}

impl Claim {
    pub fn adapter(&self) -> &str {
        &self.adapter
    }

    /// Another holder of the same role has the same adapter: one before,
    /// still leaving it
    pub fn shared(&self) -> bool {
        let s = self.registry.lock();
        let role = s.claims.iter().find(|c| c.id == self.id).map(|c| c.role);
        s.claims
            .iter()
            .any(|c| c.id != self.id && Some(c.role) == role && c.adapter.eq_ignore_ascii_case(&self.adapter))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.registry.lock().claims.retain(|c| c.id != self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = r"USB\VID_0BDA&PID_8771\1";
    const B: &str = r"USB\VID_0A12&PID_0001\2";

    #[test]
    fn a_claim_lasts_until_it_drops() {
        let r = AdapterRegistry::default();
        assert_eq!(r.current(Role::SinkTool), None);
        let claim = r.claim(Role::SinkTool, A);
        assert_eq!(claim.adapter(), A);
        assert_eq!(r.current(Role::SinkTool).as_deref(), Some(A));
        assert_eq!(r.current(Role::MainStack), None);
        drop(claim);
        assert_eq!(r.current(Role::SinkTool), None);
    }

    #[test]
    fn a_new_holder_on_the_same_adapter_outlasts_the_one_before() {
        let r = AdapterRegistry::default();
        let old = r.claim(Role::Assistant, A);
        let _another_role = r.claim(Role::ClassicRear, A);
        let new = r.claim(Role::Assistant, &A.to_lowercase());
        assert!(new.shared());
        drop(old);
        assert!(!new.shared());
        assert!(r.current(Role::Assistant).is_some_and(|a| a.eq_ignore_ascii_case(A)));
        drop(new);
        assert_eq!(r.current(Role::Assistant), None);
    }

    #[test]
    fn the_last_adapter_claimed_is_the_current_one() {
        let r = AdapterRegistry::default();
        let _leaving = r.claim(Role::Assistant, A);
        let new = r.claim(Role::Assistant, B);
        assert_eq!(r.current(Role::Assistant).as_deref(), Some(B));
        // The one still leaving is not the role's adapter again
        drop(new);
        assert_eq!(r.current(Role::Assistant), None);
    }

    #[test]
    fn a_stack_skips_the_adapters_of_the_other_roles() {
        let r = AdapterRegistry::default();
        let _own = r.claim(Role::MainStack, B);
        let assistant = r.claim(Role::Assistant, A);
        let claimed = r.of_others(Role::MainStack);
        assert_eq!(claimed, [(Role::Assistant, A.to_string())]);
        // Any adapter, or one chosen that is not there: not the assistant's
        let lower = A.to_lowercase();
        assert_eq!(left_to_others(&[&lower, B], "", &claimed), claimed);
        assert_eq!(left_to_others(&[A, B], r"USB\VID_8087&PID_0032\3", &claimed), claimed);
        // The one chosen stays the one to open
        assert!(left_to_others(&[A, B], &lower, &claimed).is_empty());
        // The only one there
        assert!(left_to_others(&[A], "", &claimed).is_empty());
        assert!(left_to_others(&[], "", &claimed).is_empty());
        drop(assistant);
        assert!(r.of_others(Role::MainStack).is_empty());
    }

    #[test]
    fn a_claim_ends_with_a_panicking_holder() {
        let r = AdapterRegistry::default();
        let claim = r.claim(Role::ClassicRear, A);
        let _ = std::thread::spawn(move || {
            let _claim = claim;
            panic!("the holder's thread");
        })
        .join();
        assert_eq!(r.current(Role::ClassicRear), None);
    }
}
