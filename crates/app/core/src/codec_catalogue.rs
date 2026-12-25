//! The codec catalogue the UI gets with the state
//! (`ipc::Snapshot::codec_catalogue`): every codec's cards, generated from
//! the codec table, the families' cards ([`codec::Negotiate::ui`]) and their
//! options ([`codec::Negotiate::options`]).
//!
//! Nothing about one codec may be added here: it goes into its family. The
//! UI keeps a copy for the time before the core answers and for its demo
//! mode (crates/app/ui-model/codecs.json); a test here fails when the two
//! differ.

use codec::{CodecKind, OptionKind, UiCard};

/// The cards in their default order, those of a codec that is not in this
/// build too (`built_in` false)
pub fn catalogue() -> Vec<ipc::CodecCard> {
    codec::ui_cards().into_iter().map(|(kind, card)| to_ipc(kind, card)).collect()
}

fn to_ipc(kind: CodecKind, card: &UiCard) -> ipc::CodecCard {
    ipc::CodecCard {
        id: card.key(kind).into(),
        codec: kind.key().into(),
        name: card.name(kind).into(),
        built_in: kind.available(),
        developer: kind.developer_only(),
        // A mode's own card is never Auto's
        auto: card.card.is_none() && CodecKind::AUTO_PRIORITY.contains(&kind),
        bars: ipc::CodecBars { quality: card.bars.quality, latency: card.bars.latency, stability: card.bars.stability },
        qualities: card
            .qualities
            .iter()
            .map(|q| ipc::CodecQuality {
                id: q.id.into(),
                kbps: q.kbps.map(Into::into),
                kbps_44k: q.kbps_44k.map(Into::into),
                kbps_96k: q.kbps_96k.map(Into::into),
            })
            .collect(),
        abr: card.abr,
        vbr: card.vbr,
        bitpool: card.bitpool,
        rates: card.rates.to_vec(),
        depths: card.depths.to_vec(),
        fixed_kbps: card.fixed_kbps,
        bits: card.bits,
        options: codec::negotiation(kind)
            .options()
            .iter()
            .map(|o| ipc::CodecOption {
                key: o.key.into(),
                kind: match o.kind {
                    OptionKind::Bool => "bool",
                    OptionKind::Int => "int",
                    OptionKind::Text => "text",
                }
                .into(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The UI's copy is this catalogue. `UPDATE_GOLDEN=1` rewrites it after
    /// a change that is meant.
    #[test]
    fn the_uis_copy_is_the_same() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../ui-model/codecs.json");
        let now = serde_json::to_string_pretty(&catalogue()).unwrap() + "\n";
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            std::fs::write(path, &now).unwrap();
        }
        let copy = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
        assert!(copy == now, "crates/app/ui-model/codecs.json is not the core's catalogue: run with UPDATE_GOLDEN=1");
    }

    #[test]
    fn autos_cards_are_in_autos_order() {
        let auto: Vec<String> = catalogue().into_iter().filter(|c| c.auto).map(|c| c.id).collect();
        assert_eq!(auto, CodecKind::AUTO_PRIORITY.map(CodecKind::key));
    }
}
