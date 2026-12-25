//! The codecs the window offers: the core's codec catalogue
//! (`Snapshot::codec_catalogue`) with the window's own names for them.
//!
//! [`crate::store::Store`] hands each snapshot's catalogue to [`take`].
//! Until the core has answered, in the demo mode and with a core that sends
//! none, the window uses its copy, codecs.json. The core's test
//! `the_uis_copy_is_the_same` fails when the two differ and rewrites the
//! copy with `UPDATE_GOLDEN=1`.
//!
//! What a codec has (qualities, bit rates, sample rates, ...) must not be
//! added here: it comes from the codec's family. Only the translation keys
//! are the window's ([`LABELS`]); a codec without one shows its own name.

use std::sync::LazyLock;

use ipc::CodecCard;

/// 1..5 for the comparison bars
pub type Bars = ipc::CodecBars;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QualityMode {
    pub id: &'static str,
    /// Translation key of the name
    pub label: &'static str,
    /// Its bit rate; none: Auto's, which depends on the codec
    pub kbps: Option<&'static str>,
    /// At 44.1 / 88.2 kHz and at 96 kHz, where it differs
    pub kbps_44k: Option<&'static str>,
    pub kbps_96k: Option<&'static str>,
}

/// A codec card: "auto", a codec, or aptX Adaptive's low latency mode
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodecSpec {
    pub id: &'static str,
    /// The codec it is (what the device lists and the core streams):
    /// aptX Adaptive LL's is aptX Adaptive
    pub codec: &'static str,
    /// The codec's own name ("LDAC")
    pub name: &'static str,
    /// Translation key of the name; the name itself for a codec without one
    /// (`i18n::t` gives back a key it does not know)
    pub label: &'static str,
    /// 1..5 for the comparison bars (Auto has none: it depends on the device)
    pub bars: Option<Bars>,
    /// Quality modes; empty: the codec has a fixed bitrate
    pub qualities: &'static [QualityMode],
    pub abr: bool,
    /// The capture rates to choose from (0 = auto)
    pub rates: &'static [u32],
    /// The bit depths to choose from (0 = auto; alone: no choice)
    pub depths: &'static [u32],
    /// Its one bit rate at 44.1 / 48 kHz when it has no qualities (core:
    /// Encoder::bitrate_kbps)
    pub fixed_kbps: Option<[u32; 2]>,
    /// The bit depth it always carries when there is no choice (16 if not set)
    pub bits: Option<u32>,
    /// Variable bit rate (where the headphones list it), on the "abr" setting
    pub vbr: bool,
    /// The SBC bitpool and frame setup (blocks, subbands, allocation) can be chosen
    pub bitpool: bool,
    /// Shown and used only in developer mode (core: CodecKind::developer_only):
    /// outside it, a device's is left out as if it did not offer it
    pub developer: bool,
    /// The core has the encoder; one it has not is shown only in developer
    /// mode
    pub built_in: bool,
    /// Auto may take it
    pub auto: bool,
    /// The keys of the codec's options in a profile
    pub options: &'static [&'static str],
}

impl CodecSpec {
    /// The codec has the option `key`
    pub fn has_option(&self, key: &str) -> bool {
        self.options.contains(&key)
    }
}

/// Auto-select takes the best options (issue #86). Auto may pick a codec
/// with ABR and 24-bit, so it offers both.
pub(crate) static AUTO: CodecSpec = CodecSpec {
    id: "auto",
    codec: "auto",
    name: "Auto",
    label: "codec.auto",
    bars: None,
    qualities: &[QualityMode { id: "hq", label: "quality.high", kbps: None, kbps_44k: None, kbps_96k: None }],
    abr: true,
    rates: &[0, 44100, 48000],
    depths: &[0, 16, 24],
    fixed_kbps: None,
    bits: None,
    vbr: false,
    bitpool: false,
    developer: false,
    built_in: true,
    auto: false,
    options: &[],
};

/// The cards' translation keys, in the order of the lists that name every
/// codec ([`Catalogue::codecs`])
const LABELS: [(&str, &str); 14] = [
    ("ldac", "codec.ldac"),
    ("lhdcv5", "codec.lhdc_v5"),
    ("aptxhd", "codec.aptx_hd"),
    ("aptx", "codec.aptx"),
    ("aptxll", "codec.aptx_ll"),
    ("aptxad", "codec.aptx_adaptive"),
    ("aptxadll", "codec.aptx_adaptive_ll"),
    ("opus", "codec.opus"),
    ("aac", "codec.aac"),
    ("sbcxq", "codec.sbc_xq"),
    ("sbc", "codec.sbc"),
    ("faststream", "codec.faststream"),
    ("opus05", "codec.opus05"),
    ("ssc", "codec.ssc"),
];

/// A quality mode's translation key; its id for one without
fn quality_label(id: &'static str) -> &'static str {
    match id {
        "hq" => "quality.high",
        "mhq" => "quality.medium_high",
        "sq" => "quality.medium",
        "mq" => "quality.low",
        "ll" => "quality.low_latency",
        _ => id,
    }
}

/// A catalogue as the window's rules read it
#[derive(Debug)]
pub struct Catalogue {
    /// As the core sent it
    source: Vec<CodecCard>,
    /// The cards in their default order
    cards: Vec<CodecSpec>,
    order: Vec<&'static str>,
    auto_order: Vec<&'static str>,
    codecs: Vec<CodecSpec>,
}

impl Catalogue {
    /// Keeps the texts for the rest of the program (the rules hand them on
    /// as `&'static str`): made once per catalogue received that differs
    /// from the one in use
    fn new(source: Vec<CodecCard>) -> Catalogue {
        let mut cards: Vec<CodecSpec> = Vec::with_capacity(source.len());
        for card in &source {
            if !(card.id.is_empty() || card.id == AUTO.id || cards.iter().any(|c| c.id == card.id)) {
                cards.push(spec(card));
            }
        }
        // A mode's card belongs to its codec: not in the lists of codecs
        let mut codecs: Vec<CodecSpec> = cards.iter().filter(|c| c.id == c.codec).copied().collect();
        codecs.sort_by_key(|c| LABELS.iter().position(|(id, _)| *id == c.id).unwrap_or(LABELS.len()));
        codecs.insert(0, AUTO);
        Catalogue {
            order: cards.iter().map(|c| c.id).collect(),
            auto_order: cards.iter().filter(|c| c.auto).map(|c| c.id).collect(),
            codecs,
            cards,
            source,
        }
    }

    pub fn card(&self, id: &str) -> Option<&CodecSpec> {
        self.cards.iter().find(|c| c.id == id)
    }

    /// The default order of a device's codec cards: Auto's order, a mode's
    /// card and Opus 05 beside their codec, the codecs Auto never takes last
    pub fn card_order(&self) -> &[&'static str] {
        &self.order
    }

    /// Auto's choice, highest sound quality first (core:
    /// CodecKind::AUTO_PRIORITY, issue #86)
    pub fn auto_order(&self) -> &[&'static str] {
        &self.auto_order
    }

    /// "auto", then every codec (no mode's card), as a list to choose one
    /// from shows them
    pub fn codecs(&self) -> &[CodecSpec] {
        &self.codecs
    }
}

fn keep(text: &str) -> &'static str {
    String::leak(text.to_owned())
}

fn spec(c: &CodecCard) -> CodecSpec {
    let text = |t: &Option<String>| t.as_deref().map(keep);
    let id = keep(&c.id);
    let name = keep(if c.name.is_empty() { &c.id } else { &c.name });
    let qualities: Vec<QualityMode> = c
        .qualities
        .iter()
        .map(|q| {
            let id = keep(&q.id);
            QualityMode {
                id,
                label: quality_label(id),
                kbps: text(&q.kbps),
                kbps_44k: text(&q.kbps_44k),
                kbps_96k: text(&q.kbps_96k),
            }
        })
        .collect();
    let options: Vec<&'static str> = c.options.iter().map(|o| keep(&o.key)).collect();
    CodecSpec {
        id,
        codec: if c.codec.is_empty() { id } else { keep(&c.codec) },
        name,
        label: LABELS.iter().find(|(key, _)| *key == id).map_or(name, |(_, label)| label),
        bars: Some(c.bars),
        qualities: Vec::leak(qualities),
        abr: c.abr,
        rates: Vec::leak(c.rates.clone()),
        depths: Vec::leak(c.depths.clone()),
        fixed_kbps: c.fixed_kbps,
        bits: c.bits,
        vbr: c.vbr,
        bitpool: c.bitpool,
        developer: c.developer,
        built_in: c.built_in,
        auto: c.auto,
        options: Vec::leak(options),
    }
}

/// The window's copy of the catalogue
static COPY: LazyLock<Catalogue> = LazyLock::new(|| {
    Catalogue::new(serde_json::from_str(include_str!("../codecs.json")).expect("codecs.json is a codec catalogue"))
});

/// The catalogue in use; None: the copy. Per thread in the tests, which run
/// side by side.
#[cfg(not(test))]
mod in_use {
    use super::Catalogue;
    use std::sync::{PoisonError, RwLock};

    static IN_USE: RwLock<Option<&'static Catalogue>> = RwLock::new(None);

    pub fn get() -> Option<&'static Catalogue> {
        *IN_USE.read().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set(c: Option<&'static Catalogue>) {
        *IN_USE.write().unwrap_or_else(PoisonError::into_inner) = c;
    }
}

#[cfg(test)]
mod in_use {
    use super::Catalogue;
    use std::cell::Cell;

    thread_local!(static IN_USE: Cell<Option<&'static Catalogue>> = const { Cell::new(None) });

    pub fn get() -> Option<&'static Catalogue> {
        IN_USE.get()
    }

    pub fn set(c: Option<&'static Catalogue>) {
        IN_USE.set(c);
    }
}

/// The catalogue in use
pub fn current() -> &'static Catalogue {
    in_use::get().unwrap_or(&COPY)
}

/// Uses a snapshot's catalogue from now on; an empty one (a core before the
/// catalogue): the window's copy
pub fn take(cards: &[CodecCard]) {
    if cards.is_empty() || cards == COPY.source {
        in_use::set(None);
    } else if in_use::get().is_none_or(|c| c.source != cards) {
        in_use::set(Some(Box::leak(Box::new(Catalogue::new(cards.to_vec())))));
    }
}

/// The card of the catalogue in use, else of the copy: a codec only the
/// window knows (an older core) keeps its name and settings
pub fn card(id: &str) -> Option<&'static CodecSpec> {
    current().card(id).or_else(|| COPY.card(id))
}

/// A codec's key or name in small letters, without spaces, "_" and "-"
pub(crate) fn plain(name: &str) -> String {
    name.to_lowercase().chars().filter(|&c| !(crate::format::js_space(c) || c == '_' || c == '-')).collect()
}

/// The codec of a key or name in [`plain`] letters
pub(crate) fn by_plain_name(name: &str) -> Option<&'static CodecSpec> {
    let named = |c: &&CodecSpec| c.id == c.codec && (plain(c.id) == name || plain(c.name) == name);
    current().cards.iter().find(named).or_else(|| COPY.cards.iter().find(named))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codecs::*;
    use crate::i18n::{english_text, t};

    fn copy() -> Vec<CodecCard> {
        COPY.source.clone()
    }

    /// A codec added later: its own name, no text of the window's
    fn later() -> CodecCard {
        CodecCard {
            id: "newc".into(),
            codec: "newc".into(),
            name: "New Codec".into(),
            built_in: true,
            bars: Bars { quality: 3, latency: 3, stability: 3 },
            qualities: vec![ipc::CodecQuality { id: "hq".into(), kbps: Some("500".into()), ..Default::default() }],
            rates: vec![0, 48000],
            depths: vec![0, 16, 24],
            options: vec![ipc::CodecOption { key: "newc_mode".into(), kind: "text".into() }],
            ..Default::default()
        }
    }

    #[test]
    fn every_card_of_the_copy_has_its_name_in_the_language_files() {
        let english = |key: &str| english_text(&ipc::Msg::new(key));
        for c in &COPY.cards {
            assert_ne!(english(c.label), c.label, "{}: add its name to LABELS and app/lang", c.id);
            for q in c.qualities {
                assert_ne!(english(q.label), q.label, "{}: quality {}", c.id, q.id);
            }
        }
        for (id, _) in LABELS {
            assert!(COPY.card(id).is_some(), "{id} is no card any more");
        }
    }

    #[test]
    fn the_lists_of_codecs_keep_their_order() {
        assert_eq!(
            COPY.codecs().iter().map(|c| c.id).collect::<Vec<_>>(),
            [
                "auto",
                "ldac",
                "lhdcv5",
                "aptxhd",
                "aptx",
                "aptxll",
                "aptxad",
                "opus",
                "aac",
                "sbcxq",
                "sbc",
                "faststream",
                "opus05",
                "ssc"
            ]
        );
        assert_eq!(
            COPY.card_order(),
            [
                "lhdcv5",
                "ldac",
                "aptxad",
                "aptxadll",
                "opus",
                "opus05",
                "aptxhd",
                "aptx",
                "aptxll",
                "aac",
                "sbcxq",
                "sbc",
                "ssc",
                "faststream"
            ]
        );
    }

    #[test]
    fn a_codec_the_window_has_no_text_for_shows_by_its_own_name() {
        take(&[copy(), vec![later()]].concat());
        assert_eq!(card_order::<&str>(&[]).last(), Some(&"newc"));
        assert_eq!(t(codec_spec("newc").label), "New Codec");
        assert_eq!(codec_label_key("New Codec"), "New Codec");
        assert_eq!(sample_rates("newc"), [0, 48000]);
        assert_eq!((auto_sample_rate("newc", None), auto_bit_depth("newc", None)), (48000, 24));
        assert_eq!(quality_kbps("newc", "hq", 0, 0).as_deref(), Some("500"));
        assert!(!developer_only("newc") && !default_auto_order().contains(&"newc"));
        // Another core without it: as before
        take(&copy());
        assert!(!default_card_order().contains(&"newc"));
        assert_eq!(codec_spec("newc").id, "auto");
        assert_eq!(codec_label_key("New Codec"), "");
    }

    #[test]
    fn a_later_codecs_options_stay_with_its_card() {
        use crate::profile::with_codec;
        take(&[copy(), vec![later()]].concat());
        let mode = serde_json::json!("wide");
        let mut p = ipc::Profile { codec: "newc".into(), ..crate::sbc::mock::sample_profile() };
        p.other.insert("newc_mode".into(), mode.clone());
        assert_eq!(fit_to_codec(&p).other.get("newc_mode"), Some(&mode));
        // Another codec: kept for the card, not in use
        let aac = with_codec(&p, "aac", None);
        assert!(aac.other.is_empty());
        assert_eq!(aac.codec_settings["newc"].other.get("newc_mode"), Some(&mode));
        // Back, and through the card's "..." dialog
        let back = with_codec(&aac, "newc", None);
        assert_eq!(back.other, p.other);
        let values = crate::view::codecs::values_of(&back.codec_choice());
        assert_eq!(values.other, p.other);
        assert_eq!(with_codec(&aac, "newc", Some(&values)).other, p.other);
    }

    #[test]
    fn a_codec_not_in_the_core_is_offered_in_developer_mode_only() {
        let mut cards = copy();
        cards.iter_mut().find(|c| c.id == "ldac").unwrap().built_in = false;
        take(&cards);
        assert!(developer_only("ldac"));
        assert!(!offered_codecs(default_card_order(), false).contains(&"ldac"));
        assert!(offered_codecs(default_card_order(), true).contains(&"ldac"));
        assert_eq!(codec_spec("ldac").label, "codec.ldac");
    }

    #[test]
    fn a_core_without_a_catalogue_or_a_codec_keeps_what_the_window_knows() {
        take(&[]);
        assert!(std::ptr::eq(current(), &*COPY));
        take(&copy()[1..]);
        assert!(!default_card_order().contains(&"lhdcv5"));
        assert_eq!(codec_spec("lhdcv5").label, "codec.lhdc_v5");
        // The same catalogue again: kept as it is
        let before = current();
        take(&copy()[1..]);
        assert!(std::ptr::eq(before, current()));
    }
}
