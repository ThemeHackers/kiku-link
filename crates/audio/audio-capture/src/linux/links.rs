//! Connects every stream of one app to BlueCaster's capture stream, next to
//! the output device it plays on: the app stays audible there.
//!
//! The session manager leaves the capture stream alone. The links are
//! BlueCaster's own objects in PipeWire, so they go away with it, also when
//! it crashes.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use audio_devices::app_streams;
use pipewire::core::CoreRc;
use pipewire::properties::PropertiesBox;
use pipewire::registry::{Listener, RegistryRc};
use pipewire::spa::utils::dict::DictRef;
use pipewire::types::ObjectType;

/// The capture stream's speakers (dwChannelMask) and, in the same order,
/// their names. An app's stream may have any of them.
pub(super) const MASK: u32 = 0x63f;
const CHANNELS: [&str; 8] = ["FL", "FR", "FC", "LFE", "RL", "RR", "SL", "SR"];
/// -3 dB
const MINUS_3DB: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Mixes frames of [`MASK`] to stereo with the levels that the pipeline
/// gives a surround device's channels (ITU-R BS.775, the subwoofer at -6 dB)
pub(super) fn downmix(samples: &mut Vec<f32>) {
    let frames = samples.len() / CHANNELS.len();
    for n in 0..frames {
        let from = n * CHANNELS.len();
        let Some(&[fl, fr, fc, lfe, rl, rr, sl, sr]) = samples[from..].first_chunk() else { break };
        let middle = MINUS_3DB * fc + 0.5 * lfe;
        samples[n * 2] = fl + middle + MINUS_3DB * (rl + sl);
        samples[n * 2 + 1] = fr + middle + MINUS_3DB * (rr + sr);
    }
    samples.truncate(frames * 2);
}

/// A port of a node, as PipeWire's registry lists it
#[derive(Clone, Debug, PartialEq, Eq)]
struct Port {
    node: u32,
    output: bool,
    /// Its place among the node's ports of that direction
    index: u32,
    channel: String,
}

impl Port {
    fn from(props: &DictRef) -> Option<Port> {
        let number = |key| props.get(key)?.parse::<u32>().ok();
        Some(Port {
            node: number("node.id")?,
            output: props.get("port.direction")? == "out",
            index: number("port.id")?,
            channel: props.get("audio.channel").unwrap_or_default().to_owned(),
        })
    }

    /// The channels of [`CHANNELS`] this output of an app goes to. `alone`:
    /// the node has no other.
    fn goes_to(&self, alone: bool) -> &'static [&'static str] {
        match self.channel.as_str() {
            "MONO" => &["FL", "FR"],
            "FLC" => &["FL"],
            "FRC" => &["FR"],
            "RC" => &["RL", "RR"],
            c => match CHANNELS.iter().position(|&own| own == c) {
                Some(n) => &CHANNELS[n..=n],
                // Without a speaker's name: left and right in turn
                None if alone => &["FL", "FR"],
                None if self.index.is_multiple_of(2) => &["FL"],
                None => &["FR"],
            },
        }
    }
}

/// The links there should be: (an output of a stream, an input of `own`), by
/// the ports' global IDs
fn wanted(ports: &BTreeMap<u32, Port>, streams: &[u32], own: u32) -> Vec<(u32, u32)> {
    let mut links = Vec::new();
    for (&from, port) in ports.iter().filter(|(_, p)| p.output && streams.contains(&p.node)) {
        let alone = ports.values().filter(|p| p.output && p.node == port.node).count() == 1;
        for &channel in port.goes_to(alone) {
            let input = ports.iter().find(|(_, p)| p.node == own && !p.output && p.channel == channel);
            links.extend(input.map(|(&to, _)| (from, to)));
        }
    }
    links
}

/// The links from the app's streams. A link is taken down when it is dropped.
pub(super) struct Links {
    core: CoreRc,
    app: String,
    made: HashMap<(u32, u32), pipewire::link::Link>,
    ports: Rc<RefCell<BTreeMap<u32, Port>>>,
    _listener: Listener,
    _registry: RegistryRc,
}

impl Links {
    /// `app`: its key among PipeWire's playing apps
    pub fn new(core: &CoreRc, app: String) -> Result<Links, pipewire::Error> {
        let registry = core.get_registry_rc()?;
        let ports: Rc<RefCell<BTreeMap<u32, Port>>> = Rc::default();
        let (add, remove) = (ports.clone(), ports.clone());
        let listener = registry
            .add_listener_local()
            .global(move |object| {
                if object.type_ == ObjectType::Port
                    && let Some(port) = object.props.and_then(Port::from)
                {
                    add.borrow_mut().insert(object.id, port);
                }
            })
            .global_remove(move |id| drop(remove.borrow_mut().remove(&id)))
            .register();
        Ok(Links { core: core.clone(), app, made: HashMap::new(), ports, _listener: listener, _registry: registry })
    }

    /// Links the streams the app has now to the node `own`
    pub fn update(&mut self, own: u32) {
        // Without an answer everything stays as it is
        let Ok(streams) = app_streams(&self.app) else { return };
        let wanted = wanted(&self.ports.borrow(), &streams, own);
        let before = self.made.len();
        self.made.retain(|link, _| wanted.contains(link));
        let kept = self.made.len();
        for (from, to) in wanted {
            if self.made.contains_key(&(from, to)) {
                continue;
            }
            let mut p = PropertiesBox::new();
            p.insert("link.output.port", from.to_string());
            p.insert("link.input.port", to.to_string());
            match self.core.create_object::<pipewire::link::Link>("link-factory", &p) {
                Ok(link) => drop(self.made.insert((from, to), link)),
                Err(e) => tracing::debug!("audio capture: linking the app: {e}"),
            }
        }
        if (before, kept) != (kept, self.made.len()) {
            tracing::debug!("audio capture: the app has {} streams, {} links", streams.len(), self.made.len());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(node: u32, output: bool, index: u32, channel: &str) -> Port {
        Port { node, output, index, channel: channel.into() }
    }

    /// Node 1 is the capture stream, its inputs 100-107
    fn with(outputs: &[(u32, Port)]) -> BTreeMap<u32, Port> {
        let own = (0..8).map(|n| (100 + n, port(1, false, n, CHANNELS[n as usize])));
        own.chain(outputs.iter().cloned()).collect()
    }

    #[test]
    fn each_channel_goes_to_its_speaker() {
        let links = |names: &[&str]| {
            let outputs: Vec<_> = (0..).zip(names).map(|(n, c)| (10 + n, port(2, true, n, c))).collect();
            wanted(&with(&outputs), &[2], 1)
        };
        assert_eq!(links(&["FL", "FR"]), [(10, 100), (11, 101)]);
        assert_eq!(links(&["MONO"]), [(10, 100), (10, 101)]);
        assert_eq!(links(&["FL", "FC", "SR", "RC"]), [(10, 100), (11, 102), (12, 107), (13, 104), (13, 105)]);
        assert_eq!(links(&["AUX0", "AUX1", "AUX2"]), [(10, 100), (11, 101), (12, 100)]);
        assert_eq!(links(&["UNK"]), [(10, 100), (10, 101)]);
    }

    #[test]
    fn only_the_apps_own_outputs_are_linked() {
        let ports = with(&[
            (10, port(2, true, 0, "FL")),
            (11, port(3, true, 0, "FL")),
            (12, port(4, true, 0, "FL")),
            // What it records
            (13, port(2, false, 0, "FL")),
        ]);
        assert_eq!(wanted(&ports, &[2, 4], 1), [(10, 100), (12, 100)]);
        assert_eq!(wanted(&ports, &[], 1), []);
        // The capture stream has no ports yet
        assert_eq!(wanted(&ports, &[2], 9), []);
    }

    #[test]
    fn surround_becomes_stereo() {
        let mut samples = vec![0.5, -0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        samples.extend([0.0, 0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6]);
        // Half a frame
        samples.extend([1.0; 4]);
        downmix(&mut samples);
        assert_eq!(samples[..2], [0.5, -0.5]);
        assert!((samples[2] - (0.1 + MINUS_3DB * 0.9)).abs() < 1e-6, "{samples:?}");
        assert!((samples[3] - (0.1 + MINUS_3DB * 1.1)).abs() < 1e-6, "{samples:?}");
        assert_eq!(samples.len(), 4);
    }
}
