//! A real Bluetooth adapter on USB as a [`Transport`] for the emulated
//! devices, with its firmware loaded.
//!
//! - `usb.rs`: the adapter and its pipes
//! - `streams.rs`: LE Audio over USB, which differs between adapters
//! - `firmware.rs`: which of BlueCaster's loaders (bt-chips) an adapter needs,
//!   and where the files are
//! - `bring_up.rs`: runs that loader, also when the adapter leaves USB on the
//!   way and comes back. Knows no USB: the tests put a scripted adapter there

#![forbid(unsafe_code)]

mod bring_up;
mod firmware;
mod streams;
#[cfg(test)]
mod tests;
mod usb;

use std::path::Path;

use bluecaster_emu_host::transport::Transport;

pub use firmware::default_folder;
pub use streams::{Setup as StreamSetup, tell_streams_apart};
pub use usb::Choice;

/// Opens the adapter, also from the system's driver on Linux, which gets it
/// back at the end. If its chip needs firmware and has none yet, that is
/// loaded from `folder` first; `tell` hears of the steps.
pub fn open(choice: Choice, folder: &Path, tell: &mut dyn FnMut(&str)) -> Result<Transport, String> {
    Ok(bring_up(choice, folder, tell)?.into_transport())
}

/// The same for a device that takes LE Audio. Once its host is set up, the
/// controller may need a [`StreamSetup`]
pub fn open_for_streams(choice: Choice, folder: &Path, tell: &mut dyn FnMut(&str)) -> Result<Transport, String> {
    bring_up(choice, folder, tell)?.into_stream_transport().map_err(|e| e.to_string())
}

fn bring_up(choice: Choice, folder: &Path, tell: &mut dyn FnMut(&str)) -> Result<usb::UsbAdapter, String> {
    firmware::prepare();
    let mut need = |id| firmware::need(folder, id);
    bring_up::bring_up(&mut usb::Usb::new(choice), &mut need, bring_up::Waits::default(), tell)
        .map_err(|e| firmware::with_skipped_files(&e))
}
