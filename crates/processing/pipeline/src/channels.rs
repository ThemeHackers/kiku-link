//! Which channel each output of an LE Audio stream to a device plays (the
//! device's settings, followed while the stream runs): left and right
//! swapped, and what an earbud left alone plays while the other one of its
//! set is gone. One [`ChannelsHandle`] is shared with the encode thread,
//! which applies it to every LC3 frame from the next one on.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use chain_api::{ChannelFeed, OutputMap, ParamCell, UNSEEN};
use le_stream::plan::ChannelSource;

/// What an earbud plays while the other one of its set is gone
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AloneChannel {
    /// Its own side, as the stream was planned: what the earbud does with
    /// it is the earbud's business
    Auto,
    /// The left channel of the sound
    Left,
    /// The right channel of the sound
    Right,
    /// Both channels mixed (the program's behaviour before the setting)
    #[default]
    Mono,
}

impl AloneChannel {
    /// "auto" | "left" | "right" | "mono" (profiles.json, IPC); anything
    /// else: Mono
    pub fn from_key(key: &str) -> AloneChannel {
        match key {
            "auto" => AloneChannel::Auto,
            "left" => AloneChannel::Left,
            "right" => AloneChannel::Right,
            _ => AloneChannel::Mono,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            AloneChannel::Auto => "auto",
            AloneChannel::Left => "left",
            AloneChannel::Right => "right",
            AloneChannel::Mono => "mono",
        }
    }

    fn bits(self) -> u8 {
        match self {
            AloneChannel::Mono => 0,
            AloneChannel::Auto => 1,
            AloneChannel::Left => 2,
            AloneChannel::Right => 3,
        }
    }

    fn from_bits(b: u8) -> AloneChannel {
        match b & 3 {
            1 => AloneChannel::Auto,
            2 => AloneChannel::Left,
            3 => AloneChannel::Right,
            _ => AloneChannel::Mono,
        }
    }
}

/// The device's channel settings
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Channels {
    /// Left and right swapped (also rear left and right)
    pub swap: bool,
    pub alone: AloneChannel,
}

impl Channels {
    /// Where an output planned to play `planned` takes its audio from;
    /// `alone`: it is the only earbud of its set still playing
    pub fn source(self, planned: ChannelSource, alone: bool) -> ChannelSource {
        if alone {
            match self.alone {
                AloneChannel::Left => return ChannelSource::Left,
                AloneChannel::Right => return ChannelSource::Right,
                AloneChannel::Mono => return ChannelSource::Mono,
                AloneChannel::Auto => {}
            }
        }
        if !self.swap {
            return planned;
        }
        match planned {
            ChannelSource::Left => ChannelSource::Right,
            ChannelSource::Right => ChannelSource::Left,
            ChannelSource::RearLeft => ChannelSource::RearRight,
            ChannelSource::RearRight => ChannelSource::RearLeft,
            ChannelSource::SubLeft => ChannelSource::SubRight,
            ChannelSource::SubRight => ChannelSource::SubLeft,
            other @ (ChannelSource::Mono | ChannelSource::SubMono | ChannelSource::Center) => other,
        }
    }

    fn bits(self) -> u8 {
        self.alone.bits() | if self.swap { 4 } else { 0 }
    }

    fn from_bits(b: u8) -> Channels {
        Channels { swap: b & 4 != 0, alone: AloneChannel::from_bits(b) }
    }
}

/// What a stereo output plays of a stereo sound (More headphones: two
/// speakers as a pair, each one side)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pick {
    /// Both channels as they are
    #[default]
    Stereo,
    /// The left channel on both its sides
    Left,
    /// The right channel on both its sides
    Right,
    /// Both channels mixed, on both its sides
    Mono,
}

impl Pick {
    /// "stereo" | "left" | "right" | "mono" (IPC); None: unknown
    pub fn from_key(key: &str) -> Option<Pick> {
        match key {
            "stereo" => Some(Pick::Stereo),
            "left" => Some(Pick::Left),
            "right" => Some(Pick::Right),
            "mono" => Some(Pick::Mono),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Pick::Stereo => "stereo",
            Pick::Left => "left",
            Pick::Right => "right",
            Pick::Mono => "mono",
        }
    }

    /// The one that plays the channels of `map`; None: no pick does
    pub fn of(map: &OutputMap) -> Option<Pick> {
        [Pick::Stereo, Pick::Left, Pick::Right, Pick::Mono]
            .into_iter()
            .find(|&p| OutputMap::from(p).feeds() == map.feeds())
    }

    /// Applies it to interleaved stereo frames
    pub fn apply<T: Copy + Into<f64> + FromMix>(self, frames: &mut [T]) {
        let pairs = frames.as_chunks_mut::<2>().0;
        match self {
            Pick::Stereo => {}
            Pick::Left => pairs.iter_mut().for_each(|f| f[1] = f[0]),
            Pick::Right => pairs.iter_mut().for_each(|f| f[0] = f[1]),
            Pick::Mono => pairs.iter_mut().for_each(|f| {
                let m = T::from_mix((f[0].into() + f[1].into()) / 2.0);
                *f = [m, m];
            }),
        }
    }
}

/// A sample from a mix of its kind, held to its range
pub trait FromMix {
    fn from_mix(v: f64) -> Self;
}

impl FromMix for i16 {
    fn from_mix(v: f64) -> i16 {
        v.round() as i16
    }
}

impl FromMix for i32 {
    fn from_mix(v: f64) -> i32 {
        v.round() as i32
    }
}

/// A stereo output that plays `pick` of a stereo sound
impl From<Pick> for OutputMap {
    fn from(pick: Pick) -> OutputMap {
        let both = |feed| OutputMap::new(&[feed, feed]);
        match pick {
            Pick::Stereo => OutputMap::through(2),
            Pick::Left => both(ChannelFeed::of(0)),
            Pick::Right => both(ChannelFeed::of(1)),
            Pick::Mono => both(ChannelFeed::mix(&[(0, 0.5), (1, 0.5)])),
        }
    }
}

/// What a stereo output plays of a stereo sound, shared with its encode
/// thread and followed from the next round: the channels, gains and polarity
/// of an [`OutputMap`]. Its delay is the fan-out's to carry out.
#[derive(Clone, Debug)]
pub struct MapHandle(Arc<ParamCell<OutputMap>>);

/// Both channels as they are
impl Default for MapHandle {
    fn default() -> MapHandle {
        MapHandle(Arc::new(ParamCell::new(Pick::Stereo.into())))
    }
}

impl MapHandle {
    pub fn set(&self, map: impl Into<OutputMap>) {
        self.0.set(map.into());
    }

    /// Control side: the mapping in force
    pub fn get(&self) -> OutputMap {
        self.0.get()
    }
}

/// The encode thread's side of a [`MapHandle`]
pub(crate) struct Mapped {
    handle: MapHandle,
    seen: u64,
    map: OutputMap,
    /// The pick that does the same, if one does
    pick: Option<Pick>,
}

impl Mapped {
    pub(crate) fn new(handle: MapHandle) -> Mapped {
        let map = handle.get();
        Mapped { handle, seen: UNSEEN, map, pick: Pick::of(&map) }
    }

    /// Takes a changed mapping (unless the control side holds it now)
    pub(crate) fn refresh(&mut self) {
        if let Some(map) = self.handle.0.changed(&mut self.seen) {
            (self.map, self.pick) = (map, Pick::of(&map));
        }
    }

    /// Applies it to interleaved stereo frames
    pub(crate) fn apply<T: Copy + Into<f64> + FromMix>(&self, frames: &mut [T]) {
        if let Some(pick) = self.pick {
            return pick.apply(frames);
        }
        let feed = |side: usize| self.map.feeds().get(side).copied().unwrap_or(ChannelFeed::SILENT);
        let gains = [0, 1].map(|side| {
            let f = feed(side);
            let sign = if f.inverted { -1.0 } else { 1.0 };
            [f64::from(f.gains[0]) * sign, f64::from(f.gains[1]) * sign]
        });
        for f in frames.as_chunks_mut::<2>().0 {
            let (l, r) = (f[0].into(), f[1].into());
            *f = gains.map(|[a, b]| T::from_mix(l * a + r * b));
        }
    }
}

/// The settings, shared with the encode thread; [`Channels::default`] at
/// first (nothing swapped, an earbud alone gets the mono mix)
#[derive(Clone, Debug, Default)]
pub struct ChannelsHandle(Arc<AtomicU8>);

impl ChannelsHandle {
    pub fn set(&self, c: Channels) {
        let before = Channels::from_bits(self.0.swap(c.bits(), Ordering::Relaxed));
        if before != c {
            tracing::info!(
                "LE Audio: channels {}, an earbud alone plays {}",
                if c.swap { "swapped" } else { "as they are" },
                c.alone.key()
            );
        }
    }

    pub fn get(&self) -> Channels {
        Channels::from_bits(self.0.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ChannelSource::*;

    /// What an encode thread makes of `frames` with `map`
    fn mapped<T: Copy + Into<f64> + FromMix>(map: impl Into<OutputMap>, mut frames: Vec<T>) -> Vec<T> {
        let handle = MapHandle::default();
        let mut m = Mapped::new(handle.clone());
        handle.set(map);
        m.refresh();
        m.apply(&mut frames);
        frames
    }

    #[test]
    fn a_pick_is_a_mapping_and_back() {
        let played = [
            (Pick::Stereo, [1000, -301]),
            (Pick::Left, [1000, 1000]),
            (Pick::Right, [-301, -301]),
            (Pick::Mono, [350, 350]),
        ];
        for (pick, want) in played {
            assert_eq!(Pick::of(&OutputMap::from(pick).with_offset_us(500)), Some(pick));
            assert_eq!(mapped(pick, vec![1000i32, -301]), want, "{pick:?}");
            assert_eq!(mapped(pick, vec![1000i16, -301]), want.map(|v| v as i16), "{pick:?}");
        }
    }

    /// Gains and polarity are carried out where no pick does it, and held to
    /// the sample's range
    #[test]
    fn any_mapping_is_played() {
        let swapped = OutputMap::new(&[ChannelFeed::of(1), ChannelFeed::of(0)]);
        assert_eq!((Pick::of(&swapped), Pick::of(&OutputMap::through(6))), (None, None));
        assert_eq!(mapped(swapped, vec![1000i32, -300]), [-300, 1000]);
        let inverted = ChannelFeed { inverted: true, ..ChannelFeed::of(0) };
        let map = OutputMap::new(&[inverted, ChannelFeed::mix(&[(0, 0.5), (1, 2.0)])]);
        assert_eq!(Pick::of(&map), None);
        assert_eq!(mapped(map, vec![1000i16, -300, i16::MIN, i16::MAX]), [-1000, -100, i16::MAX, i16::MAX]);
        // One channel: the other side is silent
        assert_eq!(mapped(OutputMap::through(1), vec![1000i32, -300]), [1000, 0]);
    }

    #[test]
    fn swapping_exchanges_the_sides_and_leaves_mono() {
        let c = Channels { swap: true, alone: AloneChannel::Auto };
        assert_eq!(c.source(Left, false), Right);
        assert_eq!(c.source(Right, false), Left);
        assert_eq!(c.source(RearLeft, false), RearRight);
        assert_eq!(c.source(Mono, false), Mono);
        assert_eq!(Channels::default().source(Left, false), Left);
    }

    #[test]
    fn an_earbud_alone_plays_what_was_chosen() {
        let with = |alone| Channels { swap: true, alone };
        // The sound's own channel, swapped or not
        assert_eq!(with(AloneChannel::Left).source(Right, true), Left);
        assert_eq!(with(AloneChannel::Right).source(Right, true), Right);
        assert_eq!(with(AloneChannel::Mono).source(Left, true), Mono);
        // Auto: its own side, as planned (swapped too)
        assert_eq!(with(AloneChannel::Auto).source(Left, true), Right);
        assert_eq!(Channels { swap: false, alone: AloneChannel::Auto }.source(Left, true), Left);
        // Not alone: the setting does not count
        assert_eq!(with(AloneChannel::Mono).source(Left, false), Right);
    }

    #[test]
    fn a_pick_plays_one_side_or_the_mix_on_both() {
        let run = |p: Pick| {
            let mut f: Vec<i16> = vec![100, -300, 7, 8];
            p.apply(&mut f);
            f
        };
        assert_eq!(run(Pick::Stereo), [100, -300, 7, 8]);
        assert_eq!(run(Pick::Left), [100, 100, 7, 7]);
        assert_eq!(run(Pick::Right), [-300, -300, 8, 8]);
        assert_eq!(run(Pick::Mono), [-100, -100, 8, 8]);
        let mut big = vec![i32::MAX, i32::MAX];
        Pick::Mono.apply(&mut big);
        assert_eq!(big, [i32::MAX, i32::MAX]);
        let h = MapHandle::default();
        for p in [Pick::Left, Pick::Right, Pick::Mono, Pick::Stereo] {
            h.set(p);
            assert_eq!(Pick::of(&h.get()), Some(p));
            assert_eq!(Pick::from_key(p.key()), Some(p));
        }
    }

    #[test]
    fn the_handle_keeps_both_and_the_keys_go_both_ways() {
        let h = ChannelsHandle::default();
        assert_eq!(h.get(), Channels { swap: false, alone: AloneChannel::Mono });
        for alone in [AloneChannel::Auto, AloneChannel::Left, AloneChannel::Right, AloneChannel::Mono] {
            for swap in [false, true] {
                h.set(Channels { swap, alone });
                assert_eq!(h.get(), Channels { swap, alone });
            }
            assert_eq!(AloneChannel::from_key(alone.key()), alone);
        }
        assert_eq!(AloneChannel::from_key("anything"), AloneChannel::Mono);
    }
}
