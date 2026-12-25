//! What happens without a call: the events of the stack ([`HostEvent`]).

use crate::hid::HidEvent;
use crate::voice::VoiceEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKey {
    PlayPause,
    Stop,
    Next,
    Previous,
}

/// A headphone button as it arrived ([`HostEvent::Button`]), also one with
/// no Windows media key
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    FastForward,
    Rewind,
    VolumeUp,
    VolumeDown,
    Mute,
}

/// Things that happen without a call
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEvent {
    /// The A2DP connection went down (also see [`crate::A2dpSource::check_disconnected`])
    ConnectionLost,
    /// The headphones reported their volume (0..127)
    Volume(u8),
    /// The headphones reported their battery level (percent)
    Battery(u8),
    /// The headphones refused the HFP connection that reports the battery
    /// level, typically because another device (a phone) holds their HFP
    BatteryRefused,
    /// A headphone button to pass to Windows as a media key
    MediaKey(MediaKey),
    /// A headphone button was pressed or released (AVRCP), or pressed (LE
    /// Audio's media control, which has no release), whatever the "media
    /// keys" setting: for the IPC clients
    Button { button: Button, pressed: bool, le_audio: bool },
    /// The HCI transport stopped working for good
    TransportFailed,
    /// The HFP audio connection ([`crate::Voice::voice_start`])
    Voice(VoiceEvent),
    /// The voice codecs the headphones listed on their HFP service level
    /// connection ("cvsd", "msbc", "lc3_swb")
    VoiceCodecs(Vec<&'static str>),
    /// A keyboard or mouse of the HID host (experimental)
    Hid(HidEvent),
    /// The A2DP sink tool's state changed ([`crate::SinkShared::state`])
    Sink,
    /// A remote device initiated an ACL connection while no stream ran
    DeviceConnected([u8; 6]),
}
