//! How a codec shows on the UI's codec cards ([`UiCard`]): its comparison
//! bars, its quality modes with their bit rates, the sample rates and bit
//! depths its settings offer, and where its card goes.
//!
//! Each codec family declares its cards ([`crate::Negotiate::ui`]); the
//! core sends them to the UI as its codec catalogue, in their default order.
//! No text to translate and no UI code may be added here: the UI names a
//! card and a quality by its key, and shows a codec it has no text for by
//! the codec's own name.

use crate::CodecKind;

/// The sample rates most codecs offer (0 = Auto)
pub const RATES: &[u32] = &[0, 44100, 48000];
/// A hi-res codec's: 88.2 and 96 kHz too
pub const HI_RES_RATES: &[u32] = &[0, 44100, 48000, 88200, 96000];
/// No bit depth to choose (the codec carries [`UiCard::bits`])
pub const NO_DEPTHS: &[u32] = &[0];
/// 16 or 24-bit to choose (0 = Auto)
pub const HI_RES_DEPTHS: &[u32] = &[0, 16, 24];

/// One quality mode of a codec card: its key ("hq", "sq", ...) and its bit
/// rate as the card shows it (kbps, "~345" where it is about that)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiQuality {
    pub id: &'static str,
    pub kbps: Option<&'static str>,
    /// At 44.1 kHz (and 88.2 kHz, where the codec has it), when other
    pub kbps_44k: Option<&'static str>,
    /// At 96 kHz, when other
    pub kbps_96k: Option<&'static str>,
}

impl UiQuality {
    pub const fn new(id: &'static str, kbps: &'static str) -> UiQuality {
        UiQuality { id, kbps: Some(kbps), kbps_44k: None, kbps_96k: None }
    }

    pub const fn at_44k(self, kbps: &'static str) -> UiQuality {
        UiQuality { kbps_44k: Some(kbps), ..self }
    }

    pub const fn at_96k(self, kbps: &'static str) -> UiQuality {
        UiQuality { kbps_96k: Some(kbps), ..self }
    }
}

/// The comparison bars of a card, 1..5 each
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiBars {
    pub quality: u8,
    pub latency: u8,
    pub stability: u8,
}

/// One codec card
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiCard {
    /// The card's own key and name when it is not the codec's (aptX
    /// Adaptive's low latency mode, "aptxadll"); None: the codec's
    pub card: Option<(&'static str, &'static str)>,
    /// The card goes right after this one (its key) in the default order;
    /// None: in Auto's order ([`crate::CodecKind::AUTO_PRIORITY`]), and
    /// after those for a codec Auto never takes
    pub after: Option<&'static str>,
    pub bars: UiBars,
    /// Its quality modes; none: the codec has one bit rate
    /// ([`UiCard::fixed_kbps`])
    pub qualities: &'static [UiQuality],
    /// The ABR switch: an adaptive bit rate (SBC's adaptive bitpool)
    pub abr: bool,
    /// The ABR switch is variable bit rate (AAC)
    pub vbr: bool,
    /// The SBC bitpool and frame setup can be chosen
    pub bitpool: bool,
    /// The sample rates its settings offer, 0 (Auto) first
    pub rates: &'static [u32],
    /// The bit depths its settings offer, 0 (Auto) first
    pub depths: &'static [u32],
    /// Its one bit rate at 44.1 and 48 kHz when it has no quality modes
    pub fixed_kbps: Option<[u32; 2]>,
    /// The bit depth it always carries when there is no choice (16 if not
    /// set)
    pub bits: Option<u32>,
}

impl UiCard {
    /// A card with nothing to choose, at the usual rates
    pub const BASE: UiCard = UiCard {
        card: None,
        after: None,
        bars: UiBars { quality: 1, latency: 1, stability: 1 },
        qualities: &[],
        abr: false,
        vbr: false,
        bitpool: false,
        rates: RATES,
        depths: NO_DEPTHS,
        fixed_kbps: None,
        bits: None,
    };

    /// [`UiCard::BASE`] with these bars
    pub const fn bars(quality: u8, latency: u8, stability: u8) -> UiCard {
        UiCard { bars: UiBars { quality, latency, stability }, ..UiCard::BASE }
    }

    /// The card's key: its own, else the codec's
    pub fn key(&self, kind: CodecKind) -> &'static str {
        self.card.map_or(kind.key(), |(key, _)| key)
    }

    /// The card's name: its own, else the codec's
    pub fn name(&self, kind: CodecKind) -> &'static str {
        self.card.map_or(kind.name(), |(_, name)| name)
    }
}
