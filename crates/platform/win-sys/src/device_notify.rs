//! Notifications that a USB adapter arrived or left, without a window
//!
//! The core may be a service without a window for WM_DEVICECHANGE, so it
//! subscribes with CM_Register_Notification to three device interface
//! classes:
//!
//! - GUID_DEVINTERFACE_USB_DEVICE, which every USB device has and the
//!   adapter list is made from ([`crate::usb_adapters::enumerate`])
//! - the one WinUSB registers for adapters BlueCaster bound to it
//!   ([`crate::driver::INTERFACE_GUID`])
//! - the one of BlueCaster's own driver
//!
//! The last two arrive once the driver runs the adapter: it can be opened
//! from then on.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_MapCrToWin32Err, CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL,
    CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_EVENT_DATA_0_0, CM_NOTIFY_FILTER,
    CM_NOTIFY_FILTER_0, CM_NOTIFY_FILTER_0_0, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification,
    CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
};
use windows::Win32::Devices::Usb::GUID_DEVINTERFACE_USB_DEVICE;
use windows::Win32::Foundation::{ERROR_GEN_FAILURE, ERROR_SUCCESS};
use windows::core::GUID;

pub use os_api::adapters::AdapterEvent;

type Callback = Box<dyn Fn(AdapterEvent) + Send + Sync + 'static>;

/// A registration for the arrival and removal of USB devices; unregisters
/// on drop. Never drop it in its own callback: unregistering waits for the
/// callbacks that run, so that would wait for itself.
pub struct AdapterNotifier {
    handles: Vec<HCMNOTIFICATION>,
    // Boxed twice so the context pointer handed to Windows stays the same
    // wherever the AdapterNotifier moves. Freed only after unregistering.
    callback: *mut Callback,
}

// SAFETY: the registrations are process-wide (not tied to a thread) and may
// be unregistered from any thread; the callback they point to is Send + Sync.
unsafe impl Send for AdapterNotifier {}
// SAFETY: AdapterNotifier has no methods taking &self that touch its fields.
unsafe impl Sync for AdapterNotifier {}

/// A GUID as the registry writes it ("{...}")
fn guid(text: &str) -> GUID {
    GUID::try_from(text.trim_matches(['{', '}'])).expect("a GUID constant of this program")
}

impl AdapterNotifier {
    /// Registers `callback`. It runs on a thread of Windows, so it should
    /// only pass the event on (send on a channel).
    pub fn new(callback: impl Fn(AdapterEvent) + Send + Sync + 'static) -> windows::core::Result<AdapterNotifier> {
        let classes = [
            GUID_DEVINTERFACE_USB_DEVICE,
            guid(crate::driver::INTERFACE_GUID),
            guid(driver_info::binding::OWN_DRIVER_INTERFACE_GUID),
        ];
        let callback: *mut Callback = Box::into_raw(Box::new(Box::new(callback)));
        // Dropped on an error: ends the registrations made before it
        let mut notifier = AdapterNotifier { handles: Vec::with_capacity(classes.len()), callback };
        for class in classes {
            let filter = CM_NOTIFY_FILTER {
                cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
                FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
                u: CM_NOTIFY_FILTER_0 { DeviceInterface: CM_NOTIFY_FILTER_0_0 { ClassGuid: class } },
                ..Default::default()
            };
            let mut handle = HCMNOTIFICATION::default();
            // SAFETY: the filter has its size set and is valid for the call,
            // as is the out pointer; the context stays valid until Drop has
            // unregistered.
            let cr = unsafe {
                CM_Register_Notification(
                    &filter,
                    Some(callback.cast_const().cast()),
                    Some(on_device_event),
                    &mut handle,
                )
            };
            if cr != CR_SUCCESS {
                // SAFETY: takes and returns plain numbers.
                let error = unsafe { CM_MapCrToWin32Err(cr, ERROR_GEN_FAILURE.0) };
                tracing::debug!("device notifications: CM_Register_Notification failed (CONFIGRET {})", cr.0);
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(error)));
            }
            notifier.handles.push(handle);
        }
        tracing::debug!("device notifications: {} interface classes registered", notifier.handles.len());
        Ok(notifier)
    }
}

impl Drop for AdapterNotifier {
    fn drop(&mut self) {
        let mut ended = true;
        for handle in self.handles.drain(..) {
            // SAFETY: `handle` came from a successful registration and is
            // unregistered only here.
            let cr = unsafe { CM_Unregister_Notification(handle) };
            if cr != CR_SUCCESS {
                tracing::warn!("device notifications: unregistering failed (CONFIGRET {})", cr.0);
                ended = false;
            }
        }
        // A callback might still come after a failure: leak the closure
        // rather than free memory Windows may call into
        if ended {
            // SAFETY: CM_Unregister_Notification returns once no callback
            // runs and none will; the pointer came from Box::into_raw.
            drop(unsafe { Box::from_raw(self.callback) });
        }
    }
}

/// The device instance ID in a device interface's path:
/// `\\?\USB#VID_0BDA&PID_8771#00E04C239987#{class}` is of
/// `USB\VID_0BDA&PID_8771\00E04C239987`. Read from the text, as a removed
/// device cannot be asked any more.
fn instance_id(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\").or_else(|| path.strip_prefix(r"\??\"))?;
    let (id, _class) = rest.rsplit_once('#')?;
    (!id.is_empty()).then(|| id.replace('#', r"\"))
}

unsafe extern "system" fn on_device_event(
    _notification: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    data: *const CM_NOTIFY_EVENT_DATA,
    size: u32,
) -> u32 {
    let arrived = match action {
        CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL => true,
        CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL => false,
        _ => return ERROR_SUCCESS.0,
    };
    let link_at =
        std::mem::offset_of!(CM_NOTIFY_EVENT_DATA, u) + std::mem::offset_of!(CM_NOTIFY_EVENT_DATA_0_0, SymbolicLink);
    let units = (size as usize).saturating_sub(link_at) / 2;
    if data.is_null() || units == 0 {
        return ERROR_SUCCESS.0;
    }
    // SAFETY: for these two actions Windows passes `size` bytes of event
    // data whose union holds DeviceInterface; the path at its end reaches at
    // most to `size`. Read through pointers, as the structure declares one
    // character of it only.
    let (class, link) = unsafe {
        let class = std::ptr::addr_of!((*data).u.DeviceInterface.ClassGuid).read_unaligned();
        (class, std::slice::from_raw_parts(data.cast::<u8>().add(link_at).cast::<u16>(), units))
    };
    let path = String::from_utf16_lossy(link.split(|&c| c == 0).next().unwrap_or_default());
    let event = AdapterEvent {
        arrived,
        bound: class != GUID_DEVINTERFACE_USB_DEVICE,
        system_driver: false,
        instance_id: instance_id(&path).unwrap_or_default(),
    };
    // SAFETY: the context is the Callback box registered in
    // AdapterNotifier::new, alive until it is unregistered.
    let callback = unsafe { &*context.cast::<Callback>() };
    // A panic must not unwind into Windows (it would abort the process)
    if catch_unwind(AssertUnwindSafe(|| callback(event))).is_err() {
        tracing::error!("device notifications: the callback panicked");
    }
    ERROR_SUCCESS.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Only listens: no device is opened or changed
    #[test]
    fn registers_and_unregisters() {
        let seen = Arc::new(Mutex::new(0usize));
        let count = seen.clone();
        let notifier = AdapterNotifier::new(move |_| *count.lock().unwrap() += 1).expect("register");
        assert_eq!(notifier.handles.len(), 3);
        // Moving it must not invalidate the registered context
        let moved = std::thread::spawn(move || notifier).join().unwrap();
        drop(moved);
        // The closure went with it: nothing holds the counter any more
        assert_eq!(Arc::strong_count(&seen), 1);
    }

    /// What Windows passes, built by hand
    fn event_data(class: GUID, path: &str) -> Vec<u32> {
        let link_at = std::mem::offset_of!(CM_NOTIFY_EVENT_DATA, u)
            + std::mem::offset_of!(CM_NOTIFY_EVENT_DATA_0_0, SymbolicLink);
        let mut bytes = vec![0u8; link_at];
        let at = std::mem::offset_of!(CM_NOTIFY_EVENT_DATA, u);
        bytes[at..at + 4].copy_from_slice(&class.data1.to_le_bytes());
        bytes[at + 4..at + 6].copy_from_slice(&class.data2.to_le_bytes());
        bytes[at + 6..at + 8].copy_from_slice(&class.data3.to_le_bytes());
        bytes[at + 8..at + 16].copy_from_slice(&class.data4);
        bytes.extend(path.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect()
    }

    #[test]
    fn a_notification_becomes_an_event() {
        let seen: Arc<Mutex<Vec<(bool, bool, String)>>> = Arc::default();
        let to = seen.clone();
        let callback: Callback =
            Box::new(move |e: AdapterEvent| to.lock().unwrap().push((e.arrived, e.bound, e.instance_id)));
        let send = |action, data: &[u32], size: usize| {
            // SAFETY: the context is a Callback that outlives the call, the
            // data is at least `size` bytes and aligned for the structure.
            unsafe {
                on_device_event(
                    HCMNOTIFICATION::default(),
                    std::ptr::from_ref(&callback).cast(),
                    action,
                    data.as_ptr().cast(),
                    size as u32,
                )
            }
        };
        let usb = event_data(GUID_DEVINTERFACE_USB_DEVICE, r"\\?\USB#VID_0BDA&PID_8771#0123#{a5dcbf10}");
        let own =
            event_data(guid(driver_info::binding::OWN_DRIVER_INTERFACE_GUID), r"\\?\USB#VID_1&PID_2&MI_00#7&1#{1f}");
        send(CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, &usb, usb.len() * 4);
        send(CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, &own, own.len() * 4);
        // Another action, and data too short for a path: no event
        send(CM_NOTIFY_ACTION(6), &usb, usb.len() * 4);
        send(CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, &usb, 8);
        assert_eq!(
            *seen.lock().unwrap(),
            [
                (true, false, r"USB\VID_0BDA&PID_8771\0123".to_string()),
                (false, true, r"USB\VID_1&PID_2&MI_00\7&1".to_string())
            ]
        );
    }

    /// This PC's USB devices: the path of each names the instance ID
    /// SetupAPI gives for it
    #[test]
    fn the_paths_of_this_pc_name_their_devices() {
        assert_eq!(instance_id("nonsense"), None);
        for d in crate::usb_adapters::enumerate(false).unwrap_or_default() {
            if !d.device_path.is_empty() {
                let id = instance_id(&d.device_path).unwrap_or_default();
                assert!(id.eq_ignore_ascii_case(&d.instance_id), "a device's path does not name it");
            }
        }
    }
}
