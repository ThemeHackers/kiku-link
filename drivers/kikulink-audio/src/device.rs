//! A cable's device: root-enumerated, no hardware behind it. Every cable is
//! one such device, and everything it needs is in the device's context, so
//! any number of them work side by side.

use core::ptr::null_mut;

use wdk_sys::{
    NTSTATUS, PWDFDEVICE_INIT, ULONG, WDF_PNPPOWER_EVENT_CALLBACKS, WDFCMRESLIST, WDFDEVICE, WDFDRIVER,
    call_unsafe_wdf_function_binding,
};

use crate::acx::{ACX_DEVICE_CONFIG, ACXCIRCUIT, acx_call, device_init_config};
use crate::cable::Cable;
use crate::endpoint::{self, End};
use crate::interface;
use crate::reader::{self, Reader};
use crate::wdf::{assign_name, attributes_with, check, context, hardware_key_number, status, utf16};

/// audio_driver_proto::cable::SAMPLE_RATE_VALUE
static SAMPLE_RATE: [u16; 10] = utf16(b"SampleRate");
/// audio_driver_proto::cable::NAME_VALUE
static CABLE_NAME: [u16; 9] = utf16(b"CableName");

struct DeviceContext {
    reader: Reader,
    cable: Cable,
    /// Created with the device; ACX publishes them when the device starts
    circuits: [ACXCIRCUIT; 2],
}
context!(DeviceContext, DEVICE_CONTEXT_INFO, device_context);

/// The app's reads of `device`'s audio.
///
/// # Safety
/// `device` is the audio device, live for as long as the reference is used,
/// and add_device has filled in its context.
pub unsafe fn reader<'a>(device: WDFDEVICE) -> &'a Reader {
    // SAFETY: guaranteed by the caller.
    unsafe { &(*device_context(device.cast())).reader }
}

/// What connects the two ends of the cable `device` stands for.
///
/// # Safety
/// As [`reader`].
pub unsafe fn cable<'a>(device: WDFDEVICE) -> &'a Cable {
    // SAFETY: guaranteed by the caller.
    unsafe { &(*device_context(device.cast())).cable }
}

pub unsafe extern "C" fn evt_device_add(_driver: WDFDRIVER, init: PWDFDEVICE_INIT) -> NTSTATUS {
    // SAFETY: WDF calls this at PASSIVE_LEVEL with a valid init structure.
    status(unsafe { add_device(init) })
}

/// # Safety
/// `init` comes from EvtDriverDeviceAdd, at PASSIVE_LEVEL.
unsafe fn add_device(mut init: PWDFDEVICE_INIT) -> Result<(), NTSTATUS> {
    let mut init_config = device_init_config();
    // SAFETY: init is valid until WdfDeviceCreate takes it over.
    check(unsafe { acx_call!(AcxDeviceInitInitialize(init, &mut init_config)) })?;

    let mut callbacks = WDF_PNPPOWER_EVENT_CALLBACKS {
        Size: size_of::<WDF_PNPPOWER_EVENT_CALLBACKS>() as ULONG,
        EvtDevicePrepareHardware: Some(evt_prepare_hardware),
        EvtDeviceReleaseHardware: Some(evt_release_hardware),
        ..Default::default()
    };
    // SAFETY: as above; WDF copies the callbacks.
    unsafe { call_unsafe_wdf_function_binding!(WdfDeviceInitSetPnpPowerEventCallbacks, init, &mut callbacks) };

    let mut attributes = attributes_with(&DEVICE_CONTEXT_INFO);
    let mut device: WDFDEVICE = null_mut();
    // SAFETY: all pointers are valid for the call.
    check(unsafe { call_unsafe_wdf_function_binding!(WdfDeviceCreate, &mut init, &mut attributes, &mut device) })?;

    let mut config = ACX_DEVICE_CONFIG::init();
    // SAFETY: the device was created above.
    check(unsafe { acx_call!(AcxDeviceInitialize(device, &mut config)) })?;

    // SAFETY: the device exists and has a DeviceContext; no other callback
    // of it runs before this function returns.
    unsafe {
        // Before the circuits are there, as Windows names the endpoints after
        // the device
        assign_name(device, &CABLE_NAME);
        let rate = hardware_key_number(device, &SAMPLE_RATE);
        let names = interface::names(device);
        interface::describe(device, &names)?;
        let context = DeviceContext {
            reader: Reader::new(device)?,
            cable: Cable::new(device)?,
            circuits: [
                endpoint::create(device, End::Speaker, &names[0], rate)?,
                endpoint::create(device, End::Microphone, &names[1], rate)?,
            ],
        };
        device_context(device.cast()).write(context);
        reader::create_devices(device)
    }
}

unsafe extern "C" fn evt_prepare_hardware(
    device: WDFDEVICE,
    _raw: WDFCMRESLIST,
    _translated: WDFCMRESLIST,
) -> NTSTATUS {
    // SAFETY: the device has a DeviceContext, filled in by add_device.
    let [speaker, microphone] = unsafe { (*device_context(device.cast())).circuits };
    // SAFETY: the circuits belong to this device. If the second one fails,
    // the device does not start, and the first one goes again.
    status(unsafe {
        check(acx_call!(AcxDeviceAddCircuit(device, speaker))).and_then(|()| {
            check(acx_call!(AcxDeviceAddCircuit(device, microphone))).inspect_err(|_| {
                let _ = acx_call!(AcxDeviceRemoveCircuit(device, speaker));
            })
        })
    })
}

unsafe extern "C" fn evt_release_hardware(device: WDFDEVICE, _translated: WDFCMRESLIST) -> NTSTATUS {
    // SAFETY: as in evt_prepare_hardware. Both go, whatever the first says.
    unsafe {
        let [speaker, microphone] = (*device_context(device.cast())).circuits;
        let results = [microphone, speaker].map(|circuit| acx_call!(AcxDeviceRemoveCircuit(device, circuit)));
        if results[0] < 0 { results[0] } else { results[1] }
    }
}
