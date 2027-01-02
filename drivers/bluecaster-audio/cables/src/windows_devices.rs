//! The driver's devices in Windows, through SetupAPI.

use std::ffi::c_void;

use audio_driver_proto::HARDWARE_ID;
use audio_driver_proto::cable::{MAX_NAME, NAME_VALUE, SAMPLE_RATE_VALUE};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVNODE_STATUS_FLAGS, CM_Get_Child, CM_Get_DevNode_Status, CM_Get_Device_IDW, CM_Get_Sibling, CM_PROB,
    CR_SUCCESS, DI_NEEDREBOOT, DI_NEEDRESTART, DICS_FLAG_GLOBAL, DICS_PROPCHANGE, DIF_PROPERTYCHANGE,
    DIF_REGISTERDEVICE, DIGCF_ALLCLASSES, DIINSTALLDEVICE_FLAGS, DIREG_DEV, DN_HAS_PROBLEM, DiInstallDevice,
    DiUninstallDevice, GUID_DEVCLASS_MEDIA, HDEVINFO, MAX_DEVICE_ID_LEN, SETUP_DI_DEVICE_CREATION_FLAGS,
    SETUP_DI_REGISTRY_PROPERTY, SP_CLASSINSTALL_HEADER, SP_DEVINFO_DATA, SP_DEVINSTALL_PARAMS_W, SP_PROPCHANGE_PARAMS,
    SPDRP_FRIENDLYNAME, SPDRP_HARDWAREID, SetupDiCallClassInstaller, SetupDiCreateDevRegKeyW,
    SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
    SetupDiGetClassDevsW, SetupDiGetDeviceInstallParamsW, SetupDiGetDeviceInstanceIdW,
    SetupDiGetDeviceRegistryPropertyW, SetupDiOpenDevRegKey, SetupDiOpenDeviceInfoW, SetupDiSetClassInstallParamsW,
    SetupDiSetDeviceRegistryPropertyW,
};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DEVINST_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_NO_DRIVER_SELECTED, HWND,
};
use windows::Win32::System::Registry::{
    HKEY, KEY_READ, KEY_WRITE, REG_DWORD, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegDeleteValueW, RegQueryValueExW,
    RegSetValueExW,
};
use windows::core::{BOOL, HRESULT, PCWSTR, w};

use crate::private_device::StatusDevice;
use crate::{Applied, Device, Devices, Error, State, Status};

/// Text with a zero at the end
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Text up to its zero
pub fn text(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

/// Adds what was being done to Windows' error
pub fn failed(what: &'static str) -> impl Fn(windows::core::Error) -> Error {
    move |e| match e.code() {
        code if code == ERROR_ACCESS_DENIED.to_hresult() => Error::NeedsAdmin,
        HRESULT(code) => Error::Windows(what, format!("{} (0x{code:08X})", e.message())),
    }
}

pub fn applied(restart: impl Into<bool>) -> Applied {
    if restart.into() { Applied::AfterRestart } else { Applied::Now }
}

/// A device information set
struct Set(HDEVINFO);

impl Drop for Set {
    fn drop(&mut self) {
        // SAFETY: created by this module, destroyed once.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// A key that closes itself
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by this module, closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// One device in its set
struct Entry {
    set: Set,
    data: SP_DEVINFO_DATA,
}

fn new_data() -> SP_DEVINFO_DATA {
    SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() }
}

fn empty_set() -> Result<Set, Error> {
    // SAFETY: plain call.
    unsafe { SetupDiCreateDeviceInfoList(None, None) }.map(Set).map_err(failed("creating a device list"))
}

/// What the instance IDs of the private devices begin with (src/reader.rs of
/// the driver)
const CHILDREN: &str = r"BLUECASTERAUDIO\";

/// The IDs of a cable's private devices
fn children(cable: u32) -> Vec<String> {
    let mut children = Vec::new();
    let mut device = 0;
    // SAFETY: the pointers are valid for the calls; so are the device
    // numbers, or the calls fail.
    unsafe {
        let mut found = CM_Get_Child(&mut device, cable, 0) == CR_SUCCESS;
        while found {
            let mut id = [0; MAX_DEVICE_ID_LEN as usize + 1];
            if CM_Get_Device_IDW(device, &mut id, 0) == CR_SUCCESS {
                children.push(text(&id));
            }
            found = CM_Get_Sibling(&mut device, device, 0) == CR_SUCCESS;
        }
    }
    children.retain(|id| id.to_uppercase().starts_with(CHILDREN));
    children
}

impl Set {
    fn devices(&self) -> Vec<SP_DEVINFO_DATA> {
        let device = |index| {
            let mut data = new_data();
            // SAFETY: the data is valid for the call. The only failure that
            // can happen is the end of the list.
            unsafe { SetupDiEnumDeviceInfo(self.0, index, &mut data) }.is_ok().then_some(data)
        };
        (0..).map_while(device).collect()
    }

    fn id(&self, data: &SP_DEVINFO_DATA) -> Option<String> {
        let mut id = [0; 256];
        // SAFETY: the device belongs to the set; the buffer has its length.
        unsafe { SetupDiGetDeviceInstanceIdW(self.0, data, Some(&mut id), None) }.ok()?;
        Some(text(&id))
    }

    /// A text property, or the first text of a list
    fn property(&self, data: &SP_DEVINFO_DATA, property: SETUP_DI_REGISTRY_PROPERTY) -> Option<String> {
        let mut bytes = [0; 1024];
        // SAFETY: as in id().
        unsafe { SetupDiGetDeviceRegistryPropertyW(self.0, data, property, None, Some(&mut bytes), None) }.ok()?;
        let wide: Vec<u16> = bytes.as_chunks().0.iter().map(|&b| u16::from_le_bytes(b)).collect();
        Some(text(&wide))
    }

    /// One of the cable's own settings, if it has this type and fits: the
    /// value's bytes, and as many zeros as there is room for
    fn setting<const N: usize>(&self, data: &SP_DEVINFO_DATA, name: &str, ty: REG_VALUE_TYPE) -> Option<[u8; N]> {
        // SAFETY: the device belongs to the set.
        let key = unsafe { SetupDiOpenDevRegKey(self.0, data, DICS_FLAG_GLOBAL.0, 0, DIREG_DEV, KEY_READ.0) };
        let key = Key(key.ok()?);
        let (mut value, mut bytes, mut found) = ([0; N], N as u32, REG_VALUE_TYPE::default());
        let name = wide(name);
        // SAFETY: the name ends with a zero; the value has the size given.
        let read = unsafe {
            RegQueryValueExW(
                key.0,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut found),
                Some(value.as_mut_ptr()),
                Some(&mut bytes),
            )
        };
        (read.is_ok() && found == ty).then_some(value)
    }

    fn rate(&self, data: &SP_DEVINFO_DATA) -> Option<u32> {
        self.setting(data, SAMPLE_RATE_VALUE, REG_DWORD).map(u32::from_le_bytes)
    }

    fn name(&self, data: &SP_DEVINFO_DATA) -> Option<String> {
        let bytes: [u8; 2 * (MAX_NAME + 1)] = self.setting(data, NAME_VALUE, REG_SZ)?;
        let wide: Vec<u16> = bytes.as_chunks().0.iter().map(|&b| u16::from_le_bytes(b)).collect();
        Some(text(&wide)).filter(|name| !name.is_empty())
    }
}

fn state(data: &SP_DEVINFO_DATA) -> State {
    let (mut status, mut problem) = (CM_DEVNODE_STATUS_FLAGS::default(), CM_PROB::default());
    // SAFETY: both pointers are valid for the call.
    if unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, data.DevInst, 0) } != CR_SUCCESS {
        State::Absent
    } else if status.0 & DN_HAS_PROBLEM.0 != 0 {
        State::Problem(problem.0)
    } else {
        State::Working
    }
}

impl Entry {
    fn open(id: &str) -> Result<Self, Error> {
        let (set, mut data, id) = (empty_set()?, new_data(), wide(id));
        // SAFETY: the ID ends with a zero; the data is valid for the call.
        unsafe { SetupDiOpenDeviceInfoW(set.0, PCWSTR(id.as_ptr()), None, 0, Some(&mut data)) }
            .map_err(failed("opening the cable"))?;
        Ok(Self { set, data })
    }

    fn set_property(&mut self, property: SETUP_DI_REGISTRY_PROPERTY, text: &[u16]) -> Result<(), Error> {
        let bytes: Vec<u8> = text.iter().flat_map(|c| c.to_le_bytes()).collect();
        // SAFETY: the device belongs to the set.
        unsafe { SetupDiSetDeviceRegistryPropertyW(self.set.0, &mut self.data, property, Some(&bytes)) }
            .map_err(failed("describing the cable"))
    }

    /// The registry key with the cable's own settings, which installing a
    /// driver leaves alone
    fn settings(&self) -> Result<Key, Error> {
        // SAFETY: the device belongs to the set. The second call opens the key
        // if it is there already; without a section it writes nothing else.
        unsafe {
            SetupDiOpenDevRegKey(self.set.0, &self.data, DICS_FLAG_GLOBAL.0, 0, DIREG_DEV, KEY_WRITE.0).or_else(|_| {
                SetupDiCreateDevRegKeyW(
                    self.set.0,
                    &self.data,
                    DICS_FLAG_GLOBAL.0,
                    0,
                    DIREG_DEV,
                    None::<*const c_void>,
                    PCWSTR::null(),
                )
            })
        }
        .map(Key)
        .map_err(failed("opening the cable's settings"))
    }

    fn save_name(&self, name: &str) -> Result<(), Error> {
        let (key, value) = (self.settings()?, wide(NAME_VALUE));
        let name: Vec<u8> = wide(name).iter().flat_map(|c| c.to_le_bytes()).collect();
        // SAFETY: the value's name ends with a zero.
        unsafe { RegSetValueExW(key.0, PCWSTR(value.as_ptr()), None, REG_SZ, Some(&name)) }
            .ok()
            .map_err(failed("saving the name"))
    }

    /// Installs the driver from the driver store, also if the device has it
    /// already
    fn install(&self) -> Result<Applied, Error> {
        let mut restart = BOOL::default();
        // This device only, from the driver store: the other cables play on
        // SAFETY: the device belongs to the set.
        unsafe { DiInstallDevice(None, self.set.0, &self.data, None, DIINSTALLDEVICE_FLAGS(0), Some(&mut restart)) }
            .map_err(|e| match e.code() {
                code if code == ERROR_NO_DRIVER_SELECTED.to_hresult() => Error::NoDriver,
                _ => failed("installing the driver on the cable")(e),
            })?;
        Ok(applied(restart))
    }

    fn remove(&self) -> Result<Applied, Error> {
        let mut restart = BOOL::default();
        // SAFETY: the device belongs to the set.
        unsafe { DiUninstallDevice(HWND::default(), self.set.0, &self.data, 0, Some(&mut restart)) }
            .map_err(failed("removing the cable"))?;
        Ok(applied(restart))
    }
}

pub struct WindowsDevices;

impl Devices for WindowsDevices {
    fn list(&self) -> Result<Vec<Device>, Error> {
        // Also devices that are not started: their numbers are taken
        // SAFETY: plain call.
        let set = unsafe { SetupDiGetClassDevsW(None, w!("ROOT"), None, DIGCF_ALLCLASSES) }
            .map(Set)
            .map_err(failed("listing the devices"))?;
        let mut devices = Vec::new();
        for data in set.devices() {
            let ours = set.property(&data, SPDRP_HARDWAREID).is_some_and(|id| id.eq_ignore_ascii_case(HARDWARE_ID));
            if let Some(id) = set.id(&data).filter(|_| ours) {
                let name = set.name(&data).or_else(|| set.property(&data, SPDRP_FRIENDLYNAME));
                devices.push(Device { id, name, state: state(&data), rate: set.rate(&data) });
            }
        }
        Ok(devices)
    }

    fn status(&self, number: u32) -> Result<Status, Error> {
        StatusDevice::open(number)?.status()
    }

    fn create(&self, id: &str, name: &str) -> Result<Option<Applied>, Error> {
        let mut entry = Entry { set: empty_set()?, data: new_data() };
        let id = wide(id);
        // SAFETY: the texts end with a zero; the data is valid for the call.
        // Without DICD_GENERATE_ID the device gets exactly this ID.
        let created = unsafe {
            SetupDiCreateDeviceInfoW(
                entry.set.0,
                PCWSTR(id.as_ptr()),
                &GUID_DEVCLASS_MEDIA,
                PCWSTR::null(),
                None,
                SETUP_DI_DEVICE_CREATION_FLAGS(0),
                Some(&mut entry.data),
            )
        };
        match created {
            Err(e) if e.code() == ERROR_DEVINST_ALREADY_EXISTS.to_hresult() => return Ok(None),
            other => other.map_err(failed("creating the cable"))?,
        }
        // A list of texts ends with an empty one
        let mut hardware_ids = wide(HARDWARE_ID);
        hardware_ids.push(0);
        entry.set_property(SPDRP_HARDWAREID, &hardware_ids)?;
        // SAFETY: the device belongs to the set.
        unsafe { SetupDiCallClassInstaller(DIF_REGISTERDEVICE, entry.set.0, Some(&entry.data)) }
            .map_err(failed("registering the cable"))?;
        // From here on the device stays unless it is removed again
        // The driver tells Windows the name: one set here would be gone after
        // the installation
        let result = entry.save_name(name).and_then(|()| entry.install());
        if result.is_err() {
            let _ = entry.remove();
        }
        result.map(Some)
    }

    fn remove(&self, id: &str) -> Result<Applied, Error> {
        let entry = Entry::open(id)?;
        // Windows forgets who the private device belonged to with the cable,
        // but keeps its records
        let children = children(entry.data.DevInst);
        let applied = entry.remove()?;
        if applied == Applied::Now {
            for child in children {
                // An error means that it went with the cable
                let _ = Entry::open(&child).and_then(|child| child.remove());
            }
        }
        Ok(applied)
    }

    fn remove_leftovers(&self) -> Result<(), Error> {
        let enumerator = wide(CHILDREN.trim_end_matches('\\'));
        // SAFETY: the text ends with a zero.
        let set = unsafe { SetupDiGetClassDevsW(None, PCWSTR(enumerator.as_ptr()), None, DIGCF_ALLCLASSES) };
        // An error means that Windows knows no such devices
        let Ok(set) = set.map(Set) else { return Ok(()) };
        let mut result = Ok(());
        for id in set.devices().iter().filter_map(|data| set.id(data)) {
            let removed = Entry::open(&id).and_then(|entry| entry.remove());
            // One that cannot be removed does not keep the others
            result = result.and(removed.map(drop));
        }
        result
    }

    fn set_name(&self, id: &str, name: &str) -> Result<(), Error> {
        let mut entry = Entry::open(id)?;
        entry.save_name(name)?;
        // For a cable that cannot start now
        entry.set_property(SPDRP_FRIENDLYNAME, &wide(name))
    }

    fn set_rate(&self, id: &str, rate: Option<u32>) -> Result<(), Error> {
        let (key, name) = (Entry::open(id)?.settings()?, wide(SAMPLE_RATE_VALUE));
        // SAFETY: the name ends with a zero.
        let written = unsafe {
            match rate {
                Some(rate) => RegSetValueExW(key.0, PCWSTR(name.as_ptr()), None, REG_DWORD, Some(&rate.to_le_bytes())),
                None => match RegDeleteValueW(key.0, PCWSTR(name.as_ptr())) {
                    ERROR_FILE_NOT_FOUND => return Ok(()),
                    other => other,
                },
            }
        };
        written.ok().map_err(failed("saving the sample rate"))
    }

    fn reinstall(&self, id: &str) -> Result<Applied, Error> {
        let mut entry = Entry::open(id)?;
        let applied = entry.install()?;
        // The driver only runs again after the restart, and the installation
        // has cleared the name. The new rate counts, whatever happens here.
        if let Some(name) = entry.set.name(&entry.data).filter(|_| applied == Applied::AfterRestart) {
            let _ = entry.set_property(SPDRP_FRIENDLYNAME, &wide(&name));
        }
        Ok(applied)
    }

    fn restart(&self, id: &str) -> Result<Applied, Error> {
        let entry = Entry::open(id)?;
        let params = SP_PROPCHANGE_PARAMS {
            ClassInstallHeader: SP_CLASSINSTALL_HEADER {
                cbSize: size_of::<SP_CLASSINSTALL_HEADER>() as u32,
                InstallFunction: DIF_PROPERTYCHANGE,
            },
            StateChange: DICS_PROPCHANGE,
            Scope: DICS_FLAG_GLOBAL,
            HwProfile: 0,
        };
        let mut install =
            SP_DEVINSTALL_PARAMS_W { cbSize: size_of::<SP_DEVINSTALL_PARAMS_W>() as u32, ..Default::default() };
        // SAFETY: the device belongs to the set; the structures are valid for
        // the calls and have their sizes set.
        unsafe {
            SetupDiSetClassInstallParamsW(
                entry.set.0,
                Some(&entry.data),
                Some(&raw const params.ClassInstallHeader),
                size_of::<SP_PROPCHANGE_PARAMS>() as u32,
            )
            .and_then(|()| SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, entry.set.0, Some(&entry.data)))
            .and_then(|()| SetupDiGetDeviceInstallParamsW(entry.set.0, Some(&entry.data), &mut install))
        }
        .map_err(failed("restarting the cable"))?;
        Ok(applied(install.Flags.0 & (DI_NEEDREBOOT.0 | DI_NEEDRESTART.0) != 0))
    }
}
