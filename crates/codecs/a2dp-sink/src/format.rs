//! A configured stream's format: the codec, its rate and channels, read by
//! the codec's family from the codec information a source set
//! ([`codec::Negotiate::sink_format`]). No codec's layout may be added here.

use codec::CodecKind;
use codec::caps::read_vendor;

/// What a [`crate::Decoder`] decodes
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamFormat {
    pub kind: CodecKind,
    /// Sample rate of the decoded audio
    pub rate: u32,
    /// Channels the source sends (the decoded audio is always stereo)
    pub channels: u8,
    /// Sample bit depth the source sends (16 when the codec does not say)
    pub bits: u8,
    /// A short description for the log and the tool's screen
    pub description: String,
}

impl StreamFormat {
    /// The packets start with an RTP header
    pub fn has_rtp(&self) -> bool {
        !matches!(self.kind, CodecKind::Aptx | CodecKind::AptxLl | CodecKind::FastStream)
    }
}

/// The format of a stream of `kind` from the codec information `info` a
/// source configured (vendor codecs: vendor and codec ID first)
pub fn stream_format(kind: CodecKind, info: &[u8]) -> Result<StreamFormat, String> {
    let codec = codec::negotiation(kind);
    if codec::negotiation(codec.shares_endpoint_of()).sink_endpoint().is_none() {
        return Err(format!("{kind} has no decoder"));
    }
    let ids = kind.vendor_ids();
    if !ids.is_empty() {
        let vendor = read_vendor(info).ok_or_else(|| format!("{kind}: no codec information"))?;
        if !ids.contains(&vendor) {
            return Err(format!("{kind}: another codec's information"));
        }
    }
    let f = codec.sink_format(info).map_err(|e| format!("{kind}: {e}"))?;
    if f.rate == 0 || f.channels == 0 {
        return Err(format!("{kind}: no rate or channels in the configuration {info:02X?}"));
    }
    let description = format!("{kind}, {} kHz{}", khz(f.rate), f.detail);
    Ok(StreamFormat { kind, rate: f.rate, channels: f.channels, bits: f.bits, description })
}

fn khz(rate: u32) -> String {
    if rate.is_multiple_of(1000) { (rate / 1000).to_string() } else { format!("{:.1}", f64::from(rate) / 1000.0) }
}
