//! Small wrappers over the WDF calls the driver makes: object contexts,
//! attribute initialisers and the spin lock.

use core::mem::{size_of, size_of_val};
use core::ptr::null_mut;

use audio_driver_proto::cable::MAX_NAME;
use wdk_sys::{
    _WDF_EXECUTION_LEVEL, _WDF_SYNCHRONIZATION_SCOPE, DEVPROPKEY, GUID, KEY_READ, NTSTATUS, PLUGPLAY_REGKEY_DEVICE,
    REG_DWORD, REG_SZ, ULONG, UNICODE_STRING, WDF_DEVICE_PROPERTY_DATA, WDF_OBJECT_ATTRIBUTES,
    WDF_OBJECT_CONTEXT_TYPE_INFO, WDFDEVICE, WDFKEY, WDFOBJECT, WDFSPINLOCK, call_unsafe_wdf_function_binding,
};

/// DEVPKEY_Device_FriendlyName (devpkey.h)
static FRIENDLY_NAME: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID {
        Data1: 0xA45C_254E,
        Data2: 0xDF1C,
        Data3: 0x4EFD,
        Data4: [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0],
    },
    pid: 14,
};
/// DEVPKEY_Device_InstanceId (devpkey.h)
static INSTANCE_ID: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID {
        Data1: 0x78C3_4FC8,
        Data2: 0x104A,
        Data3: 0x4ACA,
        Data4: [0x9E, 0xA4, 0x52, 0x4D, 0x52, 0x99, 0x6E, 0x57],
    },
    pid: 256,
};
/// devpropdef.h
const DEVPROP_TYPE_STRING: ULONG = 0x12;
/// wdm.h: the property is still there after a restart
const PLUGPLAY_PROPERTY_PERSISTENT: ULONG = 1;

/// ASCII text as the UTF-16 Windows wants
pub const fn utf16<const N: usize>(ascii: &[u8; N]) -> [u16; N] {
    let mut text = [0; N];
    let mut i = 0;
    while i < N {
        text[i] = ascii[i] as u16;
        i += 1;
    }
    text
}

/// Ok for a success status, the status itself otherwise
pub fn check(status: NTSTATUS) -> Result<(), NTSTATUS> {
    if status >= 0 { Ok(()) } else { Err(status) }
}

/// The status a callback returns for a result
pub fn status(result: Result<(), NTSTATUS>) -> NTSTATUS {
    result.err().unwrap_or(wdk_sys::STATUS_SUCCESS)
}

/// A WDF_OBJECT_CONTEXT_TYPE_INFO in a static (it points at itself)
#[repr(transparent)]
pub struct ContextTypeInfo(pub WDF_OBJECT_CONTEXT_TYPE_INFO);

// SAFETY: written once at compile time, only read afterwards; the raw
// pointers inside point at 'static data.
unsafe impl Sync for ContextTypeInfo {}

/// Declares a context type: `context!(DeviceContext, DEVICE_CONTEXT_INFO,
/// device_context)` makes the static type info and
/// `unsafe fn device_context(WDFOBJECT) -> *mut DeviceContext`.
/// WDF zero-fills every new context.
macro_rules! context {
    ($ty:ty, $info:ident, $getter:ident) => {
        static $info: $crate::wdf::ContextTypeInfo =
            $crate::wdf::ContextTypeInfo(wdk_sys::WDF_OBJECT_CONTEXT_TYPE_INFO {
                Size: core::mem::size_of::<wdk_sys::WDF_OBJECT_CONTEXT_TYPE_INFO>() as wdk_sys::ULONG,
                ContextName: concat!(stringify!($ty), "\0").as_ptr().cast(),
                ContextSize: core::mem::size_of::<$ty>(),
                // Its own address, as WDF_DECLARE_CONTEXT_TYPE sets it
                UniqueType: &raw const $info.0,
                EvtDriverGetUniqueContextType: None,
            });

        /// The context of `handle`.
        ///
        /// # Safety
        /// `handle` is a live WDF object created with this context type.
        unsafe fn $getter(handle: wdk_sys::WDFOBJECT) -> *mut $ty {
            // SAFETY: the caller guarantees the handle and its context type.
            unsafe {
                wdk_sys::call_unsafe_wdf_function_binding!(WdfObjectGetTypedContextWorker, handle, $info.0.UniqueType)
            }
            .cast::<$ty>()
        }
    };
}
pub(crate) use context;

/// WDF_OBJECT_ATTRIBUTES_INIT
pub fn attributes() -> WDF_OBJECT_ATTRIBUTES {
    WDF_OBJECT_ATTRIBUTES {
        Size: size_of::<WDF_OBJECT_ATTRIBUTES>() as ULONG,
        ExecutionLevel: _WDF_EXECUTION_LEVEL::WdfExecutionLevelInheritFromParent,
        SynchronizationScope: _WDF_SYNCHRONIZATION_SCOPE::WdfSynchronizationScopeInheritFromParent,
        ..Default::default()
    }
}

/// WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE
pub fn attributes_with(info: &'static ContextTypeInfo) -> WDF_OBJECT_ATTRIBUTES {
    WDF_OBJECT_ATTRIBUTES { ContextTypeInfo: &raw const info.0, ..attributes() }
}

/// Attributes of an object WDF deletes with `parent`
pub fn attributes_parent(parent: WDFOBJECT) -> WDF_OBJECT_ATTRIBUTES {
    WDF_OBJECT_ATTRIBUTES { ParentObject: parent, ..attributes() }
}

/// The value `name` in the device's hardware key, if it has the type `ty` and
/// fits into `value`: how many bytes it has.
///
/// # Safety
/// `device` is live, at PASSIVE_LEVEL.
unsafe fn hardware_key_value(device: WDFDEVICE, name: &'static [u16], ty: ULONG, value: &mut [u16]) -> Option<usize> {
    let bytes = size_of_val(name) as u16;
    let name = UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: name.as_ptr().cast_mut() };
    let mut key: WDFKEY = null_mut();
    let (mut length, mut found) = (0, 0);
    // SAFETY: all pointers are valid for the calls, `value` for as many bytes
    // as it is said to have; the key is closed before the function returns.
    unsafe {
        let opened = call_unsafe_wdf_function_binding!(
            WdfDeviceOpenRegistryKey,
            device,
            PLUGPLAY_REGKEY_DEVICE,
            KEY_READ,
            null_mut(),
            &mut key
        );
        check(opened).ok()?;
        let read = call_unsafe_wdf_function_binding!(
            WdfRegistryQueryValue,
            key,
            &name,
            size_of_val(value) as ULONG,
            value.as_mut_ptr().cast(),
            &mut length,
            &mut found
        );
        call_unsafe_wdf_function_binding!(WdfRegistryClose, key);
        check(read).ok()?;
    }
    (found == ty).then_some(length as usize)
}

/// A number in the device's hardware key; None if it is not there.
///
/// # Safety
/// As [`hardware_key_value`].
pub unsafe fn hardware_key_number(device: WDFDEVICE, name: &'static [u16]) -> Option<u32> {
    let mut value = [0; 2];
    // SAFETY: guaranteed by the caller.
    let bytes = unsafe { hardware_key_value(device, name, REG_DWORD, &mut value)? };
    (bytes == 4).then(|| u32::from(value[0]) | u32::from(value[1]) << 16)
}

/// The device's instance ID, if it is ASCII and fits into `buffer`.
///
/// # Safety
/// `device` is live, at PASSIVE_LEVEL.
pub unsafe fn instance_id(device: WDFDEVICE, buffer: &mut [u8; 80]) -> Option<&str> {
    let mut property = WDF_DEVICE_PROPERTY_DATA {
        Size: size_of::<WDF_DEVICE_PROPERTY_DATA>() as ULONG,
        PropertyKey: &INSTANCE_ID,
        // LOCALE_NEUTRAL
        Lcid: 0,
        Flags: 0,
    };
    let (mut wide, mut bytes, mut ty) = ([0u16; 80], 0, 0);
    // SAFETY: all pointers are valid for the call, `wide` for the size given.
    check(unsafe {
        call_unsafe_wdf_function_binding!(
            WdfDeviceQueryPropertyEx,
            device,
            &mut property,
            size_of_val(&wide) as ULONG,
            wide.as_mut_ptr().cast(),
            &mut bytes,
            &mut ty
        )
    })
    .ok()?;
    let length = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    for (to, from) in buffer.iter_mut().zip(&wide[..length]) {
        *to = u8::try_from(*from).ok().filter(u8::is_ascii)?;
    }
    core::str::from_utf8(&buffer[..length]).ok()
}

/// Gives the device the name in its hardware key, where Windows' lists and
/// the names of the audio endpoints take it from. Without one, or if it is
/// too long, the device keeps the name Windows has for it.
///
/// # Safety
/// As [`hardware_key_value`].
pub unsafe fn assign_name(device: WDFDEVICE, value_name: &'static [u16]) {
    // Always ends with a zero, whether or not the registry's text does
    let mut name = [0; MAX_NAME + 2];
    // SAFETY: guaranteed by the caller.
    let read = unsafe { hardware_key_value(device, value_name, REG_SZ, &mut name[..MAX_NAME + 1]) };
    let length = name.iter().position(|&c| c == 0).unwrap_or(0);
    if read.is_none() || length == 0 {
        return;
    }
    let mut property = WDF_DEVICE_PROPERTY_DATA {
        Size: size_of::<WDF_DEVICE_PROPERTY_DATA>() as ULONG,
        PropertyKey: &FRIENDLY_NAME,
        // LOCALE_NEUTRAL
        Lcid: 0,
        Flags: PLUGPLAY_PROPERTY_PERSISTENT,
    };
    // SAFETY: the property and the name, with its zero, are valid for the
    // call. A cable without its name still works, so a failure is ignored.
    let _ = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfDeviceAssignProperty,
            device,
            &mut property,
            DEVPROP_TYPE_STRING,
            ((length + 1) * size_of::<u16>()) as ULONG,
            name.as_mut_ptr().cast()
        )
    };
}

/// Runs `f` while holding `lock` (IRQL is DISPATCH_LEVEL inside).
///
/// # Safety
/// `lock` is a live spin lock the caller does not hold, at IRQL <= DISPATCH_LEVEL.
pub unsafe fn locked<R>(lock: WDFSPINLOCK, f: impl FnOnce() -> R) -> R {
    // SAFETY: guaranteed by the caller.
    unsafe { call_unsafe_wdf_function_binding!(WdfSpinLockAcquire, lock) };
    let result = f();
    // SAFETY: acquired above.
    unsafe { call_unsafe_wdf_function_binding!(WdfSpinLockRelease, lock) };
    result
}
