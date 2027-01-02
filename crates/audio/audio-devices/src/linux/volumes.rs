//! What PipeWire says about the volumes: which part of it holds the volume of
//! an output device, and the numbers. No PipeWire types, so the tests run on
//! every system ([`crate::props`] reads and writes PipeWire's own format).
//!
//! A sound card's volume belongs to the route in use of the card's device
//! ("Speakers", "Headphones"), as with a mixer in hardware; the session
//! manager puts it on the node and stores it. An output device without a card
//! has its volume in the node. The desktops' volume controls make the same
//! choice, so BlueCaster moves the slider that they show.
//!
//! PipeWire keeps a factor for each channel. The sliders show the cube root
//! of the loudest one ([`slider`]), and so does BlueCaster: 50% here is 50%
//! there.
//!
//! The way through a card's route has run with a made-up card that a test
//! program gave to PipeWire 1.0 and WirePlumber 0.4, not yet on a computer
//! with a sound card.

use std::collections::{HashMap, HashSet};

use crate::CaptureError;

/// Factors of the channels, and the mute
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Level {
    /// Empty = without a volume
    pub channels: Vec<f32>,
    pub mute: Option<bool>,
    /// The volume is also in what a capture of the device records
    /// (`monitor.channel-volumes`)
    pub captured: bool,
}

/// The slider's position (0.0..=1.0) for a factor. A volume above 100%
/// reads as 100%.
fn slider(factor: f32) -> f32 {
    factor.max(0.0).cbrt().min(1.0)
}

/// The factor for a slider's position
fn factor(slider: f32) -> f32 {
    slider.clamp(0.0, 1.0).powi(3)
}

/// A level, and how loud its channels are compared with the loudest one:
/// that outlives a volume of 0
#[derive(Clone, Debug, Default)]
pub(crate) struct Held {
    pub level: Level,
    balance: Vec<f32>,
}

impl Held {
    pub fn put(&mut self, level: Level) {
        let loudest = loudest(&level.channels);
        if loudest > 0.0 {
            self.balance = level.channels.iter().map(|c| c / loudest).collect();
        }
        self.level = level;
    }

    /// The slider's position (0.0..=1.0)
    pub fn volume(&self) -> Option<f32> {
        (!self.level.channels.is_empty()).then(|| slider(loudest(&self.level.channels)))
    }

    /// The channels at `volume`, with the balance the user gave them
    pub fn at(&self, volume: f32) -> Option<Vec<f32>> {
        let channels = self.level.channels.len();
        if channels == 0 {
            return None;
        }
        let to = factor(volume);
        Some(if self.balance.len() == channels {
            self.balance.iter().map(|b| b * to).collect()
        } else {
            vec![to; channels]
        })
    }
}

fn loudest(channels: &[f32]) -> f32 {
    channels.iter().copied().fold(0.0, f32::max)
}

/// What a node's properties say of its volume's place
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Output {
    /// node.name: the device's ID
    pub name: String,
    /// The card's global ID (device.id) and which of its devices the node is
    /// (card.profile.device)
    pub card: Option<(u32, i32)>,
}

#[derive(Clone, Debug, Default)]
struct Route {
    index: i32,
    held: Held,
}

/// What holds the volume of an output device
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// The node of this global ID
    Node(u32),
    /// This route of the card
    Route { card: u32, index: i32, device: i32 },
}

/// What to write to a [`Place`]; None stays as it is
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Write {
    pub channels: Option<Vec<f32>>,
    pub mute: Option<bool>,
}

/// By PipeWire's global IDs
#[derive(Debug, Default)]
pub(crate) struct Volumes {
    outputs: HashMap<u32, (Output, Held)>,
    /// The routes in use of each card, by the card's device
    cards: HashMap<u32, HashMap<i32, Route>>,
    /// What PipeWire has said all of that there was to say at first
    settled: HashSet<u32>,
}

impl Volumes {
    pub fn put_output(&mut self, id: u32, output: Output) {
        match self.outputs.get_mut(&id) {
            Some((o, _)) => *o = output,
            None => drop(self.outputs.insert(id, (output, Held::default()))),
        }
    }

    pub fn put_card(&mut self, id: u32) {
        self.cards.entry(id).or_default();
    }

    pub fn put_route(&mut self, card: u32, index: i32, device: i32, level: Level) {
        // PipeWire does not tell of a route that ends. One left over does no
        // harm: no node has its card device then.
        let route = self.cards.entry(card).or_default().entry(device).or_default();
        if route.index != index {
            *route = Route { index, ..Route::default() };
        }
        route.held.put(level);
    }

    pub fn put_level(&mut self, node: u32, level: Level) {
        if let Some((_, held)) = self.outputs.get_mut(&node) {
            held.put(level);
        }
    }

    pub fn settle(&mut self, id: u32) {
        self.settled.insert(id);
    }

    pub fn remove(&mut self, id: u32) {
        self.outputs.remove(&id);
        self.cards.remove(&id);
        self.settled.remove(&id);
    }

    fn held(&self, name: &str) -> Result<(Place, &Held), CaptureError> {
        const NONE: CaptureError = CaptureError::Unsupported("the device volume");
        let (&id, (output, node)) = self
            .outputs
            .iter()
            .filter(|(_, (o, _))| o.name == name)
            .min_by_key(|(id, _)| **id)
            .ok_or_else(|| CaptureError::DeviceNotFound(name.to_owned()))?;
        // Syncing it would turn the headphones down twice, and its mute would
        // silence them
        if node.level.captured {
            return Err(CaptureError::Unsupported("the volume of a device that is captured with its volume"));
        }
        if let Some((card, device)) = output.card {
            // Without the card, which only the session manager makes, the
            // node's volume would be a guess: it may be the one that is unused
            let routes = self.cards.get(&card).filter(|_| self.settled.contains(&card)).ok_or(NONE)?;
            if let Some(r) = routes.get(&device).filter(|r| !r.held.level.channels.is_empty()) {
                return Ok((Place::Route { card, index: r.index, device }, &r.held));
            }
        }
        if node.level.channels.is_empty() { Err(NONE) } else { Ok((Place::Node(id), node)) }
    }

    /// The slider's position (0.0..=1.0) of an output device
    pub fn volume(&self, name: &str) -> Result<f32, CaptureError> {
        self.held(name)?.1.volume().ok_or(CaptureError::Unsupported("the device volume"))
    }

    pub fn muted(&self, name: &str) -> Result<bool, CaptureError> {
        self.held(name)?.1.level.mute.ok_or(CaptureError::Unsupported("the device mute"))
    }

    /// Where and what to write to give an output device this volume or mute
    pub fn change(&self, name: &str, volume: Option<f32>, mute: Option<bool>) -> Result<(Place, Write), CaptureError> {
        let (place, held) = self.held(name)?;
        Ok((place, Write { channels: volume.and_then(|v| held.at(v)), mute }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(channels: &[f32], mute: bool) -> Level {
        Level { channels: channels.to_vec(), mute: Some(mute), captured: false }
    }

    fn output(name: &str, card: Option<(u32, i32)>) -> Output {
        Output { name: name.into(), card }
    }

    #[track_caller]
    fn near(a: &[f32], b: &[f32]) {
        assert!(a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5), "{a:?} {b:?}");
    }

    #[test]
    fn the_scale_is_the_desktops() {
        // wpctl set-volume 0.5 writes 0.125
        near(&[factor(0.5), factor(0.0), factor(1.0), factor(2.0), factor(-1.0)], &[0.125, 0.0, 1.0, 1.0, 0.0]);
        near(&[slider(0.125), slider(0.0), slider(1.0), slider(3.4), slider(-0.1)], &[0.5, 0.0, 1.0, 1.0, 0.0]);
        // Every step of the headphones' volume survives
        for step in 0..=127u8 {
            let v = f32::from(step) / 127.0;
            assert_eq!((slider(factor(v)) * 127.0).round() as u8, step);
        }
    }

    #[test]
    fn a_plain_node_has_its_own_volume() {
        let mut v = Volumes::default();
        assert!(matches!(v.volume("a"), Err(CaptureError::DeviceNotFound(_))));
        v.put_output(5, output("a", None));
        // PipeWire has not told it yet
        assert!(matches!(v.volume("a"), Err(CaptureError::Unsupported(_))));
        v.put_level(5, level(&[0.125, 0.125], false));
        near(&[v.volume("a").unwrap()], &[0.5]);
        assert!(!v.muted("a").unwrap());
        let (place, write) = v.change("a", Some(1.0), None).unwrap();
        assert_eq!((place, write.mute), (Place::Node(5), None));
        near(&write.channels.unwrap(), &[1.0, 1.0]);
        let (_, write) = v.change("a", None, Some(true)).unwrap();
        assert_eq!(write, Write { channels: None, mute: Some(true) });
        v.remove(5);
        assert!(matches!(v.muted("a"), Err(CaptureError::DeviceNotFound(_))));
    }

    #[test]
    fn the_balance_stays_also_through_silence() {
        let mut v = Volumes::default();
        v.put_output(5, output("a", None));
        v.put_level(5, level(&[0.125, 0.0625], false));
        near(&[v.volume("a").unwrap()], &[0.5]);
        near(&v.change("a", Some(1.0), None).unwrap().1.channels.unwrap(), &[1.0, 0.5]);
        v.put_level(5, level(&[0.0, 0.0], false));
        near(&v.change("a", Some(0.5), None).unwrap().1.channels.unwrap(), &[0.125, 0.0625]);
        // Silent from the start, and another number of channels
        v.put_output(6, output("b", None));
        v.put_level(6, level(&[0.0, 0.0], false));
        near(&v.change("b", Some(0.5), None).unwrap().1.channels.unwrap(), &[0.125, 0.125]);
        v.put_level(5, level(&[0.0, 0.0, 0.0], false));
        near(&v.change("a", Some(1.0), None).unwrap().1.channels.unwrap(), &[1.0, 1.0, 1.0]);
    }

    #[test]
    fn a_cards_route_wins_over_the_node() {
        let mut v = Volumes::default();
        v.put_output(5, output("card", Some((40, 2))));
        v.put_level(5, level(&[1.0, 1.0], false));
        // The card is not known, then not all of it
        assert!(matches!(v.volume("card"), Err(CaptureError::Unsupported(_))));
        v.put_card(40);
        assert!(matches!(v.volume("card"), Err(CaptureError::Unsupported(_))));
        v.put_route(40, 7, 2, level(&[0.125, 0.125], true));
        v.put_route(40, 9, 3, level(&[1.0], false));
        v.settle(40);
        near(&[v.volume("card").unwrap()], &[0.5]);
        assert!(v.muted("card").unwrap());
        let (place, _) = v.change("card", Some(0.2), None).unwrap();
        assert_eq!(place, Place::Route { card: 40, index: 7, device: 2 });
        // Headphones are plugged in: another route, with a volume of its own
        v.put_route(40, 8, 2, level(&[0.0, 0.0], false));
        assert_eq!((v.volume("card").unwrap(), v.muted("card").unwrap()), (0.0, false));
        near(&v.change("card", Some(1.0), None).unwrap().1.channels.unwrap(), &[1.0, 1.0]);
        // The card goes, and with it the volume
        v.remove(40);
        assert!(matches!(v.volume("card"), Err(CaptureError::Unsupported(_))));
    }

    #[test]
    fn a_card_without_a_fitting_route_leaves_it_to_the_node() {
        let mut v = Volumes::default();
        v.put_output(5, output("pro", Some((40, 2))));
        v.put_level(5, level(&[0.125], false));
        v.put_card(40);
        v.put_route(40, 1, 6, level(&[1.0], false));
        // One without a volume does not count
        v.put_route(40, 2, 2, Level::default());
        v.settle(40);
        assert_eq!(v.change("pro", None, Some(true)).unwrap().0, Place::Node(5));
    }

    #[test]
    fn a_device_captured_with_its_volume_has_none_to_set() {
        let mut v = Volumes::default();
        v.put_output(5, output("a", None));
        v.put_level(5, Level { captured: true, ..level(&[1.0], false) });
        assert!(matches!(v.volume("a"), Err(CaptureError::Unsupported(_))));
        assert!(matches!(v.change("a", None, Some(true)), Err(CaptureError::Unsupported(_))));
    }
}
