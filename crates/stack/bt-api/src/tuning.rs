//! Switches of the LE Audio streams, most of them from Developer > Stream:
//! the core sets them, also before a stack runs, and the stack reads them
//! when a stream is set up or while it runs. They hold for the whole
//! process, whichever stack runs, so they are state here rather than calls
//! on a [`crate::Host`].

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, Ordering};

/// Developer > Stream > LE Audio: LE Set CIG Parameters values that replace what the
/// plan and the servers' preferences give (Config QoS gets the same), for
/// trying a controller's ISO interval choice without a new build (issue
/// #86). Taken as they are: no server preference caps them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CigOverrides {
    /// Max transport latency C->P in ms; 0: as planned
    pub latency_c_to_p_ms: u16,
    /// Max transport latency P->C in ms; 0: as planned
    pub latency_p_to_c_ms: u16,
    /// RTN C->P; None: as planned
    pub rtn_c_to_p: Option<u8>,
    /// RTN P->C; None: as planned
    pub rtn_p_to_c: Option<u8>,
    /// Interleaved packing instead of sequential
    pub interleaved: bool,
}

static CIG_OVERRIDES: Mutex<CigOverrides> = Mutex::new(CigOverrides {
    latency_c_to_p_ms: 0,
    latency_p_to_c_ms: 0,
    rtn_c_to_p: None,
    rtn_p_to_c: None,
    interleaved: false,
});

/// Developer > Stream > LE Audio's jitter buffer margin (sets over the prefill
/// base at the start); u8::MAX: the default
static BUFFER_MARGIN: AtomicU8 = AtomicU8::new(u8::MAX);

/// Sets the jitter buffer margin of the next LE Audio stream (unicast and
/// broadcast; frames, capped at 7); None: the default (3)
pub fn set_buffer_margin(margin: Option<u8>) {
    BUFFER_MARGIN.store(margin.unwrap_or(u8::MAX), Ordering::Release);
}

/// [`set_buffer_margin`]'s value
pub fn buffer_margin() -> Option<u8> {
    Some(BUFFER_MARGIN.load(Ordering::Acquire)).filter(|&m| m != u8::MAX)
}

/// Game Mode (vendor codec, experimental) may be planned: set by the core
/// in a build with its encoder while the Developer setting is on, or for a
/// developer replay
static GAME_MODE: AtomicBool = AtomicBool::new(false);

/// Lets the next LE Audio streams offer and plan Game Mode (a device's own
/// preset only) or not (the default)
pub fn set_game_mode(on: bool) {
    GAME_MODE.store(on, Ordering::Release);
}

/// [`set_game_mode`]'s value
pub fn game_mode() -> bool {
    GAME_MODE.load(Ordering::Acquire)
}

/// Game Mode's microphone: 0 off, else 1 + the octets per SDU asked for
/// (1: the presets' own, the default)
static GAME_MIC: AtomicU16 = AtomicU16::new(1);

/// Lets the next Game Mode streams take the headset's game codec
/// microphone (on by default; game_codec.json can turn it off): `octets`
/// per SDU, 0 for the presets' own (le_audio::presets::game_mic_presets)
pub fn set_game_mic(on: bool, octets: u16) {
    let v = if on { octets.saturating_add(1) } else { 0 };
    GAME_MIC.store(v, Ordering::Release);
}

/// [`set_game_mic`]'s value: the octets asked for (0: the presets' own),
/// None when off
pub fn game_mic() -> Option<u16> {
    match GAME_MIC.load(Ordering::Acquire) {
        0 => None,
        v => Some(v - 1),
    }
}

/// Game Mode's flush timeout C->P (ISO intervals an SDU may be sent in);
/// 0: [`GAME_FLUSH_TIMEOUT_DEFAULT`]
static GAME_FLUSH_TIMEOUT: AtomicU8 = AtomicU8::new(0);

/// Game Mode's flush timeout when none is set: 3 intervals (12.5 ms at
/// 5 ms) kept a BNC500 on a Realtek adapter clean where 1 lost about one
/// SDU a second
pub const GAME_FLUSH_TIMEOUT_DEFAULT: u8 = 3;

/// Sets the flush timeout of the next Game Mode CIG (1..=8 intervals; 0:
/// the default)
pub fn set_game_flush_timeout(ft: u8) {
    GAME_FLUSH_TIMEOUT.store(ft.min(8), Ordering::Release);
}

/// [`set_game_flush_timeout`]'s value, the default for 0
pub fn game_flush_timeout() -> u8 {
    match GAME_FLUSH_TIMEOUT.load(Ordering::Acquire) {
        0 => GAME_FLUSH_TIMEOUT_DEFAULT,
        ft => ft,
    }
}

/// Game Mode's presentation delay (ms); 0: the preset's
static GAME_PRESENTATION_MS: AtomicU8 = AtomicU8::new(0);

/// Sets the presentation delay of the next Game Mode stream in ms, kept
/// within what the headphones take (0: the preset's)
pub fn set_game_presentation_delay(ms: u8) {
    GAME_PRESENTATION_MS.store(ms, Ordering::Release);
}

/// [`set_game_presentation_delay`]'s value; 0: the preset's
pub fn game_presentation_delay() -> u8 {
    GAME_PRESENTATION_MS.load(Ordering::Acquire)
}

/// Developer > Stream > LE Audio: a CIS a frame behind the others is left as it is
static REALIGN_OFF: AtomicBool = AtomicBool::new(false);
static FAST_REALIGN: AtomicBool = AtomicBool::new(true);

/// Use shorter CIS alignment windows, including during playback.
pub fn set_fast_realign(enabled: bool) {
    FAST_REALIGN.store(enabled, Ordering::Relaxed);
}

/// [`set_fast_realign`]'s value
pub fn fast_realign() -> bool {
    FAST_REALIGN.load(Ordering::Relaxed)
}

/// Turns the realignment of a CIS that plays a frame behind the others off
/// (true) or on again (the default); followed while a stream runs
pub fn set_realign_off(off: bool) {
    REALIGN_OFF.store(off, Ordering::Release);
}

/// [`set_realign_off`]'s value
pub fn realign_off() -> bool {
    REALIGN_OFF.load(Ordering::Acquire)
}

/// Developer > Stream > LE Audio: the SDU sets the CIS sender runs ahead of real time;
/// 0: the default (the stack's own)
static SEND_LEAD: AtomicU8 = AtomicU8::new(0);

/// The most [`set_send_lead`] takes
pub const SEND_LEAD_MAX: u8 = 4;

/// Sets how many SDU sets the CIS sender hands to the controller ahead of
/// their interval (1..=[`SEND_LEAD_MAX`]; 0: the default, 2). Each set less
/// is a frame less delay, and a frame less room for a late timer. Followed
/// while a stream runs; its queue and prefill are sized when it starts
pub fn set_send_lead(sets: u8) {
    SEND_LEAD.store(sets.min(SEND_LEAD_MAX), Ordering::Release);
}

/// [`set_send_lead`]'s value; None: the default
pub fn send_lead() -> Option<u8> {
    Some(SEND_LEAD.load(Ordering::Acquire)).filter(|&n| n != 0)
}

/// The highest ASHA connection-event length a knob may ask for (0.625 ms
/// units). The shim sends it as both the minimum and the maximum, and the
/// specification wants both non-zero, so the knob is kept in 1..=this; 0 or
/// empty means the module's default
pub const ASHA_CE_MAX: u16 = 31;

/// The highest ASHA peripheral latency a 1 s supervision timeout allows at the
/// 20 ms interval: timeout > (1 + latency) * interval * 2, so latency <= 23.
/// The controller rejects more, so the knob is clamped to keep the asked value
/// the one that actually takes effect
pub const ASHA_LATENCY_MAX: u16 = 23;

/// Developer > Debug: ASHA connection-event length (0.625 ms units) asked of
/// the controller for each hearing-aid link; u16::MAX: the module's default
static ASHA_CE: AtomicU16 = AtomicU16::new(u16::MAX);

/// Sets the ASHA connection-event length (0.625 ms units), kept in
/// 1..=[`ASHA_CE_MAX`]; a larger value lets a busy link drain its queue in one
/// event. Read when a hearing aid's connection is set up (reconnect to apply).
/// None or 0 (u16::MAX): the module's own default
pub fn set_asha_ce(ce: Option<u16>) {
    ASHA_CE.store(ce.filter(|&c| c != 0).map_or(u16::MAX, |c| c.min(ASHA_CE_MAX)), Ordering::Release);
}

/// [`set_asha_ce`]'s value; None: the default
pub fn asha_ce() -> Option<u16> {
    Some(ASHA_CE.load(Ordering::Acquire)).filter(|&n| n != u16::MAX)
}

/// Developer > Debug: ASHA peripheral latency (connection events a hearing
/// aid may skip); u16::MAX: the module's default
static ASHA_LATENCY: AtomicU16 = AtomicU16::new(u16::MAX);

/// Sets the ASHA peripheral latency, capped at [`ASHA_LATENCY_MAX`]; 0 keeps
/// the aid listening every interval. Read when a hearing aid's connection is
/// set up (reconnect to apply). None (u16::MAX): the module's own default
pub fn set_asha_latency(latency: Option<u16>) {
    ASHA_LATENCY.store(latency.map_or(u16::MAX, |l| l.min(ASHA_LATENCY_MAX)), Ordering::Release);
}

/// [`set_asha_latency`]'s value; None: the default
pub fn asha_latency() -> Option<u16> {
    Some(ASHA_LATENCY.load(Ordering::Acquire)).filter(|&n| n != u16::MAX)
}

/// Developer > Stream > LE Audio: the jitter buffer gives back what it holds beyond its
/// first prefill
static BUFFER_TRIM: AtomicBool = AtomicBool::new(false);

/// The next LE Audio stream's jitter buffer drops a set once it held more
/// than its first prefill for a while (true), or keeps what underruns and
/// clock drift added (the default); unicast and broadcast
pub fn set_buffer_trim(on: bool) {
    BUFFER_TRIM.store(on, Ordering::Release);
}

/// [`set_buffer_trim`]'s value
pub fn buffer_trim() -> bool {
    BUFFER_TRIM.load(Ordering::Acquire)
}

/// Sets the overrides the next CIG is created with (default: none)
pub fn set_cig_overrides(o: CigOverrides) {
    *CIG_OVERRIDES.lock().unwrap_or_else(|e| e.into_inner()) = o;
}

/// [`set_cig_overrides`]'s value
pub fn cig_overrides() -> CigOverrides {
    *CIG_OVERRIDES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The Game context next to the microphone for any controller, not only
/// Qualcomm's (developer mode)
static MIC_GAME_ANY_CHIP: AtomicBool = AtomicBool::new(false);

/// Lets the next LE Audio streams offer the Game context next to the
/// microphone to one stereo headset of any controller (developer mode)
pub fn set_mic_game_any_chip(on: bool) {
    MIC_GAME_ANY_CHIP.store(on, Ordering::Release);
}

/// [`set_mic_game_any_chip`]'s value
pub fn mic_game_any_chip() -> bool {
    MIC_GAME_ANY_CHIP.load(Ordering::Acquire)
}

/// [`set_le_side_names`]
static LE_SIDE_NAMES: AtomicBool = AtomicBool::new(false);

/// Developer mode: a connectable advertiser whose name ends like an LE
/// side's ("-LE", " LEA") is listed as LE Audio, without advertising it
pub fn set_le_side_names(on: bool) {
    LE_SIDE_NAMES.store(on, Ordering::Relaxed);
}

/// [`set_le_side_names`]'s value
pub fn le_side_names() -> bool {
    LE_SIDE_NAMES.load(Ordering::Relaxed)
}

/// A manual LC3 preset the codec tester injects for a "build any variant" test:
/// the raw QoS the stream plan otherwise reads from a named preset. Held
/// process-wide (like the Game Mode presets) and added to the plan's table only
/// while set; a normal stream never references the reserved name, so it is inert.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomPreset {
    /// The reserved name the force request references (e.g. "lc3_custom").
    pub name: String,
    pub rate_hz: u32,
    /// 7500 or 10000.
    pub frame_us: u16,
    /// Per codec frame and channel.
    pub octets: u16,
    pub rtn: u8,
    pub max_transport_latency_ms: u16,
    pub presentation_delay_us: u32,
}

static CUSTOM_PRESETS: Mutex<Vec<CustomPreset>> = Mutex::new(Vec::new());

/// Sets the manual LC3 presets the next streams add to the plan's table (the
/// codec tester's manual panel); an empty list (the default) adds none.
pub fn set_custom_presets(presets: Vec<CustomPreset>) {
    *CUSTOM_PRESETS.lock().unwrap_or_else(|e| e.into_inner()) = presets;
}

/// [`set_custom_presets`]'s value.
pub fn custom_presets() -> Vec<CustomPreset> {
    CUSTOM_PRESETS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asha_values_stay_within_what_a_controller_takes() {
        for (set, kept) in [(None, None), (Some(0), None), (Some(1), Some(1)), (Some(99), Some(ASHA_CE_MAX))] {
            set_asha_ce(set);
            assert_eq!(asha_ce(), kept);
        }
        // 0 is a value of its own
        for (set, kept) in [(None, None), (Some(0), Some(0)), (Some(99), Some(ASHA_LATENCY_MAX))] {
            set_asha_latency(set);
            assert_eq!(asha_latency(), kept);
        }
        // A 1 s supervision timeout: more than (1 + latency) * 20 ms * 2
        assert!((1 + u32::from(ASHA_LATENCY_MAX)) * 40 < 1000);
        set_asha_latency(None);
    }
}
