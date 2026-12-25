//! The WASAPI side of the signal player: the thread that opens the output
//! and plays the signal. A child module of `signal_out`.

use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};

use test_signal::Signal;
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};
use win_sys::audio_policy::ComApartment;

use super::{Shared, spread};
use crate::render::RenderError;

/// The log target this module had in voice-link, which log filters match on
const LOG_TARGET: &str = "voice_link::signal_out";

/// The shared-mode buffer: 100 ms
const BUFFER_HNS: i64 = 1_000_000;
/// The thread's wait between checks of its stop flag
const WAIT_MS: u32 = 100;

pub(super) fn signal_thread(
    device_id: &str,
    signal: Signal,
    ready: mpsc::SyncSender<Result<u32, RenderError>>,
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
    let result = (|| {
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
        let mut client =
            device.get_iaudioclient().map_err(|e| RenderError::from_wasapi("activating the audio client", e))?;
        let mix = client.get_mixformat().map_err(|e| RenderError::from_wasapi("reading the mix format", e))?;
        let rate = mix.get_samplespersec();
        let channels = usize::from(mix.get_nchannels()).max(1);
        let wave = WaveFormat::new(32, 32, &SampleType::Float, rate as usize, channels, Some(mix.get_dwchannelmask()));
        let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: BUFFER_HNS };
        client
            .initialize_client(&wave, &Direction::Render, &mode)
            .map_err(|e| RenderError::from_wasapi("initializing the audio output", e))?;
        let event = client.set_get_eventhandle().map_err(|e| RenderError::from_wasapi("SetEventHandle", e))?;
        let render = client
            .get_audiorenderclient()
            .map_err(|e| RenderError::from_wasapi("GetService(IAudioRenderClient)", e))?;
        Ok((name, rate, channels, client, event, render))
    })();
    let (name, rate, channels, client, event, render) = match result {
        Ok(s) => s,
        Err(e) => {
            // (Not the device ID that DeviceNotFound holds)
            match &e {
                RenderError::DeviceNotFound(_) => {
                    tracing::warn!(target: LOG_TARGET, "measurements: second output: device not found")
                }
                e => tracing::warn!(target: LOG_TARGET, "measurements: second output: {e}"),
            }
            let _ = ready.send(Err(e));
            return;
        }
    };
    let mut generator = signal.generator(rate);
    let (mut frames, mut bytes) = (Vec::new(), Vec::new());
    let mut fill = |space: usize, render: &wasapi::AudioRenderClient| {
        frames.clear();
        frames.extend((0..space).map(|_| generator.next_frame()));
        spread(&frames, channels, &mut bytes);
        render
            .write_to_device(space, &bytes, None)
            .map_err(|e| RenderError::from_wasapi("writing to the audio output", e))
    };
    let start = client.get_available_space_in_frames().map(|n| n as usize).unwrap_or(0);
    if let Err(e) = fill(start, &render) {
        let _ = ready.send(Err(e));
        return;
    }
    if let Err(e) = client.start_stream() {
        let _ = ready.send(Err(RenderError::from_wasapi("starting the audio output", e)));
        return;
    }
    if ready.send(Ok(rate)).is_err() {
        return;
    }
    let _mmcss = win_sys::mmcss::MmcssGuard::register(win_sys::mmcss::MmcssTask::Audio).ok();
    tracing::info!(target: LOG_TARGET, "measurements: second output \u{201C}{name}\u{201D} plays {signal} at {rate} Hz, {channels} ch");
    let result = loop {
        if shared.stop.load(Ordering::Acquire) {
            break Ok(());
        }
        if event.wait_for_event(WAIT_MS).is_err() {
            continue;
        }
        let space = match client.get_available_space_in_frames() {
            Ok(n) => n as usize,
            Err(e) => break Err(RenderError::from_wasapi("GetCurrentPadding", e)),
        };
        if space > 0
            && let Err(e) = fill(space, &render)
        {
            break Err(e);
        }
    };
    let _ = client.stop_stream();
    match result {
        Ok(()) => tracing::info!(target: LOG_TARGET, "measurements: second output stopped"),
        Err(e) => {
            tracing::info!(target: LOG_TARGET, "measurements: second output ended: {e}");
            let _ = shared.end_error.set(e.to_string());
            shared.ended.store(true, Ordering::Release);
        }
    }
}
