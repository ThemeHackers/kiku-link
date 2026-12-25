//! Connecting: what a failure means, what is tried again, and when a link
//! key is given up. The rules are those bt-host learnt from users' devices;
//! the issue numbers say which.
//!
//! What bt-host waits for between two attempts and the engine does within
//! one is not here: a link that crossed ours is used once it is up, and an
//! encryption the device started at the same moment is waited for. A failed
//! attempt ends with the link down, except for a link of the device's on which
//! it refused A2DP: it may open A2DP there itself.

use std::time::Duration;

use bt_api::{A2dpSource, ConnectFailure, ReconnectError, Reconnected, RemoteSeps, SetConfiguration, addr_str};
use bt_stack::{BdAddr, ConnectFailure as Failed, Error, status};

use crate::StackHost;
use crate::state::{Addr, lock};

/// Attempts of a connect, those not counted that a key or a link of the
/// device's makes necessary
const ATTEMPTS: u32 = 3;

/// How often, every 10 ms, a refused link is looked at before it counts as kept
const KEPT_LINK_CHECKS: u32 = 30;

/// The device authenticated at the same moment: its key is fine
fn auth_collision(s: u8) -> bool {
    matches!(
        s,
        status::COMMAND_DISALLOWED | status::LMP_TRANSACTION_COLLISION | status::DIFFERENT_TRANSACTION_COLLISION
    )
}

/// What a failed attempt means to the core
fn classify(failure: Failed) -> ConnectFailure {
    match failure {
        Failed::NoAnswer => ConnectFailure::NoAnswer,
        Failed::Crossed => ConnectFailure::Crossed,
        // The link went while it was secured: nothing said about the key
        Failed::Security(status::CONNECTION_TIMEOUT | status::LMP_RESPONSE_TIMEOUT) => ConnectFailure::LinkLost,
        Failed::Security(_) => ConnectFailure::AuthFailed,
        Failed::Link(status::CONNECTION_TIMEOUT | status::LMP_RESPONSE_TIMEOUT | 0x1F | 0x3E) | Failed::Stalled => {
            ConnectFailure::LinkLost
        }
        Failed::Link(_) | Failed::NotASink => ConnectFailure::Other,
        Failed::Refused => ConnectFailure::Refused,
        Failed::Cancelled => ConnectFailure::Cancelled,
    }
}

/// Likewise, of the stack's answer; `stalled`: the stack ended by itself
pub(crate) fn connect_error(e: Error, stalled: bool) -> ConnectFailure {
    match e {
        Error::Connect(f) => classify(f),
        Error::Cancelled => ConnectFailure::Cancelled,
        Error::Timeout => ConnectFailure::LinkLost,
        Error::Stopped(_) if stalled => ConnectFailure::Stalled,
        _ => ConnectFailure::Other,
    }
}

/// Whether the device turned the stored key down, rather than the
/// authentication being cut short
fn key_turned_down(collision: bool, encrypted: bool) -> bool {
    !collision && !encrypted
}

/// A dropped key and its type
type Dropped = Option<([u8; 16], i32)>;

impl StackHost {
    /// One try, over the link to `addr` that is up or a new one
    fn attempt(&self, addr: Addr) -> Result<RemoteSeps, ConnectFailure> {
        self.shared.update(|s| {
            if !s.is_target(addr) {
                s.target = Some(addr);
                s.lost_reason = 0;
            }
            s.encrypted = s.link(addr).is_some_and(|l| l.encrypted);
            s.end_stream();
            s.connecting = true;
            s.leaving = false;
            s.lost = false;
            s.caps = RemoteSeps::default();
            s.last_failure = None;
            s.security = None;
            s.encryption_collided = false;
            s.config_stalled = false;
        });
        let result = self.stack.connect(BdAddr(addr));
        let (result, wants_clock) = self.shared.update(|s| {
            s.connecting = false;
            let result = match result {
                Ok(_) if s.connected => Ok(s.caps.clone()),
                // It went again at once
                Ok(_) => Err(ConnectFailure::LinkLost),
                Err(e) => {
                    if let Error::Connect(Failed::Security(status)) = e {
                        s.security = Some(status);
                    }
                    Err(connect_error(e, s.stalled))
                }
            };
            s.last_failure = result.as_ref().err().copied();
            let wants = s.link(addr).is_some_and(|l| l.wants_clock);
            (result, wants && s.connected)
        });
        self.shared.publish_link();
        if wants_clock {
            self.stack.follow_clock(BdAddr(addr));
        }
        result
    }

    /// The device's own A2DP connection is up: a connect goes over it
    fn has_devices_stream(&self, addr: Addr) -> bool {
        self.shared.update(|s| !s.connected && s.link(addr).is_some_and(|l| l.a2dp_by_device || l.endpoints.is_some()))
    }

    pub(crate) fn connect_once(&self, addr: Addr) -> Result<RemoteSeps, ConnectFailure> {
        if self.shared.update(|s| {
            s.last_failure = s.stalled.then_some(ConnectFailure::Stalled);
            s.stalled
        }) {
            tracing::debug!("connect: the stack stalled");
            return Err(ConnectFailure::Stalled);
        }
        // A fresh operation of the user's: a cancel left by an earlier stop
        // does not end it
        self.canceller.clear();
        tracing::info!("connecting to {}", addr_str(&addr));
        if self.has_devices_stream(addr) {
            tracing::info!("{} connected A2DP itself, connecting over it", addr_str(&addr));
        }
        self.attempt(addr)
    }

    /// Whether the device's own link stays up after it refused A2DP there. A
    /// link the engine drops instead goes within moments.
    fn kept_link(&self, addr: Addr) -> bool {
        let up = || self.shared.update(|s| s.link(addr).is_some_and(|l| l.by_device));
        for _ in 0..KEPT_LINK_CHECKS {
            if !up() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        up()
    }

    /// A moment for both controllers before the next page. False: cancelled.
    fn pause(&self, cancelled: &dyn Fn() -> bool) -> bool {
        for _ in 0..10 {
            if cancelled() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        !cancelled()
    }

    pub(crate) fn connect_with_retries(
        &self,
        addr: Addr,
        cancelled: &dyn Fn() -> bool,
        on_retry: &mut dyn FnMut(u32, u32),
    ) -> Result<RemoteSeps, ConnectFailure> {
        let mut dropped = None;
        let result = self.connect_with_keys(addr, cancelled, on_retry, &mut dropped);
        if result.is_err()
            && let Some((key, key_type)) = dropped
        {
            // A key from a pairing that did succeed stays
            let restored = self.keys.with(|k| {
                let absent = k.get(&addr).is_none();
                if absent {
                    k.put(&addr, &key, key_type);
                }
                absent
            });
            if restored {
                tracing::info!("pairing again failed: the dropped link key of {} is stored again", addr_str(&addr));
            }
        }
        if result.is_err() && cancelled() {
            self.shared.update(|s| s.last_failure = Some(ConnectFailure::Cancelled));
        }
        result
    }

    /// `dropped`: the key given up on the way, to come back if nothing took
    /// its place
    fn connect_with_keys(
        &self,
        addr: Addr,
        cancelled: &dyn Fn() -> bool,
        on_retry: &mut dyn FnMut(u32, u32),
        dropped: &mut Dropped,
    ) -> Result<RemoteSeps, ConnectFailure> {
        // Each of these is done once and does not count as an attempt
        let (mut collided, mut older_key_tried, mut repaired, mut paged_again, mut crossed) =
            (false, false, false, false, false);
        // The key that failed is one an LE pairing derived
        let mut from_le = false;
        let mut attempt = 1;
        loop {
            // The one a device opened, or a codec switch left
            let reused = self.shared.update(|s| s.link(addr).is_some());
            let err = match self.connect_once(addr) {
                Ok(seps) => return Ok(seps),
                Err(e) => e,
            };
            tracing::debug!("connect attempt {attempt}/{ATTEMPTS}: {err:?} (re-paired {repaired})");
            if cancelled() {
                return Err(ConnectFailure::Cancelled);
            }
            let (status, encrypted) = self.shared.update(|s| (s.security, s.encrypted));
            // A key too short is refused here, and a new one would be as
            // short
            let key_refused =
                err == ConnectFailure::AuthFailed && status.is_none_or(|s| s != status::INSUFFICIENT_SECURITY);
            if key_refused && !repaired {
                let status = status.unwrap_or(0);
                let collision = auth_collision(status);
                if (collision || encrypted) && !collided {
                    // The key is fine: pairing again would drop it, and fail
                    // on headphones not in pairing mode (#671, #602)
                    collided = true;
                    if encrypted {
                        tracing::warn!(
                            "authentication failed (0x{status:02X}) after the stored link key encrypted the link: trying again with it"
                        );
                    } else if self.shared.update(|s| s.encryption_collided) {
                        tracing::info!("the device did not encrypt the link: connecting over a new link");
                    } else {
                        tracing::warn!(
                            "authentication collided with the device's own (0x{status:02X}): trying again with the stored link key"
                        );
                    }
                } else if !std::mem::replace(&mut older_key_tried, true)
                    && self.older_key(addr, key_turned_down(collision, encrypted), &mut from_le)
                {
                    tracing::warn!(
                        "authentication failed with the link key an LE pairing gave: trying the older one again"
                    );
                } else {
                    repaired = true;
                    tracing::warn!("authentication failed, dropping the stored link key and pairing again");
                    tracing::debug!("authentication status 0x{status:02X}");
                    // A derived key the device does not take is gone for good
                    *dropped = self.keys.with(|k| {
                        let key = k.get(&addr);
                        k.delete(&addr);
                        key.filter(|_| !from_le)
                    });
                    // The device waits to be paired: at once
                    on_retry(attempt + 1, ATTEMPTS);
                    continue;
                }
                on_retry(attempt + 1, ATTEMPTS);
            } else if err == ConnectFailure::Refused && reused && !paged_again && !self.kept_link(addr) {
                // Sennheiser MOMENTUM headphones ended a link kept from the
                // stream before as the new connection began (#671)
                paged_again = true;
                tracing::info!("the device ended the link that was already up: connecting again with a new link");
                on_retry(attempt + 1, ATTEMPTS);
            } else if err == ConnectFailure::Crossed && !crossed {
                // Headphones just turned on page the PC they used last. The
                // engine has waited for their link.
                crossed = true;
                tracing::info!("the device was connecting at the same moment: its link did not come up, trying again");
                continue;
            } else {
                let transient =
                    matches!(err, ConnectFailure::NoAnswer | ConnectFailure::LinkLost | ConnectFailure::Crossed);
                if !transient || attempt >= ATTEMPTS {
                    return Err(err);
                }
                tracing::warn!("connection attempt {attempt}/{ATTEMPTS} failed ({err:?}), trying again");
                attempt += 1;
                on_retry(attempt, ATTEMPTS);
            }
            if !self.pause(cancelled) {
                return Err(ConnectFailure::Cancelled);
            }
        }
    }

    /// The stored key failed. One an LE pairing derived (`from_le` then) is
    /// remembered as turned down (JBL Tour Pro 3). True: the classic key it
    /// had replaced is back (OnePlus Buds Pro 4, #671).
    fn older_key(&self, addr: Addr, turned_down: bool, from_le: &mut bool) -> bool {
        self.keys.with(|k| {
            *from_le = turned_down && k.is_from_le(&addr);
            if *from_le {
                k.refuse_from_le(&addr);
            }
            let Some((key, key_type)) = k.take_replaced(&addr) else { return false };
            k.put(&addr, &key, key_type);
            *from_le = false;
            true
        })
    }

    // ---- again after a loss ----

    pub(crate) fn connect_again(
        &self,
        rebuild: &dyn Fn(&RemoteSeps) -> Option<SetConfiguration>,
    ) -> Result<Reconnected, ReconnectError> {
        let Some(last) = lock(&self.last).clone() else {
            tracing::warn!("cannot reconnect: no earlier stream");
            return Err(ReconnectError::Failed);
        };
        let addr = last.addr;
        if self.shared.update(|s| s.stalled) {
            tracing::warn!("cannot reconnect: the Bluetooth adapter stopped working");
            return Err(ReconnectError::Failed);
        }
        // The cancel of a user's stop holds across the attempts: one that
        // comes between two of them must not be lost
        let cancelled = || self.canceller.is_cancelled();
        if cancelled() {
            tracing::info!("reconnect aborted (cancel requested)");
            return Err(ReconnectError::Failed);
        }
        if self.has_devices_stream(addr) {
            tracing::info!("{} connected A2DP itself, starting the stream on it", addr_str(&addr));
        } else {
            tracing::info!("reconnecting to {}", addr_str(&addr));
        }
        self.shared.update(|s| s.reconnecting = true);
        let result = self.reach_again(addr, &cancelled);
        self.shared.update(|s| s.reconnecting = false);
        match result {
            Ok(remote) => self.configure_and_start(remote, &last.config, rebuild),
            Err(_) => {
                tracing::warn!("reconnection failed");
                Err(ReconnectError::Failed)
            }
        }
    }

    fn reach_again(&self, addr: Addr, cancelled: &dyn Fn() -> bool) -> Result<RemoteSeps, ConnectFailure> {
        let result = self.attempt(addr);
        // On the link headphones opened as they were turned on, every
        // authentication collided with theirs (EDIFIER W830NB, #775)
        let (status, encryption) = self.shared.update(|s| (s.security, s.encryption_collided));
        let Some(status) = status.filter(|&s| auth_collision(s) && result == Err(ConnectFailure::AuthFailed)) else {
            return result;
        };
        if encryption {
            tracing::info!("the device did not encrypt the link: reconnecting over a new link");
        } else {
            tracing::warn!(
                "the device's authentication collided with ours (0x{status:02X}): reconnecting over a new link"
            );
        }
        if self.pause(cancelled) { self.attempt(addr) } else { Err(ConnectFailure::Cancelled) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_is_told_the_way_the_core_reads_it() {
        use ConnectFailure as C;
        for (failure, expected) in [
            (Failed::NoAnswer, C::NoAnswer),
            (Failed::Crossed, C::Crossed),
            (Failed::Security(status::AUTHENTICATION_FAILURE), C::AuthFailed),
            (Failed::Security(status::PIN_OR_KEY_MISSING), C::AuthFailed),
            (Failed::Security(status::INSUFFICIENT_SECURITY), C::AuthFailed),
            (Failed::Security(status::CONNECTION_TIMEOUT), C::LinkLost),
            (Failed::Link(status::CONNECTION_TIMEOUT), C::LinkLost),
            (Failed::Link(status::REJECTED_LIMITED_RESOURCES), C::Other),
            (Failed::Stalled, C::LinkLost),
            (Failed::NotASink, C::Other),
            (Failed::Refused, C::Refused),
            (Failed::Cancelled, C::Cancelled),
        ] {
            assert_eq!(classify(failure), expected, "{failure:?}");
        }
    }
}
