//! The role `Voice`: the headset microphone's voice link, and what else the
//! headphones tell over HFP (their battery level). Its payloads are the
//! caller's: bt-stack only passes them on, and logs the audio connection.

use std::sync::atomic::{AtomicU8, Ordering};

use bt_api::voice::NO_SCO_PATH;
use bt_api::{HostError, HostEvent, Voice, VoiceEvent, VoiceRx, VoiceTx};
use bt_stack::{HfpEvent, Refusal, VoiceData, VoiceError, volume_of};

use crate::StackHost;
use crate::state::Shared;

/// The core knows a voice link that carries nothing by this status
const _: () = assert!(bt_stack::NO_SCO_PATH == NO_SCO_PATH);

/// What the voice links to come are opened with
pub struct Settings {
    enabled: bool,
    /// HFP codec ID; 0: Auto
    max_codec: AtomicU8,
}

impl Settings {
    pub fn new(enabled: bool) -> Settings {
        Settings { enabled, max_codec: AtomicU8::new(0) }
    }
}

struct Ends {
    tx: Box<dyn VoiceTx>,
    rx: Box<dyn VoiceRx>,
}

impl VoiceData for Ends {
    fn fill(&mut self, out: &mut [u8]) {
        self.tx.fill(out);
    }

    fn received(&mut self, data: &[u8], status: u8) {
        self.rx.packet(data, status);
    }
}

fn host_error(e: VoiceError) -> HostError {
    match e {
        VoiceError::Refused(Refusal::NotConnected) => HostError::NotConnected,
        VoiceError::Refused(Refusal::Busy) => HostError::Busy,
        VoiceError::Refused(Refusal::Settling) => HostError::Settling,
        VoiceError::Refused(Refusal::NoPath) => HostError::Refused(NO_SCO_PATH),
        VoiceError::Stopped => HostError::NoAnswer,
    }
}

impl StackHost {
    fn voice(&self, call: impl FnOnce() -> Result<(), VoiceError>) -> Result<(), HostError> {
        if !self.voice.enabled {
            return Err(HostError::NotEnabled);
        }
        call().map_err(host_error)
    }
}

impl Voice for StackHost {
    fn voice_start(&self, tx: Box<dyn VoiceTx>, rx: Box<dyn VoiceRx>, _as_call: bool) -> Result<(), HostError> {
        // The emulator transport has no SCO call state to present; `_as_call`
        // (the codec tester's virtual call) is a no-op here.
        let max = Some(self.voice.max_codec.load(Ordering::Relaxed)).filter(|&c| c != 0);
        self.voice(|| self.stack.start_voice(Box::new(Ends { tx, rx }), max))
    }

    fn voice_codec(&self, max: Option<u8>) {
        let new = max.unwrap_or(0);
        if self.voice.max_codec.swap(new, Ordering::Relaxed) != new {
            let name = max.map_or("Auto".to_owned(), |m| format!("{} at most", bt_stack::codec_name(m)));
            tracing::info!("HFP: voice codec {name}");
        }
    }

    fn voice_enabled(&self) -> bool {
        self.voice.enabled
    }

    fn voice_check(&self) -> Result<(), HostError> {
        self.voice(|| self.stack.check_voice())
    }

    fn voice_attach(&self, tx: Box<dyn VoiceTx>, rx: Box<dyn VoiceRx>) -> Result<(), HostError> {
        self.voice(|| self.stack.attach_voice(Box::new(Ends { tx, rx })))
    }

    fn voice_stop(&self) -> Result<(), HostError> {
        self.voice(|| self.stack.stop_voice())
    }
}

/// A codec's name for the core; None for one it does not know
fn codec_key(codec: &u8) -> Option<&'static str> {
    match codec {
        1 => Some("cvsd"),
        2 => Some("msbc"),
        3 => Some("lc3_swb"),
        _ => None,
    }
}

impl Shared {
    /// On the stack's thread
    pub(crate) fn on_hfp(&self, event: &HfpEvent) {
        let voice = |event| self.send(HostEvent::Voice(event));
        let battery = |percent| self.send(HostEvent::Battery(percent));
        match event {
            HfpEvent::Opening => tracing::info!("HFP: opening the service level connection"),
            HfpEvent::Up { codecs } => {
                tracing::info!("HFP: service level connection established");
                let codecs: Vec<&'static str> = codecs.iter().filter_map(codec_key).collect();
                tracing::info!("HFP: the headphones' voice codecs: {}", codecs.join(", "));
                self.send(HostEvent::VoiceCodecs(codecs));
            }
            HfpEvent::Failed { status, refused } => {
                tracing::info!("HFP: service level connection failed (0x{status:02x})");
                if *refused {
                    tracing::info!("HFP: refused by the headphones (another device may hold HFP): battery unknown");
                    self.send(HostEvent::BatteryRefused);
                }
            }
            HfpEvent::Released => tracing::info!("HFP: service level connection released"),
            HfpEvent::Battery(percent) => {
                tracing::info!("HFP: battery level {percent}% (HF indicator)");
                battery(*percent);
            }
            // 0 is up to 10 %, 9 above 90 %
            HfpEvent::AppleBattery(level) => {
                let percent = (level + 1) * 10;
                tracing::info!("HFP: battery level {level} of 0-9 = {percent}% (Apple accessory)");
                battery(percent);
            }
            // Told only when it changes the volume
            HfpEvent::SpeakerGain(gain) => {
                let volume = volume_of(*gain);
                tracing::info!("HFP: headphones' speaker gain {gain} = volume {volume}");
                self.volume.store(volume.into(), Ordering::Release);
                self.send(HostEvent::Volume(volume));
            }
            HfpEvent::MicrophoneGain(gain) => tracing::info!("HFP: headphones' microphone gain {gain}"),
            HfpEvent::AudioUp { codec, handle, link, .. } => voice(VoiceEvent::Established {
                codec: *codec,
                sco_handle: *handle,
                rx_len: link.rx_len,
                tx_len: link.tx_len,
            }),
            HfpEvent::AudioFailed(status) => voice(VoiceEvent::Failed { status: *status }),
            HfpEvent::AudioReleased => voice(VoiceEvent::Released),
        }
    }
}
