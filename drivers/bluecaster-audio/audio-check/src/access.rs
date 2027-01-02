//! Who may open the private devices, as Windows applies it. What the driver
//! asks for is not enough to know: the settings of the device's setup class
//! come first.

use audio_cables::private_device;
use windows::Win32::Foundation::{CloseHandle, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, READ_CONTROL,
};
use windows::core::{PCWSTR, PWSTR, Result};

use crate::Outcome;

/// SYSTEM and administrators
const PRIVATE: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";
/// Also reading for those who are signed in
const STATUS: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;IU)";

pub fn check() -> Outcome {
    let devices = [("audio", PRIVATE, private_device::paths()), ("status", STATUS, private_device::status_paths())];
    let mut wrong = 0;
    for (what, wanted, paths) in devices {
        let paths = paths.map_err(|e| e.to_string())?;
        if paths.is_empty() {
            return Err("no cable is running".into());
        }
        for path in paths {
            let access = access(&path.path).map_err(|e| format!("reading who may open the {what} device: {e}"))?;
            let cable = path.number.map_or_else(|| "-".into(), |n| n.to_string());
            println!("cable {cable}, {what} device: {access}");
            wrong += usize::from(access != wanted);
        }
    }
    if wrong > 0 {
        return Err(format!("{wrong} devices are open to others than they should be"));
    }
    println!("PASS");
    Ok(())
}

/// Its access list, as text (SDDL)
fn access(path: &[u16]) -> Result<String> {
    // SAFETY: the path ends with a zero. Windows allocates the descriptor
    // and the text, which are freed once each after their last use.
    unsafe {
        let device = CreateFileW(
            PCWSTR(path.as_ptr()),
            READ_CONTROL.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )?;
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let read = GetSecurityInfo(
            device,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            Some(&mut descriptor),
        );
        let _ = CloseHandle(device);
        read.ok()?;
        let mut text = PWSTR::null();
        let converted = ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut text,
            None,
        );
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        converted?;
        let access = text.to_string();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        Ok(access?)
    }
}
