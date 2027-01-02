//! What plays to BlueCaster's own microphone, on which applications record
//! the headphones' ([`audio_devices::OwnMicrophone`]), and whether one does.
//!
//! The voice reaches the microphone through [`audio_render::VoiceFeed`], which
//! follows its clock.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use audio_devices::{OWN_MICROPHONE, OWN_MICROPHONE_RATE, OwnMicrophone, Played};
use audio_render::{PcmProducer, RenderCounters, RenderStats, VoiceFeed, pcm_channel};

/// How often a microphone that went away with PipeWire is asked for again
const AGAIN: Duration = Duration::from_secs(1);

/// `device_id` is BlueCaster's own microphone
pub(crate) fn is_own(device_id: &str) -> bool {
    device_id == OWN_MICROPHONE
}

/// The voice of a pair of headphones, playing to the own microphone
pub(crate) struct Voice {
    producer: Option<PcmProducer>,
    counters: RenderCounters,
    // Its drop waits for nothing: the microphone goes on without the voice
    played: Played,
}

impl Voice {
    /// For mono PCM at `rate` Hz, `prefill_ms` of which wait before it plays
    pub(crate) fn open(rate: u32, prefill_ms: u32) -> Result<Voice, String> {
        let microphone = OwnMicrophone::hold().map_err(|e| e.to_string())?;
        let rate = rate.max(1);
        let prefill = (rate as usize * prefill_ms as usize / 1000).max(1);
        // Room for the prefill and generous jitter on top
        let (producer, consumer) = pcm_channel((prefill * 4).max(rate as usize / 4));
        let counters = consumer.counters();
        let mut feed = VoiceFeed::new(consumer, rate, prefill, OWN_MICROPHONE_RATE);
        let played = microphone.play(move |samples| feed.fill(samples));
        tracing::info!("voice link: playing to the own microphone, {rate} Hz, prefill {prefill_ms} ms");
        Ok(Voice { producer: Some(producer), counters, played })
    }

    /// The queue's end for the voice, once
    pub(crate) fn producer(&mut self) -> Option<PcmProducer> {
        self.producer.take()
    }

    pub(crate) fn ended(&self) -> Option<String> {
        self.played.microphone().ended().then(|| "PipeWire stopped".to_owned())
    }

    pub(crate) fn stats(&self) -> RenderStats {
        self.counters.stats()
    }
}

/// Whether an application records from the own microphone, which is there
/// for as long as this is: an application can only record from a device that
/// exists.
pub(crate) struct Recorded(Mutex<Held>);

struct Held {
    microphone: Option<OwnMicrophone>,
    tried: Instant,
}

impl Recorded {
    pub(crate) fn new() -> Recorded {
        Recorded(Mutex::new(Held { microphone: hold(), tried: Instant::now() }))
    }

    pub(crate) fn active(&self) -> bool {
        let mut held = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if held.microphone.as_ref().is_none_or(OwnMicrophone::ended) && held.tried.elapsed() >= AGAIN {
            held.microphone = hold();
            held.tried = Instant::now();
        }
        held.microphone.as_ref().is_some_and(OwnMicrophone::recorded)
    }
}

/// None without PipeWire, which may come back
fn hold() -> Option<OwnMicrophone> {
    let held = OwnMicrophone::hold();
    if let Err(e) = &held {
        tracing::debug!("voice link: the own microphone is not there: {e}");
    }
    held.ok()
}

// With PipeWire: tests/pipewire.rs. The clock: audio-render's voice_feed.rs
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_own_microphone_is_the_own_one() {
        assert!(is_own(OWN_MICROPHONE) && !is_own("") && !is_own("a-device"));
    }
}
