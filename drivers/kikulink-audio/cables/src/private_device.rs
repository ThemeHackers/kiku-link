//! Finding a cable's private devices (audio-driver-proto has the contract):
//! the one that hands out the audio, which only elevated programs can open,
//! and the one that tells the status, which is open to every signed-in user.

use std::ffi::c_void;

use audio_driver_proto::{INTERFACE_GUID, STATUS_INTERFACE_GUID, Status, VersionInfo, cable, ioctl};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_IDW, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_PropertyW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL,
    CM_Locate_DevNodeW, CR_SUCCESS, MAX_DEVICE_ID_LEN,
};
use windows::Win32::Devices::Properties::{DEVPKEY_Device_InstanceId, DEVPROP_TYPE_STRING, DEVPROPTYPE};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::{GUID, PCWSTR};

use crate::Error;
use crate::windows_devices::{failed, text};

/// Where a private device is
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    /// None for a device no cable tool created
    pub number: Option<u32>,
    /// For CreateFile, with its zero at the end
    pub path: Vec<u16>,
}

/// The devices with an interface, of all cables that run
fn interfaces((a, b, c, d): (u32, u16, u16, [u8; 8])) -> Result<Vec<Path>, Error> {
    let guid = GUID::from_values(a, b, c, d);
    let mut length = 0;
    // SAFETY: the GUID and the length are valid for the call.
    let answer = unsafe {
        CM_Get_Device_Interface_List_SizeW(&mut length, &guid, PCWSTR::null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT)
    };
    let mut list = vec![0; length as usize];
    let answer = if answer == CR_SUCCESS {
        // SAFETY: the list has the length Windows asked for.
        unsafe { CM_Get_Device_Interface_ListW(&guid, PCWSTR::null(), &mut list, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) }
    } else {
        answer
    };
    if answer != CR_SUCCESS {
        return Err(Error::Windows("listing the private devices", format!("CONFIGRET {}", answer.0)));
    }
    // Texts with a zero each, and an empty one at the end
    Ok(list
        .split(|&c| c == 0)
        .filter(|path| !path.is_empty())
        .map(|path| {
            let path: Vec<u16> = path.iter().copied().chain([0]).collect();
            Path { number: cable_of(&path), path }
        })
        .collect())
}

/// The number of the cable an interface belongs to: the private device is a
/// child of the cable's
fn cable_of(path: &[u16]) -> Option<u32> {
    let mut id = [0u16; MAX_DEVICE_ID_LEN as usize + 1];
    let mut bytes = size_of_val(&id) as u32;
    let mut ty = DEVPROPTYPE::default();
    let (mut child, mut parent) = (0, 0);
    // SAFETY: the texts end with a zero, the buffers have the lengths given.
    unsafe {
        let answer = CM_Get_Device_Interface_PropertyW(
            PCWSTR(path.as_ptr()),
            &DEVPKEY_Device_InstanceId,
            &mut ty,
            Some(id.as_mut_ptr().cast()),
            &mut bytes,
            0,
        );
        if answer != CR_SUCCESS
            || ty != DEVPROP_TYPE_STRING
            || CM_Locate_DevNodeW(&mut child, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS
            || CM_Get_Parent(&mut parent, child, 0) != CR_SUCCESS
        {
            return None;
        }
        id.fill(0);
        if CM_Get_Device_IDW(parent, &mut id, 0) != CR_SUCCESS {
            return None;
        }
    }
    cable::number(&text(&id))
}

/// The devices that hand out the audio, of all cables that run
pub fn paths() -> Result<Vec<Path>, Error> {
    interfaces(INTERFACE_GUID)
}

/// The devices that tell the status, of all cables that run
pub fn status_paths() -> Result<Vec<Path>, Error> {
    interfaces(STATUS_INTERFACE_GUID)
}

/// The device that hands out the audio of cable `number`; without a number,
/// that of the only cable or of the one with the lowest number
pub fn path(number: Option<u32>) -> Result<Vec<u16>, Error> {
    find(paths()?, number)
}

fn find(paths: Vec<Path>, number: Option<u32>) -> Result<Vec<u16>, Error> {
    choose(paths, number).ok_or_else(|| match number {
        Some(n) => Error::Driver(format!("cable {n} is not running")),
        None => Error::Driver("no cable is running".into()),
    })
}

fn choose(mut paths: Vec<Path>, number: Option<u32>) -> Option<Vec<u16>> {
    // Those without a number last
    paths.sort_by_key(|p| p.number.unwrap_or(u32::MAX));
    paths.into_iter().find(|p| number.is_none() || p.number == number).map(|p| p.path)
}

/// The device that tells a cable's status. It needs no administrator rights.
pub struct StatusDevice(HANDLE);

impl Drop for StatusDevice {
    fn drop(&mut self) {
        // SAFETY: opened by open(), closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl StatusDevice {
    /// Opens the device of cable `number` and checks the protocol
    pub fn open(number: u32) -> Result<Self, Error> {
        let path = find(status_paths()?, Some(number))?;
        // SAFETY: the path ends with a zero.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        };
        let device = Self(handle.map_err(failed("opening the status device"))?);
        let answer = device.ask::<{ VersionInfo::SIZE }>(ioctl::GET_VERSION)?;
        let version = VersionInfo::decode(&answer).ok_or_else(|| Error::Driver("a wrong version answer".into()))?;
        version.compatible().map_err(|e| Error::Driver(e.to_string()))?;
        if version.capabilities & audio_driver_proto::CAP_STATUS == 0 {
            return Err(Error::Driver("the installed driver is too old to tell its status".into()));
        }
        Ok(device)
    }

    pub fn status(&self) -> Result<Status, Error> {
        let answer = self.ask::<{ Status::SIZE }>(ioctl::GET_STATUS)?;
        Status::decode(&answer).ok_or_else(|| Error::Driver("a wrong status answer".into()))
    }

    /// Whether the driver refuses everything but the two questions here: for
    /// the test tool
    pub fn only_tells(&self) -> bool {
        [ioctl::READ, ioctl::SET_RATE, ioctl::SET_RATE + 4].iter().all(|&code| self.ask::<4096>(code).is_err())
    }

    fn ask<const N: usize>(&self, code: u32) -> Result<[u8; N], Error> {
        let mut answer = [0; N];
        let mut bytes = 0;
        // SAFETY: the buffer is valid for the call, which waits.
        unsafe {
            let out: *mut c_void = answer.as_mut_ptr().cast();
            DeviceIoControl(self.0, code, None, 0, Some(out), N as u32, Some(&mut bytes), None)
        }
        .map_err(failed("asking the driver"))?;
        if bytes as usize == N { Ok(answer) } else { Err(Error::Driver("an answer of the wrong length".into())) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows_devices::wide;

    /// Lists only; opens nothing
    #[test]
    fn the_devices_can_be_listed() {
        for guid in [INTERFACE_GUID, STATUS_INTERFACE_GUID] {
            assert!(interfaces(guid).unwrap().iter().all(|p| p.path.len() > 1));
        }
    }

    #[test]
    fn a_number_chooses_one_cable() {
        let path = |number| Path { number, path: wide(&format!("{number:?}")) };
        let all = || vec![path(None), path(Some(12)), path(Some(3))];
        assert_eq!(choose(all(), Some(12)), Some(wide("Some(12)")));
        assert_eq!(choose(all(), Some(4)), None);
        // Without a number: the lowest, not whatever Windows lists first
        assert_eq!(choose(all(), None), Some(wide("Some(3)")));
        assert_eq!(choose(vec![path(None)], None), Some(wide("None")));
        assert_eq!(choose(vec![path(None)], Some(1)), None);
        assert_eq!(choose(vec![], None), None);
    }
}
