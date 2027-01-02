//! KikuLink's core, shared by the resident process (tray, IPC for the UI) and
//! the command line: the streaming state machine, the Bluetooth stack's
//! lifecycle, and the settings, profiles and devices of the settings folder
//! (v1's files, read and written in their format).

#![forbid(unsafe_code)]

pub mod a2dp_stack;
pub mod adapter;
pub mod adapter_health;
pub mod adapter_registry;
pub mod adapter_watch;
pub mod adapter_way;
pub mod asha;
mod asha_stream;
pub mod assist_child;
pub mod auracast_assist;
pub mod auracast_last;
pub mod balance;
pub mod broadcast_volume;
mod buds;
mod capture_path;
pub mod classic_measure;
pub mod codec_catalogue;
pub mod codec_test;
pub mod compat;
pub mod compat_report;
pub mod crash_report;
pub mod crossfeed;
pub mod default_input;
mod default_output;
pub mod devices;
pub mod driver_facts;
pub mod driver_packages;
pub mod ducking;
pub mod environment;
pub mod eq_presets;
mod health;
pub mod hid;
pub mod le_gatt_check;
pub mod le_request;
pub mod le_sets;
pub mod le_sink;
mod le_stream;
pub mod link;
mod link_clock_rate;
pub mod matrix_mix;
pub mod measure;
pub mod measure_mic;
pub mod media_eq;
pub mod messages;
mod mic_test;
pub mod migrate;
pub mod multi_out;
pub mod os_hooks;
pub mod paths;
pub mod pc_link;
pub mod pc_link_keys;
pub mod port_cycle;
pub mod profiles;
mod rate_test;
mod service;
pub mod service_data;
pub mod settings;
pub mod shared_devices;
pub mod silent_adapter;
pub mod sink;
pub mod sink_child;
#[cfg(test)]
mod start_stack_tests;
pub mod stream;
pub mod surround_rear;
/// The LE Audio channels of the stream, beside what applies them
pub use bt_config::afh;
pub use pipeline::le_channels;
/// The headphone makers' own control protocols, a crate of their own
pub use vendor_control as vendor;
mod stack;
mod stack_child;
mod voice;
pub mod volume_ramp;

pub use hid::{HidCounts, HidDevice};
pub use le_stream::{
    BROADCAST_PRESET_HQ, BROADCAST_PRESET_MQ, BROADCAST_PRESET_SQ, LeAudioPath, LeAudioTo, LeMicPath, LeStreamDetails,
    broadcast_config, duplex_failed_line, le_mic_target, le_silence_set, le_stats_line, manual_game_duplex,
    short_frames_failed_line, split_failed_line, start_mic,
};
pub use messages::{CodecStop, CodecStopKind, Msg};
pub use service::{
    IdleListen, LeCliOptions, NamedController, OUTPUT_IS_STREAM, ScannedDevice, Service, ServiceEvent, ServiceOptions,
    SettingsTx, VoiceChange, is_start_error, preflight_remedy,
};
pub use stack::realtek_usb_firmware;
pub use stream::{
    AacDetails, AacDeviceCaps, AptxAdaptiveDetails, CodecDetails, CodecDeviceCaps, DefaultHold, KnownCodecs,
    SbcDetails, SbcDeviceCaps, SourceInfo, SourceRequest, StreamInfo, StreamRequest, StreamState, VolumeSync,
};
pub use voice::{
    HeadsetMic, MicOutput, MicTarget, apply_mic_processing, mic_conflict, own_microphone, resolve_mic_output,
};
pub use voice_link::{MicDsp, RenderStats, VoiceCodec};
pub mod diag;
pub mod firmware;
#[cfg(test)]
mod fuzz;
mod game_tuning;
pub mod mute_output;
pub mod probe_report;
pub mod receiver;
mod report;
pub mod update;
pub mod volume_limit;
pub mod volume_sync;
