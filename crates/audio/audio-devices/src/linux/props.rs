//! Volumes in PipeWire's own format: the params `Props` of a node and `Route`
//! of a card.

use std::io::Cursor;

use pipewire::spa::param::ParamType;
use pipewire::spa::pod::deserialize::PodDeserializer;
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::pod::{Object, Pod, PodObject, Property, Value, ValueArray};
use pipewire::spa::sys;
use pipewire::spa::utils::{Id, SpaTypes};

use crate::volumes::{Level, Write};

/// The setting of a node that puts its volume into what is captured of it
const CAPTURED: &std::ffi::CStr = c"monitor.channel-volumes";

fn value(object: &PodObject, key: u32) -> Option<&Pod> {
    object.find_prop(Id(key)).map(|p| p.value())
}

/// The level in a `Props`
pub(crate) fn level(props: &Pod) -> Option<Level> {
    let props = props.as_object().ok()?;
    let channels = value(props, sys::SPA_PROP_channelVolumes)
        .and_then(|p| PodDeserializer::deserialize_any_from(p.as_bytes()).ok())
        .and_then(|(_, v)| match v {
            Value::ValueArray(ValueArray::Float(channels)) => Some(channels),
            _ => None,
        })
        .unwrap_or_default();
    let mute = value(props, sys::SPA_PROP_mute).and_then(|p| p.get_bool().ok());
    let captured = value(props, sys::SPA_PROP_params).is_some_and(captured);
    Some(Level { channels, mute, captured })
}

/// Whether [`CAPTURED`] is on in a node's settings: names and values in turn
fn captured(params: &Pod) -> bool {
    let Ok(params) = params.as_struct() else { return false };
    let mut fields = params.fields();
    while let (Some(name), Some(value)) = (fields.next(), fields.next()) {
        if name.get_string_raw().ok().flatten() == Some(CAPTURED) {
            return value.get_bool().unwrap_or(false);
        }
    }
    false
}

/// The index, the card's device and the level in a `Route`
pub(crate) fn route(route: &Pod) -> Option<(i32, i32, Level)> {
    let route = route.as_object().ok()?;
    let number = |key| value(route, key)?.get_int().ok();
    let level = value(route, sys::SPA_PARAM_ROUTE_props).and_then(level).unwrap_or_default();
    Some((number(sys::SPA_PARAM_ROUTE_index)?, number(sys::SPA_PARAM_ROUTE_device)?, level))
}

fn props(write: Write) -> Value {
    let channels =
        write.channels.map(|c| Property::new(sys::SPA_PROP_channelVolumes, Value::ValueArray(ValueArray::Float(c))));
    let mute = write.mute.map(|m| Property::new(sys::SPA_PROP_mute, Value::Bool(m)));
    Value::Object(Object {
        type_: SpaTypes::ObjectParamProps.as_raw(),
        id: ParamType::Props.as_raw(),
        properties: channels.into_iter().chain(mute).collect(),
    })
}

/// Calls `f` with the `Props` that make this change of a node
pub(crate) fn with_props(write: Write, f: impl FnOnce(&Pod)) -> bool {
    with(&props(write), f)
}

/// Calls `f` with the `Route` that makes this change of a card. The session
/// manager stores the volume, as one set with the desktop's slider.
pub(crate) fn with_route(index: i32, device: i32, write: Write, f: impl FnOnce(&Pod)) -> bool {
    let properties = vec![
        Property::new(sys::SPA_PARAM_ROUTE_index, Value::Int(index)),
        Property::new(sys::SPA_PARAM_ROUTE_device, Value::Int(device)),
        Property::new(sys::SPA_PARAM_ROUTE_props, props(write)),
        Property::new(sys::SPA_PARAM_ROUTE_save, Value::Bool(true)),
    ];
    let route = Object { type_: SpaTypes::ObjectParamRoute.as_raw(), id: ParamType::Route.as_raw(), properties };
    with(&Value::Object(route), f)
}

fn with(value: &Value, f: impl FnOnce(&Pod)) -> bool {
    let Ok((bytes, _)) = PodSerializer::serialize(Cursor::new(Vec::new()), value) else { return false };
    let bytes = bytes.into_inner();
    Pod::from_bytes(&bytes).map(f).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write() -> Write {
        Write { channels: Some(vec![0.5, 0.25]), mute: Some(true) }
    }

    #[test]
    fn what_is_written_reads_the_same() {
        let mut seen = None;
        assert!(with_props(write(), |p| seen = level(p)));
        let expected = Level { channels: vec![0.5, 0.25], mute: Some(true), captured: false };
        assert_eq!(seen, Some(expected.clone()));
        let mut seen = None;
        assert!(with_route(3, 5, write(), |p| {
            seen = route(p);
            assert!(value(p.as_object().unwrap(), sys::SPA_PARAM_ROUTE_save).unwrap().get_bool().unwrap());
        }));
        assert_eq!(seen, Some((3, 5, expected)));
        // Only what changes is in it
        let mut seen = None;
        assert!(with_props(Write { mute: Some(false), ..Write::default() }, |p| seen = level(p)));
        assert_eq!(seen, Some(Level { channels: vec![], mute: Some(false), captured: false }));
    }

    #[test]
    fn a_route_without_a_volume_has_an_empty_level() {
        let properties = vec![
            Property::new(sys::SPA_PARAM_ROUTE_index, Value::Int(1)),
            Property::new(sys::SPA_PARAM_ROUTE_device, Value::Int(0)),
        ];
        let object = Object { type_: SpaTypes::ObjectParamRoute.as_raw(), id: ParamType::Route.as_raw(), properties };
        let mut seen = None;
        assert!(with(&Value::Object(object), |p| seen = route(p)));
        assert_eq!(seen, Some((1, 0, Level::default())));
        assert!(with(&Value::Int(1), |p| assert!(route(p).is_none() && level(p).is_none())));
    }

    #[test]
    fn a_node_tells_whether_its_volume_is_captured() {
        for on in [true, false] {
            let settings = [
                Value::String("channelmix.disable".into()),
                Value::Bool(!on),
                Value::String("monitor.channel-volumes".into()),
                Value::Bool(on),
            ];
            let properties = vec![Property::new(sys::SPA_PROP_params, Value::Struct(settings.into()))];
            let object =
                Object { type_: SpaTypes::ObjectParamProps.as_raw(), id: ParamType::Props.as_raw(), properties };
            assert!(with(&Value::Object(object), |p| assert_eq!(level(p).unwrap().captured, on)));
        }
    }
}
