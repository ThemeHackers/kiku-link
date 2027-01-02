//! Through WASAPI or Core Audio, whose streams end with the thread that has
//! them.

use std::sync::mpsc::{Sender, channel};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, StreamConfig};

use crate::log::warn;
use crate::player::RATE;

pub struct Output {
    name: String,
    /// The thread ends once this is gone
    _alive: Sender<()>,
}

fn devices() -> Result<Vec<(String, cpal::Device)>, String> {
    let devices = cpal::default_host().output_devices().map_err(|e| e.to_string())?;
    Ok(devices.filter_map(|device| Some((device.description().ok()?.name().to_owned(), device))).collect())
}

pub fn list() -> Result<Vec<String>, String> {
    Ok(devices()?.into_iter().map(|(name, _)| name).collect())
}

impl Output {
    /// `fill` gets left and right in turn. It must not wait
    pub fn start(wanted: &str, fill: impl FnMut(&mut [f32]) + Send + 'static) -> Result<Output, String> {
        let mut devices = devices()?;
        let names: Vec<_> = devices.iter().map(|(name, _)| name.clone()).collect();
        let (name, device) = devices.swap_remove(super::choose(&names, wanted)?);
        let (alive, end) = channel::<()>();
        let (started, result) = channel();
        std::thread::spawn(move || match open(&device, fill) {
            Ok(_stream) => {
                let _ = started.send(Ok(()));
                let _ = end.recv();
            }
            Err(e) => _ = started.send(Err(e)),
        });
        result.recv().map_err(|e| e.to_string())?.map_err(|e| format!("{name}: {e}"))?;
        Ok(Output { name, _alive: alive })
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

fn open(device: &cpal::Device, mut fill: impl FnMut(&mut [f32]) + Send + 'static) -> Result<cpal::Stream, String> {
    // Windows converts for this stream alone. macOS would change the rate of
    // the output itself, for all programs
    if cfg!(target_os = "macos") {
        let rate = device.default_output_config().map_err(|e| e.to_string())?.sample_rate();
        if rate != RATE {
            return Err(format!(
                "this output runs at {rate} Hz. Set it to {RATE} Hz in Audio MIDI Setup, then try again."
            ));
        }
    }
    let config = StreamConfig { channels: 2, sample_rate: RATE, buffer_size: BufferSize::Default };
    let failed = |e| warn(&format!("play: {e}"));
    let stream = device.build_output_stream(config, move |data: &mut [f32], _: &_| fill(data), failed, None);
    let stream = stream.map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}
