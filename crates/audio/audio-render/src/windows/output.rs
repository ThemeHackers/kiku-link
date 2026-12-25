//! The WASAPI side of the renders: the streams, and the threads that open and
//! feed them. A child module of `render`, whose queues it reads.

use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use wasapi::{AudioClient, AudioRenderClient, DeviceEnumerator, Direction, Handle, SampleType, StreamMode, WaveFormat};
use win_sys::audio_policy::ComApartment;

use super::{
    Endpoint, Feeder, LOG_TARGET, Layout, PcmConsumer, RenderError, Shared, StereoFrame, StereoPlayout, place_stereo,
    upmix,
};

/// The stream buffer asked for (100 ns units); the engine period decides
/// how much is written per event, normally 10 ms
const BUFFER_HNS: i64 = 200_000;
/// Used when the client cannot tell its period
const DEFAULT_PERIOD: Duration = Duration::from_millis(10);
/// Longest wait for the device's event, so `stop` is seen
const WAIT_MS: u32 = 100;
const AUDCLNT_E_DEVICE_INVALIDATED: u32 = 0x8889_0004;

impl RenderError {
    pub(crate) fn from_wasapi(context: &'static str, e: wasapi::WasapiError) -> RenderError {
        match e {
            wasapi::WasapiError::Windows(w) => {
                RenderError::Windows { context, hresult: w.code().0 as u32, message: w.message() }
            }
            other => RenderError::Wasapi { context, message: other.to_string() },
        }
    }
}

/// The WASAPI stream, created and used on the render thread only
struct Wasapi {
    client: AudioClient,
    render: AudioRenderClient,
    event: Handle,
    /// The stream's channels and where the mono sample goes
    layout: Layout,
    bytes: Vec<u8>,
}

const SPEAKER_FRONT_LEFT: u32 = 0x1;
const SPEAKER_FRONT_RIGHT: u32 = 0x2;
const SPEAKER_FRONT_CENTER: u32 = 0x4;

impl Endpoint for Wasapi {
    fn wait_space(&mut self) -> Result<usize, RenderError> {
        // A timeout is not an error: `stop` is checked by the caller
        if self.event.wait_for_event(WAIT_MS).is_err() {
            return Ok(0);
        }
        self.client
            .get_available_space_in_frames()
            .map(|n| n as usize)
            .map_err(|e| RenderError::from_wasapi("GetCurrentPadding", e))
    }

    fn write(&mut self, frames: &[i16]) -> Result<(), RenderError> {
        upmix(frames, &self.layout, &mut self.bytes);
        self.render
            .write_to_device(frames.len(), &self.bytes, None)
            .map_err(|e| RenderError::from_wasapi("writing to the audio output", e))
    }
}

fn open_stream(device_id: &str, rate: u32) -> Result<(Wasapi, Duration, String), RenderError> {
    let enumerator = DeviceEnumerator::new().map_err(|e| RenderError::from_wasapi("device enumerator", e))?;
    let device = if device_id.is_empty() {
        enumerator.get_default_device(&Direction::Render).map_err(|_| RenderError::NoDevice)?
    } else {
        enumerator.get_device(device_id).map_err(|_| RenderError::DeviceNotFound(device_id.to_owned()))?
    };
    if device.get_direction() != Direction::Render {
        return Err(RenderError::DeviceNotFound(device_id.to_owned()));
    }
    let name = device.get_friendlyname().unwrap_or_default();
    let activate = || device.get_iaudioclient().map_err(|e| RenderError::from_wasapi("activating the audio client", e));
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: BUFFER_HNS };
    // The device's own channels and positions, filled by `upmix`. A mono
    // stream with the wasapi crate's default mask (front left) reached
    // only the left channel of a stereo cable (#86)
    let mut client = activate()?;
    let mix = client.get_mixformat().ok();
    let (channels, mask) = mix.as_ref().map_or((2, SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT), |m| {
        (usize::from(m.get_nchannels()), m.get_dwchannelmask())
    });
    let mut layout = Layout::for_device(channels);
    let wave = WaveFormat::new(16, 16, &SampleType::Int, rate as usize, layout.channels, Some(mask));
    if let Err(e) = client.initialize_client(&wave, &Direction::Render, &mode) {
        tracing::debug!(target: LOG_TARGET,
            "voice link: {} ch mask 0x{mask:x} refused ({}), trying mono",
            layout.channels,
            RenderError::from_wasapi("initializing the audio output", e)
        );
        client = activate()?;
        layout = Layout::mono();
        let wave = WaveFormat::new(16, 16, &SampleType::Int, rate as usize, 1, Some(SPEAKER_FRONT_CENTER));
        client
            .initialize_client(&wave, &Direction::Render, &mode)
            .map_err(|e| RenderError::from_wasapi("initializing the audio output", e))?;
    }
    let event = client.set_get_eventhandle().map_err(|e| RenderError::from_wasapi("SetEventHandle", e))?;
    let render =
        client.get_audiorenderclient().map_err(|e| RenderError::from_wasapi("GetService(IAudioRenderClient)", e))?;
    let period = client
        .get_device_period()
        .ok()
        .and_then(|(default, _min)| u64::try_from(default).ok())
        .filter(|&hns| hns > 0)
        .map(|hns| Duration::from_nanos(hns * 100))
        .unwrap_or(DEFAULT_PERIOD);
    tracing::debug!(target: LOG_TARGET,
        "voice link: render client for \u{201C}{name}\u{201D}: {rate} Hz i16 {} ch, mono on {:?} (converted by \
         Windows), buffer {:?} frames, period {:.2} ms",
        layout.channels,
        layout.targets,
        client.get_buffer_size().ok(),
        period.as_secs_f64() * 1000.0
    );
    Ok((Wasapi { client, render, event, layout, bytes: Vec::new() }, period, name))
}

pub(super) fn voice_thread(
    device_id: &str,
    rate: u32,
    prefill: usize,
    mut queue: PcmConsumer,
    ready: mpsc::SyncSender<Result<(), RenderError>>,
    shared: Arc<Shared>,
) {
    let _com = match ComApartment::init_mta() {
        Ok(c) => c,
        Err(e) => {
            let _ = ready.send(Err(RenderError::Windows {
                context: "CoInitializeEx",
                hresult: e.code().0 as u32,
                message: e.message(),
            }));
            return;
        }
    };
    let (mut stream, period, name) = match open_stream(device_id, rate) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "voice link: microphone output: {e}");
            let _ = ready.send(Err(e));
            return;
        }
    };
    // The buffer starts full of silence (Microsoft's render example)
    let start = stream.client.get_available_space_in_frames().map(|n| n as usize).unwrap_or(0);
    if let Err(e) = stream.write(&vec![0; start]) {
        let _ = ready.send(Err(e));
        return;
    }
    if let Err(e) = stream.client.start_stream() {
        let _ = ready.send(Err(RenderError::from_wasapi("starting the audio output", e)));
        return;
    }
    if ready.send(Ok(())).is_err() {
        return; // `open` gave up waiting
    }
    let _mmcss = match win_sys::mmcss::MmcssGuard::register(win_sys::mmcss::MmcssTask::Audio) {
        Ok(g) => Some(g),
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "voice link: MMCSS registration failed: {e}");
            None
        }
    };
    let period_frames = (period.as_secs_f64() * f64::from(rate)).round() as usize;
    tracing::info!(target: LOG_TARGET,
        "voice link: rendering the microphone to \u{201C}{name}\u{201D}, {rate} Hz, prefill {} ms",
        prefill * 1000 / rate as usize
    );
    let mut feeder = Feeder::new(rate, prefill, period_frames);
    let result = loop {
        if shared.stop.load(Ordering::Acquire) {
            break Ok(());
        }
        if let Err(e) = feeder.step(&mut stream, &mut queue) {
            break Err(e);
        }
    };
    let _ = stream.client.stop_stream();
    let s = shared.stats();
    tracing::debug!(target: LOG_TARGET,
        "voice link: render totals: {} frames, {} silence, {} underruns, {} overflow, {} dropped / {} repeated",
        s.frames_written,
        s.silence_frames,
        s.underruns,
        s.overflow,
        s.dropped,
        s.duplicated
    );
    match result {
        Ok(()) => tracing::info!(target: LOG_TARGET, "voice link: microphone render stopped"),
        Err(e) => {
            if e.hresult() == Some(AUDCLNT_E_DEVICE_INVALIDATED) {
                tracing::info!(target: LOG_TARGET, "voice link: microphone output went away");
            } else {
                tracing::warn!(target: LOG_TARGET, "voice link: microphone render ended: {e}");
            }
            let _ = shared.end_error.set(e.to_string());
            shared.ended.store(true, Ordering::Release);
        }
    }
}

impl Wasapi {
    fn write_stereo(&mut self, frames: &[StereoFrame]) -> Result<(), RenderError> {
        place_stereo(frames, &self.layout, &mut self.bytes);
        self.render
            .write_to_device(frames.len(), &self.bytes, None)
            .map_err(|e| RenderError::from_wasapi("writing to the audio output", e))
    }
}

pub(super) fn stereo_thread(
    device_id: &str,
    rate: u32,
    prefill: usize,
    mut queue: rtrb::Consumer<StereoFrame>,
    ready: mpsc::SyncSender<Result<(), RenderError>>,
    shared: Arc<Shared>,
) {
    let _com = match ComApartment::init_mta() {
        Ok(c) => c,
        Err(e) => {
            let _ = ready.send(Err(RenderError::Windows {
                context: "CoInitializeEx",
                hresult: e.code().0 as u32,
                message: e.message(),
            }));
            return;
        }
    };
    let (mut stream, period, name) = match open_stream(device_id, rate) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "sink render: {e}");
            let _ = ready.send(Err(e));
            return;
        }
    };
    let start = stream.client.get_available_space_in_frames().map(|n| n as usize).unwrap_or(0);
    if let Err(e) = stream.write_stereo(&vec![[0, 0]; start]) {
        let _ = ready.send(Err(e));
        return;
    }
    if let Err(e) = stream.client.start_stream() {
        let _ = ready.send(Err(RenderError::from_wasapi("starting the audio output", e)));
        return;
    }
    if ready.send(Ok(())).is_err() {
        return;
    }
    let _mmcss = win_sys::mmcss::MmcssGuard::register(win_sys::mmcss::MmcssTask::Audio).ok();
    let period_frames = ((period.as_secs_f64() * f64::from(rate)).round() as usize).max(1);
    tracing::info!(target: LOG_TARGET,
        "sink render: playing to \u{201C}{name}\u{201D}, {rate} Hz stereo, prefill {} ms",
        prefill * 1000 / rate as usize
    );
    let mut playout = StereoPlayout::new(rate, prefill);
    let mut buf: Vec<StereoFrame> = vec![[0, 0]; (rate as usize / 10).max(period_frames * 2)];
    let result = loop {
        if shared.stop.load(Ordering::Acquire) {
            break Ok(());
        }
        let space = match stream.wait_space() {
            Ok(0) => continue,
            Ok(n) => n,
            Err(e) => break Err(e),
        };
        if buf.len() < space {
            buf.resize(space, [0, 0]);
        }
        let out = &mut buf[..space];
        playout.feed(&mut queue, &shared, out);
        if let Err(e) = stream.write_stereo(out) {
            break Err(e);
        }
    };
    let _ = stream.client.stop_stream();
    match result {
        Ok(()) => tracing::info!(target: LOG_TARGET, "sink render: stopped"),
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "sink render: ended: {e}");
            let _ = shared.end_error.set(e.to_string());
            shared.ended.store(true, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;
    use crate::Renderer;

    /// Renders a tone into each VB-CABLE input (stereo and 16 channel) and
    /// records "CABLE Output" in stereo: both sides carry it (#86, it was
    /// on the left only). Silent; needs VB-CABLE
    #[test]
    #[ignore = "needs VB-CABLE"]
    fn cable_output_carries_the_microphone_on_both_sides() {
        use std::collections::VecDeque;
        let _com = ComApartment::init_mta().unwrap();
        let enumerator = DeviceEnumerator::new().unwrap();
        let find = |dir: Direction, name: &str| {
            let all = enumerator.get_device_collection(&dir).unwrap();
            (&all).into_iter().filter_map(Result::ok).find(|d| d.get_friendlyname().is_ok_and(|n| n.starts_with(name)))
        };
        let capture_dev = find(Direction::Capture, "CABLE Output").expect("CABLE Output");
        for input in ["CABLE Input", "CABLE In 16ch"] {
            let Some(render_dev) = find(Direction::Render, input) else {
                eprintln!("{input}: not installed, skipped");
                continue;
            };
            let mut cap = capture_dev.get_iaudioclient().unwrap();
            let wave = WaveFormat::new(32, 32, &SampleType::Float, 48_000, 2, None);
            let mode = StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: 1_000_000 };
            cap.initialize_client(&wave, &Direction::Capture, &mode).unwrap();
            let capture = cap.get_audiocaptureclient().unwrap();
            cap.start_stream().unwrap();

            let r = Renderer::open(&render_dev.get_id().unwrap(), 16_000, 40).unwrap();
            let mut p = r.producer();
            let mut bytes = VecDeque::new();
            let tone: Vec<i16> = (0..16_000)
                .map(|i| (8000.0 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 16_000.0).sin()) as i16)
                .collect();
            for chunk in tone.chunks(160) {
                let mut pushed = 0;
                while pushed < chunk.len() {
                    pushed += p.push(&chunk[pushed..]);
                    if pushed < chunk.len() {
                        thread::sleep(Duration::from_millis(2));
                    }
                }
                thread::sleep(Duration::from_millis(9));
                let _ = capture.read_from_device_to_deque(&mut bytes);
            }
            thread::sleep(Duration::from_millis(100));
            let _ = capture.read_from_device_to_deque(&mut bytes);
            cap.stop_stream().unwrap();
            assert!(!r.ended(), "{input}: {:?}", r.end_error());
            drop(r);

            let bytes = Vec::from(bytes);
            let samples: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            let rms = |ch: usize| {
                let s: Vec<f32> = samples.as_chunks::<2>().0.iter().map(|f| f[ch]).collect();
                (s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32).sqrt()
            };
            let (l, rr) = (rms(0), rms(1));
            eprintln!("{input}: {} frames, rms L {l:.4} R {rr:.4}", samples.len() / 2);
            assert!(l > 0.02 && rr > 0.02, "{input}: L {l} R {rr}");
            assert!((l / rr - 1.0).abs() < 0.2, "{input}: L {l} R {rr}");
        }
    }

    /// Renders a 1 kHz tone to the default output device for 1 s (audible)
    #[test]
    #[ignore = "plays a tone on the default audio output"]
    fn renders_to_the_default_device() {
        let r = Renderer::open("", 16_000, 40).unwrap();
        let mut p = r.producer();
        let tone: Vec<i16> = (0..16_000)
            .map(|i| (1500.0 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 16_000.0).sin()) as i16)
            .collect();
        for chunk in tone.chunks(120) {
            let mut pushed = 0;
            while pushed < chunk.len() {
                pushed += p.push(&chunk[pushed..]);
                if pushed < chunk.len() {
                    thread::sleep(Duration::from_millis(2));
                }
            }
            thread::sleep(Duration::from_micros(7400));
        }
        thread::sleep(Duration::from_millis(300));
        let s = r.stats();
        assert!(!r.ended(), "{:?}", r.end_error());
        assert!(s.frames_written > 12_000, "{s:?}");
        assert_eq!(s.overflow, 0, "{s:?}");
        drop(r);
    }
}
