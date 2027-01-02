//! The two ends of a cable: a speaker apps play to and a microphone apps
//! record from. Each is an ACX circuit with one pin apps stream through and
//! one bridge pin that stands for the speaker or the microphone itself.
//! The speaker also has a volume and a mute ([`crate::volume`]).

use core::ptr::null_mut;

use wdk_sys::{GUID, NTSTATUS, STATUS_INSUFFICIENT_RESOURCES, STATUS_NOT_SUPPORTED, WDFDEVICE};

use crate::acx::{
    _ACX_CIRCUIT_TYPE, _ACX_PIN_COMMUNICATION, _ACX_PIN_TYPE, ACX_PIN_CALLBACKS, ACX_PIN_CONFIG, ACXCIRCUIT,
    ACXDATAFORMAT, ACXOBJECTBAG, ACXPIN, PACXCIRCUIT_INIT, PACXSTREAM_INIT, acx_call, data_format_config, pin_config,
};
use crate::format::{self, KSCATEGORY_AUDIO, KSNODETYPE_MICROPHONE, KSNODETYPE_SPEAKER};
use crate::interface::Name;
use crate::wdf::{attributes_parent, check, status};
use crate::{capture, stream, volume};

/// Which end of the cable
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum End {
    Speaker,
    Microphone,
}

// Identify the kinds of circuit. The circuits of all cables have the same
// ones, as those of several equal sound cards do.
/// {5F3C1B0E-7D0A-4B52-9C55-3E1D6A8F2B71}
static SPEAKER_ID: GUID =
    GUID { Data1: 0x5F3C_1B0E, Data2: 0x7D0A, Data3: 0x4B52, Data4: [0x9C, 0x55, 0x3E, 0x1D, 0x6A, 0x8F, 0x2B, 0x71] };
/// {5F3C1B0E-7D0A-4B52-9C55-3E1D6A8F2B72}
static MICROPHONE_ID: GUID =
    GUID { Data1: 0x5F3C_1B0E, Data2: 0x7D0A, Data3: 0x4B52, Data4: [0x9C, 0x55, 0x3E, 0x1D, 0x6A, 0x8F, 0x2B, 0x72] };

/// Creates the circuit of one end; WDF deletes it with the device. `name`:
/// the reference string of its interfaces ([`crate::interface`]). `rate`:
/// the only sample rate to offer, or None for all of them.
///
/// # Safety
/// `device` is live and initialised for ACX, at PASSIVE_LEVEL.
pub unsafe fn create(device: WDFDEVICE, end: End, name: &Name, rate: Option<u32>) -> Result<ACXCIRCUIT, NTSTATUS> {
    // SAFETY: guaranteed by the caller.
    let mut init: PACXCIRCUIT_INIT = unsafe { acx_call!(AcxCircuitInitAllocate(device)) };
    if init.is_null() {
        return Err(STATUS_INSUFFICIENT_RESOURCES);
    }
    // SAFETY: init was allocated above and is not used after this.
    let created = unsafe { create_circuit(device, &mut init, end, name) };
    if created.is_err() && !init.is_null() {
        // SAFETY: AcxCircuitCreate clears init when it takes it over, so
        // this one is still the driver's.
        unsafe { acx_call!(AcxCircuitInitFree(init)) };
    }
    let circuit = created?;
    // SAFETY: the circuit was just created and is not published yet.
    unsafe {
        if end == End::Speaker {
            volume::add(device, circuit)?;
        }
        add_pins(device, circuit, end, rate)?;
    }
    Ok(circuit)
}

/// # Safety
/// As [`create`]; `init` points at a circuit init structure the driver owns.
unsafe fn create_circuit(
    device: WDFDEVICE,
    init: &mut PACXCIRCUIT_INIT,
    end: End,
    name: &Name,
) -> Result<ACXCIRCUIT, NTSTATUS> {
    let (id, ty) = match end {
        End::Speaker => (&SPEAKER_ID, _ACX_CIRCUIT_TYPE::AcxCircuitTypeRender),
        End::Microphone => (&MICROPHONE_ID, _ACX_CIRCUIT_TYPE::AcxCircuitTypeCapture),
    };
    let name = name.unicode();
    let create_stream = match end {
        End::Speaker => evt_create_render_stream,
        End::Microphone => evt_create_capture_stream,
    };
    // SAFETY: init is valid; ACX copies the name and the GUID.
    unsafe {
        acx_call!(AcxCircuitInitSetComponentId(*init, id));
        check(acx_call!(AcxCircuitInitAssignName(*init, &name)))?;
        acx_call!(AcxCircuitInitSetCircuitType(*init, ty));
        check(acx_call!(AcxCircuitInitAssignAcxCreateStreamCallback(*init, Some(create_stream))))?;
    }
    let mut attributes = attributes_parent(device.cast());
    let mut circuit: ACXCIRCUIT = null_mut();
    // SAFETY: all pointers are valid for the call.
    check(unsafe { acx_call!(AcxCircuitCreate(device, &mut attributes, init, &mut circuit)) })?;
    Ok(circuit)
}

/// # Safety
/// `circuit` belongs to `device` and has no pins yet, at PASSIVE_LEVEL.
unsafe fn add_pins(device: WDFDEVICE, circuit: ACXCIRCUIT, end: End, rate: Option<u32>) -> Result<(), NTSTATUS> {
    let mut callbacks =
        ACX_PIN_CALLBACKS { EvtAcxPinSetDataFormat: Some(evt_set_data_format), ..ACX_PIN_CALLBACKS::init() };
    // Audio enters a circuit at its sink pin and leaves it at its source pin
    let (host, bridge, node) = match end {
        End::Speaker => (_ACX_PIN_TYPE::AcxPinTypeSink, _ACX_PIN_TYPE::AcxPinTypeSource, &KSNODETYPE_SPEAKER),
        End::Microphone => (_ACX_PIN_TYPE::AcxPinTypeSource, _ACX_PIN_TYPE::AcxPinTypeSink, &KSNODETYPE_MICROPHONE),
    };
    let mut host = pin_config(host, _ACX_PIN_COMMUNICATION::AcxPinCommunicationSink, &KSCATEGORY_AUDIO);
    host.PinCallbacks = &mut callbacks;
    let mut bridge = pin_config(bridge, _ACX_PIN_COMMUNICATION::AcxPinCommunicationNone, node);

    // SAFETY: the circuit is live; ACX copies the configurations.
    let mut pins = unsafe { [create_pin(circuit, &mut host)?, create_pin(circuit, &mut bridge)?] };
    // SAFETY: the host pin was created above.
    unsafe { add_formats(device, circuit, pins[0], rate)? };
    // SAFETY: both pins belong to this circuit.
    check(unsafe { acx_call!(AcxCircuitAddPins(circuit, pins.as_mut_ptr(), pins.len() as u32)) })
}

/// # Safety
/// `circuit` is live, at PASSIVE_LEVEL.
unsafe fn create_pin(circuit: ACXCIRCUIT, config: &mut ACX_PIN_CONFIG) -> Result<ACXPIN, NTSTATUS> {
    let mut attributes = attributes_parent(circuit.cast());
    let mut pin: ACXPIN = null_mut();
    // SAFETY: all pointers are valid for the call.
    check(unsafe { acx_call!(AcxPinCreate(circuit, &mut attributes, config, &mut pin)) })?;
    Ok(pin)
}

/// Offers the formats in raw mode only: with no other mode, there
/// is nothing Windows could attach an effect to.
///
/// # Safety
/// `pin` belongs to `circuit`, which belongs to `device`, at PASSIVE_LEVEL.
unsafe fn add_formats(device: WDFDEVICE, circuit: ACXCIRCUIT, pin: ACXPIN, rate: Option<u32>) -> Result<(), NTSTATUS> {
    // SAFETY: the pin is live; ACX creates the raw list with it.
    let list = unsafe { acx_call!(AcxPinGetRawDataFormatList(pin)) };
    if list.is_null() {
        return Err(STATUS_INSUFFICIENT_RESOURCES);
    }
    for (i, format) in format::offered(rate).enumerate() {
        let mut config = data_format_config(format);
        let mut attributes = attributes_parent(circuit.cast());
        let mut data_format: ACXDATAFORMAT = null_mut();
        // SAFETY: all pointers are valid for the calls, and both objects are
        // live. Assigning the default adds it to the list.
        unsafe {
            check(acx_call!(AcxDataFormatCreate(device, &mut attributes, &mut config, &mut data_format)))?;
            check(if i == 0 {
                acx_call!(AcxDataFormatListAssignDefaultDataFormat(list, data_format))
            } else {
                acx_call!(AcxDataFormatListAddDataFormat(list, data_format))
            })?;
        }
    }
    Ok(())
}

/// Every stream brings its own format, so there is nothing to switch
unsafe extern "C" fn evt_set_data_format(_pin: ACXPIN, _format: ACXDATAFORMAT) -> NTSTATUS {
    STATUS_NOT_SUPPORTED
}

unsafe extern "C" fn evt_create_render_stream(
    device: WDFDEVICE,
    circuit: ACXCIRCUIT,
    _pin: ACXPIN,
    init: PACXSTREAM_INIT,
    format: ACXDATAFORMAT,
    _mode: *const GUID,
    _arguments: ACXOBJECTBAG,
) -> NTSTATUS {
    // SAFETY: ACX calls this at PASSIVE_LEVEL with live objects. Only the
    // host pin takes streams, and only in the format it offers.
    status(unsafe { stream::create(device, circuit, init, format) })
}

unsafe extern "C" fn evt_create_capture_stream(
    device: WDFDEVICE,
    circuit: ACXCIRCUIT,
    _pin: ACXPIN,
    init: PACXSTREAM_INIT,
    format: ACXDATAFORMAT,
    _mode: *const GUID,
    _arguments: ACXOBJECTBAG,
) -> NTSTATUS {
    // SAFETY: as above.
    status(unsafe { capture::create(device, circuit, init, format) })
}
