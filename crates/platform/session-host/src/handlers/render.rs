//! Group `render` in the agent: one [`Renderer`] per open channel, all
//! stopped when the connection ends. The local host runs the same
//! [`Renderer`] in the core's own process.
//!
//! The outputs: [`RenderTarget::Discard`]; [`RenderTarget::Endpoint`],
//! `audio_render`'s renderer (its own thread "voice-render" with the COM
//! apartment, MMCSS, the prefill and the drift control beside WASAPI), fed
//! through its lock-free queue; [`RenderTarget::Wav`], `audio_render`'s WAV
//! writer; [`RenderTarget::Signal`], `audio_render`'s signal player.

use std::collections::HashMap;

use audio_capture::Link;
use serde_json::Value;

use crate::host::render::Request;
/// The local host runs the same one in the core's own process
pub use crate::host::render::renderer::Renderer;
use crate::wire::{ErrorCode, WireError, decode, reply};
use crate::{AgentContext, Handler};

/// Channels one core may have open at once
const MAX_CHANNELS: usize = 8;
pub(crate) fn new(_ctx: AgentContext) -> Box<dyn Handler> {
    Box::new(Renders::default())
}

#[derive(Default)]
struct Renders {
    channels: HashMap<u64, Renderer>,
}

impl Handler for Renders {
    fn request(&mut self, body: Value) -> Result<Value, WireError> {
        match decode(body)? {
            Request::Open { channel, name, format, target } => {
                if self.channels.len() >= MAX_CHANNELS && !self.channels.contains_key(&channel) {
                    return Err(WireError::new(ErrorCode::Busy, "too many render channels"));
                }
                if !audio_capture::valid_channel(&name) {
                    return Err(WireError::new(ErrorCode::BadRequest, "not a channel name"));
                }
                self.channels.remove(&channel);
                let link = Link::open(&name).map_err(|e| WireError::new(ErrorCode::Failed, format!("ring: {e}")))?;
                let renderer = Renderer::start(link, format, &target).map_err(|e| {
                    tracing::warn!("render: a channel's output did not open ({})", e.message);
                    WireError::failed(e.message, &e.full)
                })?;
                self.channels.insert(channel, renderer);
                tracing::info!("render: channel opened ({} open)", self.channels.len());
                reply(())
            }
            Request::Stats { channel } => match self.channels.get(&channel) {
                Some(r) => reply(r.stats()),
                None => Err(WireError::new(ErrorCode::Failed, "no such channel")),
            },
            Request::Close { channel } => {
                if let Some(r) = self.channels.remove(&channel) {
                    let s = r.stats();
                    drop(r);
                    tracing::info!(
                        "render: channel closed, {} record(s) read ({} open)",
                        s.records,
                        self.channels.len()
                    );
                }
                reply(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::render::renderer::{FNV_OFFSET, fnv1a};
    use crate::host::render::{RenderStats, RenderTarget};
    use audio_capture::{Format, SampleFormat};
    use audio_render::RenderError;
    use pcm_link::{Kind, LOST_UNKNOWN};
    use std::time::{Duration, Instant};

    const FORMAT: Format = Format { sample_rate: 16_000, channels: 1, sample_format: SampleFormat::I16 };

    #[test]
    fn the_handler_serves_channels() {
        let mut h = new(AgentContext::detached());
        let (_, name) = crate::hub::new_channel();
        let link = Link::create(&name, 64 << 10).unwrap();
        let open = Request::Open { channel: 3, name, format: FORMAT, target: RenderTarget::Discard };
        h.request(serde_json::to_value(open).unwrap()).unwrap();
        let mut w = pcm_link::Writer::new(link);
        assert!(w.push(Kind::Audio, 2, 0, &[1, 2, 3, 4]));
        let stats = |h: &mut Box<dyn Handler>| -> RenderStats {
            serde_json::from_value(h.request(serde_json::to_value(Request::Stats { channel: 3 }).unwrap()).unwrap())
                .unwrap()
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while stats(&mut h).records == 0 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(stats(&mut h).checksum, fnv1a(FNV_OFFSET, &[1, 2, 3, 4]));
        h.request(serde_json::to_value(Request::Close { channel: 3 }).unwrap()).unwrap();
        let err = h.request(serde_json::to_value(Request::Stats { channel: 3 }).unwrap()).unwrap_err();
        assert_eq!(err.code, ErrorCode::Failed);
        let bad = Request::Open { channel: 4, name: "x/y".into(), format: FORMAT, target: RenderTarget::Discard };
        assert_eq!(h.request(serde_json::to_value(bad).unwrap()).unwrap_err().code, ErrorCode::BadRequest);
    }

    fn open(
        h: &mut Box<dyn Handler>,
        channel: u64,
        name: &str,
        format: Format,
        target: RenderTarget,
    ) -> Result<Value, WireError> {
        h.request(serde_json::to_value(Request::Open { channel, name: name.into(), format, target }).unwrap())
    }

    #[test]
    fn a_wav_target_gets_every_sample_and_is_finished_at_close() {
        let path = std::env::temp_dir().join(format!("session-host-render-{}.wav", std::process::id()));
        let mut h = new(AgentContext::detached());
        let (_, name) = crate::hub::new_channel();
        let link = Link::create(&name, 64 << 10).unwrap();
        open(&mut h, 1, &name, FORMAT, RenderTarget::Wav { path: path.clone() }).unwrap();
        let mut w = pcm_link::Writer::new(link);
        let pcm: Vec<i16> = (0..1600).map(|i| (i * 13) as i16).collect();
        let mut bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
        assert!(w.push(Kind::Audio, 1600, 0, &bytes));
        assert!(w.push(Kind::Silence, 160, 0, &[]));
        assert!(w.push(Kind::Discontinuity, 0, LOST_UNKNOWN, &[]));
        // Closed at once: what was pushed is still written
        h.request(serde_json::to_value(Request::Close { channel: 1 }).unwrap()).unwrap();
        let data = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        bytes.extend([0; 320]);
        assert_eq!(&data[44..], &bytes[..]);
        assert_eq!(u32::from_le_bytes(data[24..28].try_into().unwrap()), 16_000);
    }

    #[test]
    fn a_missing_endpoint_fails_with_its_error_and_no_id_in_the_message() {
        let mut h = new(AgentContext::detached());
        let (_, name) = crate::hub::new_channel();
        let _link = Link::create(&name, 64 << 10).unwrap();
        let id = "{0.0.0.00000000}.{00000000-0000-0000-0000-000000000000}";
        let target = RenderTarget::Endpoint { device_id: id.into(), prefill_ms: 40 };
        let err = open(&mut h, 1, &name, FORMAT, target).unwrap_err();
        assert_eq!(err.code, ErrorCode::Failed);
        assert!(!err.message.contains(id), "{}", err.message);
        let full = err.detail_as::<String>().unwrap();
        assert_eq!(full, RenderError::DeviceNotFound(id.into()).to_string());
    }

    #[test]
    fn pcm_targets_take_mono_or_stereo_16_bit_only() {
        let mut h = new(AgentContext::detached());
        let (_, name) = crate::hub::new_channel();
        let _link = Link::create(&name, 64 << 10).unwrap();
        let three = Format { channels: 3, ..FORMAT };
        let path = std::env::temp_dir().join(format!("session-host-render-three-{}.wav", std::process::id()));
        let err = open(&mut h, 1, &name, three, RenderTarget::Wav { path: path.clone() }).unwrap_err();
        assert_eq!(err.message, "a WAV file takes mono or stereo 16-bit PCM");
        assert!(!path.exists());
        let target = RenderTarget::Endpoint { device_id: String::new(), prefill_ms: 40 };
        let float = Format { channels: 2, sample_format: SampleFormat::F32, ..FORMAT };
        let err = open(&mut h, 1, &name, float, target).unwrap_err();
        assert_eq!(err.message, "an endpoint takes mono or stereo 16-bit PCM");
    }

    #[test]
    fn a_stereo_wav_target_gets_both_channels() {
        let path = std::env::temp_dir().join(format!("session-host-render-stereo-{}.wav", std::process::id()));
        let mut h = new(AgentContext::detached());
        let (_, name) = crate::hub::new_channel();
        let link = Link::create(&name, 64 << 10).unwrap();
        let stereo = Format { sample_rate: 48_000, channels: 2, sample_format: SampleFormat::I16 };
        open(&mut h, 1, &name, stereo, RenderTarget::Wav { path: path.clone() }).unwrap();
        let mut w = pcm_link::Writer::new(link);
        assert!(w.push(Kind::Audio, 2, 0, &[1, 0, 2, 0, 3, 0, 4, 0]));
        h.request(serde_json::to_value(Request::Close { channel: 1 }).unwrap()).unwrap();
        let data = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(u16::from_le_bytes(data[22..24].try_into().unwrap()), 2);
        assert_eq!(&data[44..], &[1, 0, 2, 0, 3, 0, 4, 0]);
    }
}
