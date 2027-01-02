//! What a session asks for of LE Audio: a stream to devices
//! ([`LeRequest`]) or a broadcast ([`LeBroadcast`]). The stack never sees
//! it: the session makes the stream's plan request of it.

use bt_api::HeadsetMic;

pub use auracast::LeBroadcast;

/// What a session wants of an LE Audio stream
/// ([`crate::stream::StreamRequest`]'s `le`; its `device` is the first
/// device)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LeRequest {
    /// More devices of the group (`--le-device`, repeatable), addresses as
    /// [`bt_api::parse_addr`] returns them
    pub extra_devices: Vec<[u8; 6]>,
    /// Try only this preset (`--le-preset`, e.g. "48_2_2"); None: the
    /// default order
    pub preset: Option<String>,
    /// Try exactly the forced preset(s) and nothing else: the sink keeps
    /// only `preferred_preset`/`preferred_call_preset` and the microphone
    /// only `preferred_mic_preset`, with the usual fallback order dropped.
    /// The codec tester uses it so a forced codec that will not hold stays
    /// down (silence) instead of the stream descending to another codec —
    /// the result then matches what is heard and streamed. Normal streaming
    /// leaves it false and keeps its fallback.
    pub exact: bool,
    /// The profile's preset (the LC3 manual card): tried first, then the
    /// usual order; None: the usual order
    pub preferred_preset: Option<String>,
    /// The profile's preset of the headphones while the microphone runs:
    /// tried first, then the usual order; None: they follow the microphone
    pub preferred_call_preset: Option<String>,
    /// Request Game playback alongside the manually configured microphone.
    pub call_game: bool,
    /// The profile's microphone preset: tried first, then the usual order
    pub preferred_mic_preset: Option<String>,
    /// GMAP low-latency presets for a gaming headset (setting
    /// le_audio_low_latency, `--le-low-latency`)
    pub low_latency: bool,
    /// Broadcast instead (Auracast source, developer mode): no device;
    /// `preset` is a broadcast preset (`le_audio::broadcast::presets`)
    pub broadcast: Option<LeBroadcast>,
    /// Headset microphone: the conversational configuration (a source ASE
    /// sends the microphone; `--headset-mic`). With [`HeadsetMic::Auto`]
    /// the session starts without it and sets the stream up again with it
    /// while an app records (issue #86).
    pub headset_mic: HeadsetMic,
    /// Where the microphone goes (the profile's `mic_device_id`,
    /// `--mic-output`): a path ending in ".wav" (a WAV file), else a render
    /// device's id or part of its name; None: the default output
    pub mic_output: Option<String>,
    /// Headset mode Auto: applications (executable file names) whose
    /// recording never opens the microphone (the profile's
    /// `mic_auto_ignore`, normalized)
    pub mic_auto_ignore: Vec<String>,
    /// The microphone's sampling rate chosen (Hz, `--mic-rate`); None:
    /// Auto. One the headphones do not allow falls back to Auto's.
    pub mic_rate: Option<u32>,
    /// The earbud whose microphone is used (the profile's `le_mic_side`)
    pub mic_side: le_audio::plan::MicSide,
    /// Force the sink's Streaming Audio Context to this raw `CONTEXT_*`
    /// bitmask (the codec tester's per-branch Audio Context selector); None
    /// keeps the context the chosen preset implies (Game for `_gr`/`_gs`,
    /// Media otherwise).
    pub audio_context: Option<u16>,
}
