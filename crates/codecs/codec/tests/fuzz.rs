//! Any codec capabilities from headphones: what is read from them, and the
//! configuration made of them

use codec::caps::{Asks, ConfigRequest, RemoteCaps, choose, local_endpoints, sink_endpoints};
use codec::sbc::{Allocation, ChannelMode, SbcParams};
use codec::{CodecKind, Quality, negotiation};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::{Index, select};

type Sep = (u8, u8, Vec<u8>);

/// What some sink offers for one codec, with bytes changed and the end cut
/// off or longer
fn sep() -> impl Strategy<Value = Sep> {
    let all: Vec<(u8, Vec<u8>)> =
        local_endpoints().into_iter().chain(sink_endpoints()).map(|e| (e.codec_type, e.caps)).collect();
    let known = (select(all), vec((any::<Index>(), any::<u8>()), 0..4), 0usize..40, any::<bool>()).prop_map(
        |((codec_type, mut info), changes, len, cut)| {
            for (at, value) in changes {
                // The vendor and codec ID stay
                let from = if codec_type == 0xFF { 6 } else { 0 };
                if info.len() > from {
                    let at = from + at.index(info.len() - from);
                    info[at] = value;
                }
            }
            if cut {
                info.resize(len, 0);
            }
            (codec_type, info)
        },
    );
    let anything = (any::<u8>(), vec(any::<u8>(), 0..40));
    (1u8..63, prop_oneof![6 => known, 1 => anything]).prop_map(|(seid, (codec_type, info))| (seid, codec_type, info))
}

fn params() -> impl Strategy<Value = SbcParams> {
    let allocation = select(vec![None, Some(Allocation::Loudness), Some(Allocation::Snr)]);
    let mode = select(vec![
        None,
        Some(ChannelMode::Mono),
        Some(ChannelMode::DualChannel),
        Some(ChannelMode::Stereo),
        Some(ChannelMode::JointStereo),
    ]);
    (any::<u8>(), any::<u8>(), allocation, mode, any::<u8>(), any::<u8>()).prop_map(
        |(blocks, subbands, allocation, channel_mode, min_bitpool, max_bitpool)| SbcParams {
            blocks,
            subbands,
            allocation,
            channel_mode,
            min_bitpool,
            max_bitpool,
        },
    )
}

fn use_all(
    caps: &RemoteCaps,
    rate: u32,
    channels: u32,
    bits: u8,
    asks: Asks,
    sbc: SbcParams,
) -> Result<(), TestCaseError> {
    let _ = (choose(caps, None, true), caps.sbc_caps(), caps.aac_caps(), caps.aac_max_bitrate(), caps.listed_key(true));
    let _ = (caps.sbc_params(CodecKind::Sbc, sbc), caps.sbc_params(CodecKind::SbcXq, sbc), caps.listed_key(false));
    let _ = (caps.opus_stream(channels), caps.opus05_stream(), caps.opus05_bitrate_units());
    let _ = (caps.ssc_mode(rate, bits), caps.ssc_bits(rate, true), caps.pick_ssc_sample_rate(rate));
    for kind in CodecKind::ALL {
        let listed = caps.listed_sample_rates(kind);
        prop_assert!(listed.is_sorted(), "{kind} {listed:?}");
        let matched = caps.match_sample_rate(kind, rate);
        prop_assert!(listed.is_empty() || listed.contains(&matched), "{kind} {listed:?} {matched}");
        let _ = (caps.listed_bit_depths(kind), caps.listed_max_bitrate(kind), caps.opus_params(kind, channels));
        let offer = caps.offer_or_none(kind);
        for quality in [Quality::High, Quality::Mobile, Quality::LowLatency] {
            let picked = negotiation(kind).pick_rate(offer, rate, quality);
            // What is picked can be configured, if the codec is there
            for r in [rate, matched, picked] {
                let Ok(c) = caps.configuration_with(kind, r, channels, bits, asks, sbc) else { continue };
                prop_assert_eq!(Some(c.remote_seid), caps.sep(kind).map(|s| s.seid));
                let (codec_type, info) = c.request.codec_info();
                prop_assert_eq!(codec_type, kind.codec_type());
                prop_assert!(info.len() <= 255);
                if let ConfigRequest::Vendor(info) = &c.request {
                    let ids = kind.vendor_ids().iter().map(|(v, c)| [&v.to_le_bytes()[..], &c.to_le_bytes()].concat());
                    prop_assert!(ids.into_iter().any(|id| info.starts_with(&id)), "{kind} {info:02X?}");
                }
                if let ConfigRequest::Sbc { min_bitpool, max_bitpool, .. } = c.request {
                    prop_assert!((2..=250).contains(&min_bitpool) && min_bitpool <= max_bitpool && max_bitpool <= 250);
                }
                // As the sink tool reads it
                let _ = negotiation(kind).sink_format(&info);
            }
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_capabilities(
        seps in vec(sep(), 0..8),
        rate in prop_oneof![4 => select(vec![44_100u32, 48_000, 88_200, 96_000, 192_000]), 1 => any::<u32>()],
        channels in prop_oneof![4 => 1u32..3, 1 => any::<u32>()],
        bits in prop_oneof![4 => select(vec![16u8, 24, 32]), 1 => any::<u8>()],
        (vbr, lhdcv5_low_latency, aptxad_source_timed) in any::<(bool, bool, bool)>(),
        sbc in params(),
    ) {
        let mut caps = RemoteCaps::default();
        for (seid, codec_type, info) in &seps {
            caps.add_raw(*seid, *codec_type, info);
        }
        let asks = Asks { vbr, lhdcv5_low_latency, aptxad_source_timed };
        use_all(&caps, rate, channels, bits, asks, sbc)?;
        for kind in CodecKind::ALL {
            use_all(&caps.unlisted(kind), rate, channels, bits, asks, sbc)?;
            if let Some(forced) = caps.forcing(kind) {
                prop_assert!(forced.has(kind));
            }
        }
        caps.without_developer_codecs();
    }

    /// A source configures the sink tool's endpoints
    #[test]
    fn any_configuration_of_a_sink((_, _, info) in sep()) {
        for kind in CodecKind::ALL {
            let _ = negotiation(kind).sink_format(&info);
        }
    }
}
