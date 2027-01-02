//! A cable's private devices in Windows. Only SYSTEM and administrators can
//! open the one with the audio: BlueCaster's service, or a core that runs
//! elevated. The one that tells the status ([`status_lines`]) is open to everyone
//! who is signed in.
//!
//! Tested with the driver in a VM (audio-render's example `cable_microphone`).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use audio_driver_proto::{INTERFACE_GUID, STATUS_INTERFACE_GUID, Status, VersionInfo, Written, cable, ioctl};
use win_sys::driver_port::{self, DriverFile, DriverIo, Guid};
use win_sys::handle_notify::{HandleEvent, HandleNotifier};
use win_sys::usb_isoch::wait_any;

use crate::CaptureError;
use crate::cable::{Cable, Code, Device, Microphone, Notice, PENDING_READS, Port, READ_BYTES, Removal, describe};

/// How long the driver may take for a request it answers at once
const ANSWER: Duration = Duration::from_secs(1);
const ERROR_SEM_TIMEOUT: Code = 121;

#[derive(Clone, Copy)]
pub(crate) struct SystemPort;

/// The devices with an interface, one per cable that runs
fn devices((a, b, c, d): (u32, u16, u16, [u8; 8])) -> Result<Vec<Cable>, Code> {
    let devices = driver_port::devices(&Guid::from_values(a, b, c, d))?;
    // Both private devices are children of the cable's
    let number = |id: &str| cable::number(&driver_port::parent(id)?);
    Ok(devices.into_iter().map(|d| Cable { number: number(&d.instance_id), path: d.path }).collect())
}

/// What every cable that runs does, a line each ([`describe`]). Needs no
/// administrator rights and disturbs no reader.
pub(crate) fn status_lines() -> Result<Vec<String>, Code> {
    let mut cables = devices(STATUS_INTERFACE_GUID)?;
    cables.sort_by_key(|c| c.number.unwrap_or(u32::MAX));
    Ok(cables.into_iter().map(|c| describe(c.number, status(&c.path).as_ref())).collect())
}

fn status(path: &str) -> Option<Status> {
    let file = DriverFile::open_to_ask(path).ok()?;
    let version = VersionInfo::decode(&call(&file, ioctl::GET_VERSION, &[], VersionInfo::SIZE).ok()?)?;
    version.compatible().ok()?;
    Status::decode(&call(&file, ioctl::GET_STATUS, &[], Status::SIZE).ok()?)
}

/// The cable whose speaker the output device `id` (of the Windows audio API)
/// is. The device of an endpoint is a child of the one that makes the sound.
pub(crate) fn cable_of_output(id: &str) -> Option<u32> {
    cable::number(&driver_port::parent(&format!(r"SWD\MMDEVAPI\{id}"))?)
}

/// The microphone of one of BlueCaster's own cables, to put audio on. Other
/// programs record that and not what is played to the cable, as long as this
/// lives.
pub struct CableMicrophone(Microphone<SystemPort>);

impl CableMicrophone {
    /// The microphone of the cable whose speaker the output device `id` is.
    /// None: another device.
    pub fn of_output(id: &str) -> Option<Result<CableMicrophone, CaptureError>> {
        let number = cable_of_output(id)?;
        Some(Microphone::open(SystemPort, number).map(CableMicrophone))
    }

    /// Records these frames `target_us` from now at the earliest
    pub fn write(
        &mut self,
        sample_rate: u32,
        target_us: u32,
        frames: &[[i16; 2]],
    ) -> Result<audio_driver_proto::Written, CaptureError> {
        self.0.write(sample_rate, target_us, frames)
    }

    /// Makes the cable faster than the PC's clock, in parts per billion
    pub fn set_rate(&self, ppb: i32) -> Result<(), CaptureError> {
        self.0.set_rate(ppb)
    }

    /// Windows wants to stop or update the device: drop this at once
    pub fn wanted_back(&self) -> bool {
        self.0.wanted_back()
    }
}

/// One request that answers at once, and its answer
fn call(file: &DriverFile, request: u32, input: &[u8], room: usize) -> Result<Vec<u8>, Code> {
    let mut io = file.start(request, input, vec![0; room])?;
    wait_any(&[io.wait_handle()], ANSWER);
    let length = io.poll().unwrap_or(Err(ERROR_SEM_TIMEOUT))?;
    let mut answer = io.take_buffer();
    answer.truncate(length as usize);
    Ok(answer)
}

impl Port for SystemPort {
    type Device = SystemDevice;

    fn cables(&self) -> Result<Vec<Cable>, Code> {
        devices(INTERFACE_GUID)
    }

    fn open(&self, path: &str, removal: &Arc<Removal>) -> Result<SystemDevice, Code> {
        let file = DriverFile::open(path)?;
        let closed = Closed(removal.clone());
        let notices = removal.clone();
        // Without the notices the handle could keep the driver, so no
        // reading without them
        let notifier = HandleNotifier::new(&file, move |event| {
            notices.on_notice(match event {
                HandleEvent::QueryRemove => Notice::QueryRemove,
                HandleEvent::QueryRemoveFailed => Notice::QueryRemoveFailed,
                HandleEvent::RemovePending => Notice::RemovePending,
                HandleEvent::RemoveComplete => Notice::RemoveComplete,
            });
        })?;
        Ok(SystemDevice { reads: VecDeque::new(), file, _closed: closed, _notifier: notifier })
    }

    fn let_go(&self) -> &Mutex<Option<Instant>> {
        static LET_GO: Mutex<Option<Instant>> = Mutex::new(None);
        &LET_GO
    }
}

/// Says that the handle is closed
struct Closed(Arc<Removal>);

impl Drop for Closed {
    fn drop(&mut self) {
        self.0.closed();
    }
}

/// The fields drop in this order: the reads (each keeps the handle open),
/// the handle, the word that it is closed, and then the notifier, whose drop
/// waits for a notice that waits for that word.
pub(crate) struct SystemDevice {
    /// Oldest first, the order in which the driver completes them
    reads: VecDeque<DriverIo>,
    file: DriverFile,
    _closed: Closed,
    _notifier: HandleNotifier,
}

impl SystemDevice {
    fn send(&mut self, buffer: Vec<u8>) -> Result<(), Code> {
        self.reads.push_back(self.file.start(ioctl::READ, &[], buffer)?);
        Ok(())
    }
}

impl Device for SystemDevice {
    fn ask(&self, request: u32, room: usize) -> Result<Vec<u8>, Code> {
        call(&self.file, request, &[], room)
    }

    fn set_rate(&self, ppb: i32) -> Result<(), Code> {
        call(&self.file, ioctl::SET_RATE, &ppb.to_le_bytes(), 0).map(|_| ())
    }

    fn write(&self, input: &[u8]) -> Result<Vec<u8>, Code> {
        call(&self.file, ioctl::WRITE, input, Written::SIZE)
    }

    fn begin(&mut self) -> Result<(), Code> {
        for _ in 0..PENDING_READS {
            self.send(vec![0; READ_BYTES])?;
        }
        Ok(())
    }

    fn read(&mut self, wait: Duration, take: &mut dyn FnMut(&[u8])) -> Result<bool, Code> {
        let Some(oldest) = self.reads.front_mut() else { return Err(ERROR_SEM_TIMEOUT) };
        wait_any(&[oldest.wait_handle()], wait);
        let Some(result) = oldest.poll() else { return Ok(false) };
        let buffer = oldest.take_buffer();
        self.reads.pop_front();
        take(buffer.get(..result? as usize).unwrap_or_default());
        self.send(buffer)?;
        Ok(true)
    }
}

impl Drop for SystemDevice {
    fn drop(&mut self) {
        // All at once: dropping a read waits for it
        for read in &self.reads {
            read.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lists only; opens nothing
    #[test]
    fn the_cables_can_be_listed() {
        let cables = SystemPort.cables().expect("Windows lists its devices");
        assert!(cables.iter().all(|c| !c.path.is_empty()));
        status_lines().expect("Windows lists its devices");
        assert_eq!(cable_of_output("{0.0.0.00000000}.{00000000-0000-0000-0000-000000000000}"), None);
    }
}
