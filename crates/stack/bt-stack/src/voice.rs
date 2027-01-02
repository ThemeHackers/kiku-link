//! The voice link: the calls, and its data between the engine and the
//! application

use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use bt_engine::hfp::{HfpEvent, Refusal};
use bt_engine::{Engine, Time};
use bt_proto::hci::LinkType;

use crate::{Message, Stack};

/// The thread answers at once
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// The data of a voice link, as it goes over HCI. Called on the stack's
/// thread: it must not wait.
pub trait VoiceData: Send {
    /// Fills `out` completely, one packet's data
    fn fill(&mut self, out: &mut [u8]);
    /// One packet's data; `status`: 0 correct, 1 may be wrong, 2 nothing
    /// received, 3 partly lost
    fn received(&mut self, data: &[u8], status: u8);
}

/// Why a call did not do what it was asked for
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceError {
    Refused(Refusal),
    /// The stack does not run (any more)
    Stopped,
}

type Reply = Sender<Result<(), Refusal>>;

pub enum Request {
    Check(Reply),
    Start { data: Box<dyn VoiceData>, max_codec: Option<u8>, reply: Reply },
    Attach { data: Box<dyn VoiceData>, reply: Reply },
    Stop(Reply),
}

impl Stack {
    fn ask_voice(&self, request: impl FnOnce(Reply) -> Request) -> Result<(), VoiceError> {
        let (reply, answer) = mpsc::channel();
        self.messages.send(Message::Voice(request(reply))).map_err(|_| VoiceError::Stopped)?;
        answer.recv_timeout(ANSWER_TIMEOUT).map_err(|_| VoiceError::Stopped)?.map_err(VoiceError::Refused)
    }

    /// Whether [`Stack::start_voice`] would open a voice link now
    pub fn check_voice(&self) -> Result<(), VoiceError> {
        self.ask_voice(Request::Check)
    }

    /// Opens the voice link to the stream's headphones, with codecs up to
    /// `max_codec`. The observer is told how it went
    /// ([`HfpEvent::AudioUp`], [`HfpEvent::AudioFailed`]), and of its end.
    pub fn start_voice(&self, data: Box<dyn VoiceData>, max_codec: Option<u8>) -> Result<(), VoiceError> {
        self.ask_voice(|reply| Request::Start { data, max_codec, reply })
    }

    /// Takes over a voice link the headphones opened. Busy: it has its data
    /// already.
    pub fn attach_voice(&self, data: Box<dyn VoiceData>) -> Result<(), VoiceError> {
        self.ask_voice(|reply| Request::Attach { data, reply })
    }

    /// Closes the voice link, if there is one: [`HfpEvent::AudioReleased`]
    /// follows. Its data is dropped at once.
    pub fn stop_voice(&self) -> Result<(), VoiceError> {
        self.ask_voice(Request::Stop)
    }
}

/// The microphone's gain on every voice link: the headphones' own is often
/// low, and nothing else raises the level on its way to an application
/// (#86)
const MICROPHONE_GAIN: u8 = 15;

/// A volume (0 to 127) as the gain headphones play the voice link at (0 to
/// 15): the volume of the stream does not reach it
pub fn gain_of(volume: u8) -> u8 {
    ((u32::from(volume.min(127)) * 15 + 63) / 127) as u8
}

/// ... and back
pub fn volume_of(gain: u8) -> u8 {
    ((u32::from(gain.min(15)) * 127 + 7) / 15) as u8
}

/// "CVSD", "mSBC", "LC3-SWB"
pub fn codec_name(codec: u8) -> &'static str {
    match codec {
        1 => "CVSD",
        2 => "mSBC",
        3 => "LC3-SWB",
        _ => "unknown",
    }
}

#[derive(Default)]
pub struct Voice {
    data: Option<Box<dyn VoiceData>>,
    up: bool,
    /// The stream's, as last asked for or told
    volume: Option<u8>,
    sent: u64,
    errors: u64,
    received: u64,
    buf: Vec<u8>,
}

impl Voice {
    pub fn on_request(&mut self, now: Time, engine: &mut Engine, request: Request) {
        let _ = match request {
            Request::Check(reply) => reply.send(engine.check_audio(now)),
            Request::Start { data, max_codec, reply } => {
                let result = engine.start_audio(now, max_codec);
                if result.is_ok() {
                    tracing::info!("HFP: opening the audio connection");
                    self.data = Some(data);
                }
                reply.send(result)
            }
            Request::Attach { data, reply } => reply.send(if !self.up {
                Err(Refusal::NotConnected)
            } else if self.data.is_some() {
                Err(Refusal::Busy)
            } else {
                tracing::info!("HFP: taking over the audio connection the headphones opened");
                self.data = Some(data);
                Ok(())
            }),
            Request::Stop(reply) => {
                self.data = None;
                if engine.stop_audio(now) {
                    tracing::info!("HFP: closing the audio connection");
                }
                reply.send(Ok(()))
            }
        };
    }

    /// The volume the headphones have or are given now
    pub fn on_volume(&mut self, now: Time, engine: &mut Engine, volume: u8) {
        let before = self.volume.replace(volume).map(gain_of);
        if self.up && before != Some(gain_of(volume)) {
            engine.set_speaker_gain(now, gain_of(volume));
        }
    }

    /// The headphones changed the gain of the voice link, with their
    /// buttons: the volume it means, if it is another one. The stream comes
    /// back with it.
    pub fn on_gain(&mut self, gain: u8) -> Option<u8> {
        if !self.up || self.volume.map(gain_of) == Some(gain) {
            return None;
        }
        self.volume = Some(volume_of(gain));
        self.volume
    }

    pub fn on_event(&mut self, now: Time, engine: &mut Engine, event: &HfpEvent) {
        match event {
            HfpEvent::AudioUp { codec, handle, link, packet_types, packet_len, .. } => {
                (self.up, self.sent, self.errors, self.received) = (true, 0, 0, 0);
                tracing::info!(
                    "HFP: audio connection established, codec {} ({codec}), SCO handle 0x{handle:04x}, packet types 0x{packet_types:04x}, air rx {} / tx {} bytes, HCI packet {packet_len} bytes",
                    codec_name(*codec),
                    link.rx_len,
                    link.tx_len
                );
                // To tell a link that sounds bad from one that does not
                tracing::info!(
                    "SCO link: {}, interval {} slots, retransmission window {} slots, rx {} / tx {} bytes, air mode {}",
                    if link.link_type == LinkType::Esco { "eSCO" } else { "SCO" },
                    link.interval,
                    link.window,
                    link.rx_len,
                    link.tx_len,
                    link.air_mode
                );
                if self.data.is_none() {
                    tracing::info!("HFP: audio connection opened by the headphones, nothing to send");
                }
                if let Some(volume) = self.volume {
                    engine.set_speaker_gain(now, gain_of(volume));
                }
                engine.set_microphone_gain(now, MICROPHONE_GAIN);
            }
            HfpEvent::AudioFailed(status) => {
                tracing::info!("HFP: audio connection failed (0x{status:02x})");
                self.end();
            }
            HfpEvent::AudioReleased => {
                tracing::info!(
                    "HFP: audio connection released ({} SCO packets sent, {} send errors, {} received)",
                    self.sent,
                    self.errors,
                    self.received
                );
                self.end();
            }
            _ => {}
        }
    }

    pub fn is_up(&self) -> bool {
        self.up
    }

    /// The link is gone, and so is its data
    pub fn end(&mut self) {
        self.data = None;
        self.up = false;
    }

    /// The next packet, if one is due and there is something to send
    pub fn packet(&mut self, engine: &mut Engine) -> Option<Vec<u8>> {
        let data = self.data.as_mut()?;
        let room = engine.sco_room()?;
        self.buf.resize(room, 0);
        data.fill(&mut self.buf);
        engine.sco_packet(&self.buf)
    }

    pub fn on_sent(&mut self, taken: bool) {
        *(if taken { &mut self.sent } else { &mut self.errors }) += 1;
    }

    pub fn on_received(&mut self, engine: &mut Engine, packet: &[u8]) {
        let Some((status, payload)) = engine.handle_sco(packet) else { return };
        self.received += 1;
        if let Some(data) = &mut self.data {
            data.received(payload, status);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_and_gains() {
        assert_eq!((gain_of(0), gain_of(64), gain_of(127), gain_of(255)), (0, 8, 15, 15));
        assert_eq!((volume_of(0), volume_of(15), volume_of(99)), (0, 127, 127));
        // The gain the headphones told is not told back to them as another
        assert!((0..=15).all(|g| gain_of(volume_of(g)) == g));
    }

    #[test]
    fn the_headphones_gain_counts_on_the_voice_link_only() {
        let mut v = Voice { volume: Some(64), ..Voice::default() };
        assert_eq!(v.on_gain(3), None);
        v.up = true;
        assert_eq!(v.on_gain(8), None);
        assert_eq!(v.on_gain(3), Some(volume_of(3)));
        assert_eq!(v.on_gain(3), None);
    }
}
