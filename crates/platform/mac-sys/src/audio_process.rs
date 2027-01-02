//! The processes that use Core Audio, whether they play, and what they record
//! from.
//!
//! Core Audio has an object for each of its client processes since macOS
//! 14.2; before, [`processes`] fails. Reading them opens no stream, so macOS
//! is not expected to ask the user for the microphone.
//!
//! Not run on a Mac yet: what the properties hold is from Apple's
//! AudioHardware.h.

use std::ptr::{self, NonNull};

use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID, AudioObjectPropertyAddress,
    kAudioHardwarePropertyProcessObjectList, kAudioProcessPropertyDevices, kAudioProcessPropertyIsRunningInput,
    kAudioProcessPropertyIsRunningOutput, kAudioProcessPropertyPID,
};

use crate::Error;
use crate::audio::{Device, SYSTEM, Side, check, global, on, read};

/// A client process of Core Audio. Its number is good until the process ends;
/// every call then fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AudioProcess(pub(crate) AudioObjectID);

/// Every client process of Core Audio, this one too
pub fn processes() -> Result<Vec<AudioProcess>, Error> {
    Ok(objects(SYSTEM, &global(kAudioHardwarePropertyProcessObjectList))?.into_iter().map(AudioProcess).collect())
}

impl AudioProcess {
    pub fn pid(self) -> Result<u32, Error> {
        // A pid_t, which is never negative for a process
        read::<u32>(self.0, &global(kAudioProcessPropertyPID))
    }

    /// Whether it does audio IO with an input stream in use
    pub fn runs_input(self) -> Result<bool, Error> {
        read::<u32>(self.0, &global(kAudioProcessPropertyIsRunningInput)).map(|runs| runs != 0)
    }

    /// Whether it does audio IO with an output stream in use
    pub fn runs_output(self) -> Result<bool, Error> {
        read::<u32>(self.0, &global(kAudioProcessPropertyIsRunningOutput)).map(|runs| runs != 0)
    }

    /// The devices it uses for input
    pub fn input_devices(self) -> Result<Vec<Device>, Error> {
        Ok(objects(self.0, &on(Side::Input, kAudioProcessPropertyDevices))?.into_iter().map(Device).collect())
    }
}

/// A property that is a list of objects
fn objects(object: AudioObjectID, address: &AudioObjectPropertyAddress) -> Result<Vec<AudioObjectID>, Error> {
    const ONE: usize = size_of::<AudioObjectID>();
    let mut size = 0;
    // SAFETY: all pointers are valid for the call
    let status = unsafe {
        AudioObjectGetPropertyDataSize(object, NonNull::from(address), 0, ptr::null(), NonNull::from(&mut size))
    };
    check("AudioObjectGetPropertyDataSize", status)?;
    let mut list: Vec<AudioObjectID> = vec![0; size as usize / ONE];
    if list.is_empty() {
        return Ok(list);
    }
    // One that grew meanwhile is cut off at this size
    let mut size = (list.len() * ONE) as u32;
    // SAFETY: Core Audio writes at most `size` bytes, the size of `list`, and
    // any bytes are valid numbers. All pointers are valid for the call.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(list.as_mut_slice()).cast(),
        )
    };
    check("AudioObjectGetPropertyData", status)?;
    // It may have shrunk
    list.truncate(size as usize / ONE);
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read only. The runner's macOS has the list; which processes are in it
    /// is up to the machine.
    #[test]
    fn the_processes_tell_about_themselves() {
        for process in processes().unwrap() {
            // One may end meanwhile
            let Ok(pid) = process.pid() else { continue };
            assert!(pid > 0);
            let _ = (process.runs_input(), process.runs_output(), process.input_devices());
        }
    }

    #[test]
    fn a_process_that_is_gone_is_refused() {
        let gone = AudioProcess(0);
        assert!(gone.pid().is_err() && gone.runs_input().is_err() && gone.runs_output().is_err());
        assert!(gone.input_devices().is_err());
    }
}
