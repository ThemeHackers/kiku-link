//! The headset microphone's voice link (HFP audio): the role [`Voice`], the
//! ends of the link's payloads the caller gives it, its events and errors.

/// Headset mode of a stream (the profile's `headset_mic`, developer mode)
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum HeadsetMic {
    #[default]
    Off,
    /// The voice link for as long as the stream runs
    On,
    /// The microphone only while an application records from the
    /// microphone output's capture side: classic devices open the voice
    /// link (full-quality A2DP otherwise), LE Audio sets the stream up
    /// again in the conversational configuration (the media one otherwise)
    Auto,
}

impl HeadsetMic {
    /// "off" | "on" | "auto"; anything else is off
    pub fn parse(s: &str) -> HeadsetMic {
        match s {
            "on" => HeadsetMic::On,
            "auto" => HeadsetMic::Auto,
            _ => HeadsetMic::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            HeadsetMic::Off => "off",
            HeadsetMic::On => "on",
            HeadsetMic::Auto => "auto",
        }
    }

    /// Not off: the stack offers voice, the profile's output is needed
    pub fn is_on(self) -> bool {
        self != HeadsetMic::Off
    }
}

/// The status of [`VoiceEvent::Failed`] and [`HostError::Refused`] when the
/// transport or the controller cannot carry SCO for the link
pub const NO_SCO_PATH: u8 = 0xFF;

/// What happens to the HFP audio connection (the stack's event)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceEvent {
    /// The audio connection is up: the negotiated codec (HFP codec id: 1
    /// CVSD, 2 mSBC, 3 LC3-SWB), the SCO handle, and the packet lengths
    /// of the (e)SCO link over the air (0 for SCO)
    Established { codec: u8, sco_handle: u16, rx_len: u16, tx_len: u16 },
    /// The audio connection went down (asked for, or by the headphones)
    Released,
    /// The audio connection could not be opened (HCI or stack status), or
    /// SCO cannot flow on it ([`NO_SCO_PATH`], or the status of the sends
    /// that kept failing): closed already when it was asked for, otherwise
    /// the caller closes it
    Failed { status: u8 },
}

/// Payload bytes to send, on the stack's thread
pub trait VoiceTx: Send {
    /// Fills `out` completely (the SCO payload of one packet)
    fn fill(&mut self, out: &mut [u8]);
    /// The last `len` bytes filled were not sent (the send failed): the
    /// byte stream on the link is that much shorter
    fn unsent(&mut self, _len: usize) {}
}

/// Received payloads, on the stack's thread
pub trait VoiceRx: Send {
    /// One SCO packet's payload; `status` is the HCI packet status flag (0
    /// correctly received, 1 possibly invalid, 2 no data, 3 partially lost)
    fn packet(&mut self, payload: &[u8], status: u8);
}

/// Why a voice request failed
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostError {
    /// The stack was set up without voice (the headset microphone off)
    NotEnabled,
    /// No HFP service level connection (yet)
    NotConnected,
    /// An audio connection is already open or being opened
    Busy,
    /// The service level connection is too fresh, or the headphones are
    /// still sending commands: ask again shortly
    Settling,
    /// The stack refused the request (its status), or [`NO_SCO_PATH`]
    Refused(u8),
    /// The stack did not answer
    NoAnswer,
}

/// The headset microphone's voice link (HFP) with the device being
/// streamed to. The payloads are what goes over HCI; the codec is the
/// caller's business. The calls answer within a few seconds.
pub trait Voice: Send + Sync {
    /// Opens the HFP audio connection on the current service level
    /// connection. `tx` supplies payload bytes on the stack's thread, `rx`
    /// receives payloads there, from [`VoiceEvent::Established`] until
    /// [`VoiceEvent::Released`] or [`Voice::voice_stop`]. The result of the
    /// connection comes as an event of the stack. `as_call` presents a
    /// virtual active call once the audio connection is up, so the headset
    /// enters call mode and plays the SCO downlink (the codec tester's voice
    /// test); normal headset-mic use passes false.
    fn voice_start(&self, tx: Box<dyn VoiceTx>, rx: Box<dyn VoiceRx>, as_call: bool) -> Result<(), HostError>;

    /// The best voice codec the next audio connections may use (HFP codec
    /// id: 1 CVSD, 2 mSBC, 3 LC3-SWB; None: Auto, the best both sides
    /// have). One the headphones lack falls back to the next lower one; an
    /// audio connection open now keeps its codec.
    fn voice_codec(&self, max: Option<u8>);

    /// The stack was started with HFP audio
    fn voice_enabled(&self) -> bool;

    /// What [`Voice::voice_start`] would answer now, without opening
    /// anything: Ok when the audio connection can be asked for; Refused
    /// when the controller cannot carry SCO over the transport
    fn voice_check(&self) -> Result<(), HostError>;

    /// Takes over an audio connection the headphones opened themselves
    /// ([`VoiceEvent::Established`] with [`Voice::voice_start`] answering
    /// Busy): `tx` and `rx` carry it from now on. NotConnected when none is
    /// open, Busy when it already has its `tx` / `rx`, Refused when SCO
    /// cannot flow on it.
    fn voice_attach(&self, tx: Box<dyn VoiceTx>, rx: Box<dyn VoiceRx>) -> Result<(), HostError>;

    /// Closes the HFP audio connection (if any); `tx` and `rx` are dropped on
    /// the stack's thread. [`VoiceEvent::Released`] follows (at once when
    /// the stack refuses the release).
    fn voice_stop(&self) -> Result<(), HostError>;

    /// Sets the HFP microphone gain (`+VGM`, `0..=15`).
    fn set_mic_gain(&self, _gain: u8) {}
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    type Ends = (Box<dyn VoiceTx>, Box<dyn VoiceRx>);

    /// A host with no stack behind it: a link that is up once started, and
    /// carries one packet each way per [`Fake::air`]
    #[derive(Default)]
    struct Fake {
        link: Mutex<Option<Ends>>,
        codec: Mutex<Option<u8>>,
    }

    impl Fake {
        fn air(&self, len: usize) {
            if let Some((tx, rx)) = self.link.lock().unwrap().as_mut() {
                let mut out = vec![0; len];
                tx.fill(&mut out);
                rx.packet(&out, 0);
            }
        }
    }

    impl Voice for Fake {
        fn voice_start(&self, tx: Box<dyn VoiceTx>, rx: Box<dyn VoiceRx>, _as_call: bool) -> Result<(), HostError> {
            self.voice_check()?;
            *self.link.lock().unwrap() = Some((tx, rx));
            Ok(())
        }

        fn voice_codec(&self, max: Option<u8>) {
            *self.codec.lock().unwrap() = max;
        }

        fn voice_enabled(&self) -> bool {
            true
        }

        fn voice_check(&self) -> Result<(), HostError> {
            if self.link.lock().unwrap().is_some() { Err(HostError::Busy) } else { Ok(()) }
        }

        fn voice_attach(&self, _: Box<dyn VoiceTx>, _: Box<dyn VoiceRx>) -> Result<(), HostError> {
            Err(HostError::NotConnected)
        }

        fn voice_stop(&self) -> Result<(), HostError> {
            self.link.lock().unwrap().take().map(|_| ()).ok_or(HostError::NotConnected)
        }
    }

    struct Tone;
    impl VoiceTx for Tone {
        fn fill(&mut self, out: &mut [u8]) {
            out.fill(7);
        }
    }
    struct Heard(std::sync::mpsc::Sender<Vec<u8>>);
    impl VoiceRx for Heard {
        fn packet(&mut self, payload: &[u8], _: u8) {
            let _ = self.0.send(payload.to_vec());
        }
    }

    #[test]
    fn a_voice_link_runs_over_a_host_without_a_stack() {
        let fake = Fake::default();
        let host: &dyn Voice = &fake;
        let (tx, heard) = std::sync::mpsc::channel();
        host.voice_codec(Some(2));
        assert_eq!(host.voice_start(Box::new(Tone), Box::new(Heard(tx.clone())), false), Ok(()));
        assert_eq!(host.voice_start(Box::new(Tone), Box::new(Heard(tx)), false), Err(HostError::Busy));
        fake.air(4);
        assert_eq!(heard.recv().unwrap(), [7; 4]);
        assert_eq!(host.voice_stop(), Ok(()));
        // The ends are dropped with the link
        assert!(heard.recv().is_err());
        assert_eq!(*fake.codec.lock().unwrap(), Some(2));
    }
}
