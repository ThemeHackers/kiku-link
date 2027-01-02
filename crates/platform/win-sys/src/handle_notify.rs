//! Notifications that the device behind an open handle is about to go
//! (disabled, updated or removed)
//!
//! A handle keeps Windows from disabling or updating its device: it asks
//! first (CM_NOTIFY_ACTION_DEVICEQUERYREMOVE), and the answer is a closed
//! handle by the time the callback returns.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_MapCrToWin32Err, CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEQUERYREMOVE, CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED,
    CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE, CM_NOTIFY_ACTION_DEVICEREMOVEPENDING, CM_NOTIFY_EVENT_DATA,
    CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0, CM_NOTIFY_FILTER_0_1, CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE,
    CM_Register_Notification, CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
};
use windows::Win32::Foundation::{ERROR_GEN_FAILURE, ERROR_SUCCESS};

use crate::driver_port::DriverFile;
use crate::usb_isoch::Win32Error;

/// What Windows says about the device
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandleEvent {
    /// It is to be stopped: the handle must be closed when the callback
    /// returns, or Windows gives up
    QueryRemove,
    /// Somebody else refused: the device stays
    QueryRemoveFailed,
    /// It is being removed
    RemovePending,
    /// It is gone
    RemoveComplete,
}

type Callback = Box<dyn Fn(HandleEvent) + Send + Sync + 'static>;

/// A registration for the device of one open handle; unregisters on drop.
/// Drop waits for a running callback: a callback that waits for the handle's
/// owner needs the handle closed before this is dropped, and never drops
/// this itself.
pub struct HandleNotifier {
    handle: HCMNOTIFICATION,
    // Boxed twice so the context pointer handed to Windows stays the same
    // wherever the HandleNotifier moves. Freed only after unregistering.
    callback: *mut Callback,
}

// SAFETY: the registration is process-wide (not tied to a thread) and may be
// unregistered from any thread; the callback it points to is Send + Sync.
unsafe impl Send for HandleNotifier {}

impl HandleNotifier {
    /// Registers `callback` for the device of `file`. It runs on a thread of
    /// Windows.
    pub fn new(
        file: &DriverFile,
        callback: impl Fn(HandleEvent) + Send + Sync + 'static,
    ) -> Result<HandleNotifier, Win32Error> {
        let filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE,
            u: CM_NOTIFY_FILTER_0 { DeviceHandle: CM_NOTIFY_FILTER_0_1 { hTarget: file.raw() } },
            ..Default::default()
        };
        let callback: *mut Callback = Box::into_raw(Box::new(Box::new(callback)));
        let mut handle = HCMNOTIFICATION::default();
        // SAFETY: the filter has its size set, its handle is open (borrowed
        // file) and it is valid for the call, as is the out pointer; the
        // context stays valid until Drop has unregistered.
        let cr = unsafe {
            CM_Register_Notification(&filter, Some(callback.cast_const().cast()), Some(on_handle_event), &mut handle)
        };
        if cr != CR_SUCCESS {
            // SAFETY: not registered, so nothing else has the pointer from
            // Box::into_raw above.
            drop(unsafe { Box::from_raw(callback) });
            // SAFETY: takes and returns plain numbers.
            return Err(unsafe { CM_MapCrToWin32Err(cr, ERROR_GEN_FAILURE.0) });
        }
        Ok(HandleNotifier { handle, callback })
    }
}

impl Drop for HandleNotifier {
    fn drop(&mut self) {
        // SAFETY: from a successful registration, unregistered only here.
        let cr = unsafe { CM_Unregister_Notification(self.handle) };
        if cr == CR_SUCCESS {
            // SAFETY: CM_Unregister_Notification returns once no callback
            // runs and none will; the pointer came from Box::into_raw.
            drop(unsafe { Box::from_raw(self.callback) });
        } else {
            // A callback might still come: the closure is leaked rather than
            // memory freed that Windows may call into
            tracing::warn!("device handle notification: unregistering failed (CONFIGRET {})", cr.0);
        }
    }
}

fn event(action: CM_NOTIFY_ACTION) -> Option<HandleEvent> {
    match action {
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVE => Some(HandleEvent::QueryRemove),
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED => Some(HandleEvent::QueryRemoveFailed),
        CM_NOTIFY_ACTION_DEVICEREMOVEPENDING => Some(HandleEvent::RemovePending),
        CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE => Some(HandleEvent::RemoveComplete),
        _ => None,
    }
}

unsafe extern "system" fn on_handle_event(
    _notification: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _data: *const CM_NOTIFY_EVENT_DATA,
    _size: u32,
) -> u32 {
    if let Some(event) = event(action) {
        // SAFETY: the context is the Callback box registered in
        // HandleNotifier::new, alive until it is unregistered.
        let callback = unsafe { &*context.cast::<Callback>() };
        // A panic must not unwind into Windows (it would abort the process)
        if catch_unwind(AssertUnwindSafe(|| callback(event))).is_err() {
            tracing::error!("device handle notification: the callback panicked");
        }
    }
    // Any other answer to a query would veto it
    ERROR_SUCCESS.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn the_callback_gets_the_events_of_the_handle_only() {
        let seen: Arc<Mutex<Vec<HandleEvent>>> = Arc::default();
        let to = seen.clone();
        let callback: Callback = Box::new(move |e| to.lock().unwrap().push(e));
        for action in 0..10 {
            // SAFETY: the context is a Callback that outlives the call; the
            // event data is not read.
            let answer = unsafe {
                on_handle_event(
                    HCMNOTIFICATION::default(),
                    std::ptr::from_ref(&callback).cast(),
                    CM_NOTIFY_ACTION(action),
                    std::ptr::null(),
                    0,
                )
            };
            assert_eq!(answer, ERROR_SUCCESS.0);
        }
        use HandleEvent::*;
        assert_eq!(*seen.lock().unwrap(), [QueryRemove, QueryRemoveFailed, RemovePending, RemoveComplete]);
    }
}
