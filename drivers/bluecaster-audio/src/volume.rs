//! The volume and the mute of a cable's speaker. Windows moves its slider
//! here instead of scaling the samples itself, so the audio stays as it is up
//! to the two ways out of the cable: the reader gets the level with every
//! packet, and the microphone end applies it (`audio_driver_proto::volume`).

use core::ptr::null_mut;

use audio_driver_proto::volume::{CHANNELS, Control, LEVEL_STEP, MAX_LEVEL, MIN_LEVEL};
use wdk_sys::{LONG, NTSTATUS, STATUS_INVALID_PARAMETER, STATUS_SUCCESS, ULONG, WDFDEVICE, WDFOBJECT};

use crate::acx::{
    ACX_MUTE_CALLBACKS, ACX_MUTE_CONFIG, ACX_VOLUME_CALLBACKS, ACX_VOLUME_CONFIG, ACXCIRCUIT, ACXELEMENT, ACXMUTE,
    ACXVOLUME, acx_call,
};
use crate::device;
use crate::wdf::{attributes_with, check, context};

/// What both elements know
struct ElementContext {
    device: WDFDEVICE,
}
context!(ElementContext, ELEMENT_CONTEXT_INFO, element_context);

/// Gives the speaker `circuit` its volume and its mute. ACX connects the
/// elements and pins of a circuit in the order they were added.
///
/// # Safety
/// `circuit` belongs to `device` and is not published yet, at PASSIVE_LEVEL.
pub unsafe fn add(device: WDFDEVICE, circuit: ACXCIRCUIT) -> Result<(), NTSTATUS> {
    let mut attributes = attributes_with(&ELEMENT_CONTEXT_INFO);
    attributes.ParentObject = circuit.cast();

    let mut callbacks = ACX_VOLUME_CALLBACKS {
        EvtAcxVolumeAssignLevel: Some(evt_assign_level),
        EvtAcxVolumeRetrieveLevel: Some(evt_retrieve_level),
        ..ACX_VOLUME_CALLBACKS::init()
    };
    let mut config = ACX_VOLUME_CONFIG {
        // AcxElementIdDefault
        Id: ULONG::MAX,
        ChannelsCount: CHANNELS as ULONG,
        Maximum: MAX_LEVEL,
        Minimum: MIN_LEVEL,
        SteppingDelta: LEVEL_STEP,
        Callbacks: &mut callbacks,
        ..ACX_VOLUME_CONFIG::init()
    };
    let mut volume: ACXVOLUME = null_mut();
    // SAFETY: all pointers are valid for the call; ACX copies the
    // configuration.
    check(unsafe { acx_call!(AcxVolumeCreate(circuit.cast(), &mut attributes, &mut config, &mut volume)) })?;

    let mut callbacks = ACX_MUTE_CALLBACKS {
        EvtAcxMuteAssignState: Some(evt_assign_mute),
        EvtAcxMuteRetrieveState: Some(evt_retrieve_mute),
        ..ACX_MUTE_CALLBACKS::init()
    };
    let mut config = ACX_MUTE_CONFIG {
        Id: ULONG::MAX,
        ChannelsCount: CHANNELS as ULONG,
        Callbacks: &mut callbacks,
        ..ACX_MUTE_CONFIG::init()
    };
    let mut mute: ACXMUTE = null_mut();
    // SAFETY: as above.
    check(unsafe { acx_call!(AcxMuteCreate(circuit.cast(), &mut attributes, &mut config, &mut mute)) })?;

    // SAFETY: both elements were just created with an ElementContext, and
    // belong to this circuit.
    unsafe {
        element_context(volume.cast()).write(ElementContext { device });
        element_context(mute.cast()).write(ElementContext { device });
        let mut elements: [ACXELEMENT; 2] = [volume.cast(), mute.cast()];
        check(acx_call!(AcxCircuitAddElements(circuit, elements.as_mut_ptr(), elements.len() as ULONG)))
    }
}

/// Runs `f` on the volume of the cable `element` belongs to; its result says
/// whether the channel exists.
///
/// # Safety
/// `element` is a live element of [`add`], and its circuit is published.
unsafe fn with(element: WDFOBJECT, f: impl FnOnce(&mut Control) -> bool) -> NTSTATUS {
    // SAFETY: add() wrote the context, and add_device filled in the device's
    // before it published the circuit.
    let cable = unsafe { device::cable((*element_context(element)).device) };
    if cable.volume(f) { STATUS_SUCCESS } else { STATUS_INVALID_PARAMETER }
}

unsafe extern "C" fn evt_assign_level(volume: ACXVOLUME, channel: ULONG, level: LONG) -> NTSTATUS {
    // SAFETY: ACX passes the live element.
    unsafe { with(volume.cast(), |control| control.set_level(channel, level)) }
}

unsafe extern "C" fn evt_retrieve_level(volume: ACXVOLUME, channel: ULONG, level: *mut LONG) -> NTSTATUS {
    // SAFETY: ACX passes the live element and a place for the level.
    unsafe { with(volume.cast(), |control| control.level(channel).map(|found| level.write(found)).is_some()) }
}

unsafe extern "C" fn evt_assign_mute(mute: ACXMUTE, channel: ULONG, state: ULONG) -> NTSTATUS {
    // SAFETY: ACX passes the live element.
    unsafe { with(mute.cast(), |control| control.set_mute(channel, state != 0)) }
}

unsafe extern "C" fn evt_retrieve_mute(mute: ACXMUTE, channel: ULONG, state: *mut ULONG) -> NTSTATUS {
    // SAFETY: ACX passes the live element and a place for the state.
    unsafe { with(mute.cast(), |control| control.muted(channel).map(|found| state.write(found.into())).is_some()) }
}
