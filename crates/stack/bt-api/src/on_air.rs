//! The state of the process's broadcast (Auracast) that its assistants and
//! the player go by: whether it is on air, when its BIGs were disturbed,
//! which receivers may control the player and what they did last. The stack
//! notes it, the core reads it (also in the assistants' own process, which
//! has no broadcast of its own) and sets the switches.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Developer > Tools > Auracast: BIGs that send slowly while LE links are
/// up beside them are not set up again
static KEEP_BIG_WITH_LINKS: AtomicBool = AtomicBool::new(false);

/// BIGs that send slowly while an LE link is up (an assistant's, a
/// headset's) stay as they are (true) or are set up again as without one
/// (false, the default)
pub fn set_keep_big_with_links(on: bool) {
    KEEP_BIG_WITH_LINKS.store(on, Ordering::Release);
}

/// [`set_keep_big_with_links`]'s value
pub fn keep_big_with_links() -> bool {
    KEEP_BIG_WITH_LINKS.load(Ordering::Acquire)
}

/// Developer > Tools > Auracast: interleaved BIS packing
static BIG_INTERLEAVED: AtomicBool = AtomicBool::new(false);

/// A broadcast is on air (from "Auracast: broadcasting" to "Auracast:
/// stopped")
static ON_AIR: AtomicBool = AtomicBool::new(false);
/// The receivers whose media commands are ignored while [`ON_AIR`]
static SILENCED: Mutex<Vec<[u8; 6]>> = Mutex::new(Vec::new());

/// The receivers of a broadcast whose media commands (MCP over LE, AVRCP
/// buttons over classic) are ignored while it is on air: JBL Tour Pro 3
/// paused the PC's player through MCP as an earbud went into its case or
/// came out. Those not listed keep their buttons.
pub fn set_silenced_receivers(addrs: Vec<[u8; 6]>) {
    *SILENCED.lock().unwrap_or_else(|e| e.into_inner()) = addrs;
}

/// The receivers [`set_silenced_receivers`] listed (for an assistant in
/// another process)
pub fn silenced_receivers() -> Vec<[u8; 6]> {
    SILENCED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The last Play / Pause carried out on the player while a broadcast is on
/// air, and the device it came from
static LAST_COMMAND: Mutex<Option<([u8; 6], u8, Instant)>> = Mutex::new(None);

/// A Media Control Point opcode carried out for `addr` (its write, or for a
/// receiver that left its BIS); Play and Pause kept
pub fn note_command(addr: [u8; 6], op: u8) {
    if broadcast_on_air() && matches!(op, 0x01 | 0x02) {
        *LAST_COMMAND.lock().unwrap_or_else(|e| e.into_inner()) = Some((addr, op, Instant::now()));
    }
}

/// The player plays: a receiver's Pause noted before is over (one just
/// sent: the player may tell its state of before for a moment)
pub fn player_playing() {
    let mut last = LAST_COMMAND.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_some_and(|(_, op, at)| op == 0x02 && at.elapsed() >= Duration::from_secs(2)) {
        *last = None;
    }
}

/// The last Play (0x01) / Pause (0x02) on the player while the broadcast
/// is on air, and the device it came from: a receiver's row shows that it
/// paused the player (JBL Tour Pro 3 does it so and keeps its BIS)
pub fn last_player_command() -> Option<([u8; 6], u8)> {
    LAST_COMMAND.lock().unwrap_or_else(|e| e.into_inner()).map(|(a, op, _)| (a, op))
}

/// Where a receiver's media commands go instead of this stack's player:
/// the assistants' own process hands them to the core's
pub type PlayerForward = Arc<dyn Fn([u8; 6], u8) + Send + Sync>;
static PLAYER_FORWARD: Mutex<Option<PlayerForward>> = Mutex::new(None);

/// Media commands of the receivers connected here go to `forward` (with
/// the receiver's identity address), not to this stack's player; None:
/// to the player
pub fn set_player_forward(forward: Option<PlayerForward>) {
    *PLAYER_FORWARD.lock().unwrap_or_else(|e| e.into_inner()) = forward;
}

/// [`set_player_forward`]'s value
pub fn player_forward() -> Option<PlayerForward> {
    PLAYER_FORWARD.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A media command from `addr` is ignored now ([`set_silenced_receivers`])
pub fn receiver_silenced(addr: &[u8; 6]) -> bool {
    ON_AIR.load(Ordering::Acquire) && SILENCED.lock().unwrap_or_else(|e| e.into_inner()).contains(addr)
}

/// When the BIGs were last set up (at the start, again after slow sending,
/// at a new configuration)
static BIG_SET_UP: Mutex<Option<Instant>> = Mutex::new(None);

/// The BIGs were set up within `within`: a receiver that leaves its BIS now
/// most likely lost them so (it is told again), not muted by itself
pub fn big_set_up_within(within: Duration) -> bool {
    BIG_SET_UP.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < within)
}

/// How long ago the BIGs were last set up (None: never in this process),
/// for an assistant in another process ([`big_set_up_within`] there)
pub fn big_set_up_ago() -> Option<Duration> {
    BIG_SET_UP.lock().unwrap_or_else(|e| e.into_inner()).map(|t| t.elapsed())
}

/// When the BIG rounds last dipped well below the frame rate
/// ([`note_big_slow`])
static BIG_SLOW: Mutex<Option<Instant>> = Mutex::new(None);

/// The BIGs were set up now
pub fn note_big_set_up() {
    *BIG_SET_UP.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

/// The BIG rounds dipped now: receivers may lose their BIS for a moment
pub fn note_big_slow() {
    *BIG_SLOW.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

/// How long ago the BIGs were last disturbed: set up, or their rounds
/// dipped (None: never in this process). A receiver that leaves its BIS
/// soon after most likely lost it so (it is told again), not muted by itself.
pub fn big_disturbed_ago() -> Option<Duration> {
    let set_up = *BIG_SET_UP.lock().unwrap_or_else(|e| e.into_inner());
    let slow = *BIG_SLOW.lock().unwrap_or_else(|e| e.into_inner());
    [set_up, slow].into_iter().flatten().map(|t| t.elapsed()).min()
}

/// The BIGs were disturbed within `within` ([`big_disturbed_ago`])
pub fn big_disturbed_within(within: Duration) -> bool {
    big_disturbed_ago().is_some_and(|d| d < within)
}

/// A broadcast is on air now
pub fn broadcast_on_air() -> bool {
    ON_AIR.load(Ordering::Acquire)
}

/// The broadcast went on air or ended (the stack)
pub fn set_on_air(on: bool) {
    *LAST_COMMAND.lock().unwrap_or_else(|e| e.into_inner()) = None;
    ON_AIR.store(on, Ordering::Release);
}

/// The BIS subevents of each BIG created from now on (also one set up
/// again) take turns (true) or come one BIS after the other (false, the
/// default)
pub fn set_big_interleaved(on: bool) {
    BIG_INTERLEAVED.store(on, Ordering::Release);
}

/// [`set_big_interleaved`]'s value
pub fn big_interleaved() -> bool {
    BIG_INTERLEAVED.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receiver_is_silenced_only_while_a_broadcast_is_on_air() {
        const RECEIVER: [u8; 6] = [7; 6];
        set_silenced_receivers(vec![RECEIVER]);
        assert!(!receiver_silenced(&RECEIVER));
        note_command(RECEIVER, 0x02);
        assert_eq!(last_player_command(), None);
        assert_eq!(big_disturbed_ago(), None);
        set_on_air(true);
        note_big_set_up();
        assert!(receiver_silenced(&RECEIVER) && !receiver_silenced(&[8; 6]));
        assert!(big_disturbed_within(Duration::from_secs(60)));
        note_command(RECEIVER, 0x02);
        assert_eq!(last_player_command(), Some((RECEIVER, 0x02)));
        set_on_air(false);
        assert_eq!(last_player_command(), None);
    }
}
