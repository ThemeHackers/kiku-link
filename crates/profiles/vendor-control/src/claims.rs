//! Who talks to which maker's service of which connected LE device:
//! BlueCaster itself ([`claim`]: Tools > GAIA, [`super::sony_le`]) or an IPC
//! client over the GATT passthrough ([`open`]). The two never share one:
//! each would get the answers to the other's commands.

use std::collections::HashMap;
use std::sync::Mutex;

use link_api::LeDeviceId;

type Key = (LeDeviceId, [u8; 16]);

#[derive(Default)]
struct Registry {
    claimed: Vec<Key>,
    /// By the IPC session's id
    opened: HashMap<u32, Key>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn registry<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    let mut g = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Registry::default))
}

/// BlueCaster uses a maker's service of a device while this lives: the IPC
/// GATT passthrough refuses the service meanwhile
#[derive(Debug)]
pub struct Claim(Key);

impl Drop for Claim {
    fn drop(&mut self) {
        registry(|r| {
            if let Some(i) = r.claimed.iter().position(|c| *c == self.0) {
                r.claimed.remove(i);
            }
        });
    }
}

/// Claims `service` of `device` for BlueCaster; None while an IPC session
/// has it open, or another part of BlueCaster uses it
pub fn claim(device: LeDeviceId, service: [u8; 16]) -> Option<Claim> {
    let key = (device, service);
    registry(|r| {
        if r.claimed.contains(&key) || r.opened.values().any(|o| *o == key) {
            return None;
        }
        r.claimed.push(key);
        Some(Claim(key))
    })
}

/// IPC session `session` opens `service` of `device`; false: BlueCaster
/// uses it now
pub fn open(session: u32, device: LeDeviceId, service: [u8; 16]) -> bool {
    let key = (device, service);
    registry(|r| {
        let free = !r.claimed.contains(&key);
        if free {
            r.opened.insert(session, key);
        }
        free
    })
}

/// IPC session `session` ended
pub fn close(session: u32) {
    registry(|r| r.opened.remove(&session));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bluecaster_and_a_session_never_share_a_service() {
        let (device, service) = (LeDeviceId(7), [9; 16]);
        let ours = claim(device, service).unwrap();
        assert!(!open(1, device, service));
        // Nor two parts of BlueCaster
        assert!(claim(device, service).is_none());
        // Another service, or the other earbud's, is free
        assert!(open(2, device, [8; 16]) && open(3, LeDeviceId(8), service));
        drop(ours);
        assert!(open(1, device, service));
        assert!(claim(device, service).is_none());
        close(1);
        assert!(claim(device, service).is_some());
        close(2);
        close(3);
    }
}
