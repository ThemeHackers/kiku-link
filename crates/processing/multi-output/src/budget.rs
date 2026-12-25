//! The bit rate several outputs share: what Auto keeps an output to, and an
//! output that keeps dropping packets.

use codec::CodecKind;
use codec::caps::RemoteCaps;

/// What Auto keeps a further headphone's stream to. Several streams share
/// one radio: classic Bluetooth carries roughly 1 to 1.4 Mbit/s in practice,
/// less with interference, and each link also needs its polls and
/// retransmissions. Three streams of 200 to 380 kbps leave room for that;
/// aptX HD (576 kbps) or LDAC (330 to 990) beside two others do not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Budget {
    /// AAC at 192 kbps, aptX Adaptive under ABR from its middle level (318
    /// to 364 kbps), aptX (352 / 384 kbps), SBC at bitpool 35 (229 / 249
    /// kbps)
    #[default]
    Modest,
    /// After sustained drops: AAC at 128 kbps or SBC at bitpool 29 (196 /
    /// 213 kbps)
    Low,
}

impl Budget {
    /// The codecs Auto takes, best first
    pub fn codecs(self) -> &'static [CodecKind] {
        match self {
            Budget::Modest => &[CodecKind::Aac, CodecKind::AptxAdaptive, CodecKind::Aptx, CodecKind::Sbc],
            Budget::Low => &[CodecKind::Aac, CodecKind::Sbc],
        }
    }

    /// The level each codec takes its bit rate by ([`codec::Codec::apply_budget`])
    pub fn level(self) -> codec::BudgetLevel {
        match self {
            Budget::Modest => codec::BudgetLevel::Modest,
            Budget::Low => codec::BudgetLevel::Low,
        }
    }
}

/// Auto's codec for a further headphone that lists `remote`: the stream's
/// (`primary`) where it is within the budget and listed, else the first of
/// the budget's codecs it lists. None when it lists none of them (every
/// sink lists SBC).
pub fn auto_codec(remote: &RemoteCaps, primary: Option<CodecKind>, budget: Budget) -> Option<CodecKind> {
    let usable = |k: CodecKind| codec::descriptor(k).is_some() && remote.has(k);
    let list = budget.codecs();
    primary.filter(|&p| list.contains(&p) && usable(p)).or_else(|| list.iter().copied().find(|&k| usable(k)))
}

/// A headphone that keeps dropping packets: [`DropWatch::BAD_WINDOWS`]
/// windows in a row (not the first one, which holds the start) each with at
/// least [`DropWatch::MIN_DROPS`] packets dropped and
/// [`DropWatch::PERCENT`] % of those sent or dropped
#[derive(Debug, Default)]
pub struct DropWatch {
    sent: u64,
    dropped: u64,
    windows: u32,
    bad: u32,
}

impl DropWatch {
    /// Bad windows in a row
    pub const BAD_WINDOWS: u32 = 3;
    /// Packets dropped in a bad window at least
    pub const MIN_DROPS: u64 = 10;
    /// ... and this share of the packets sent or dropped (%)
    pub const PERCENT: u64 = 2;

    /// Starts with the totals so far
    pub fn new(sent: u64, dropped: u64) -> DropWatch {
        DropWatch { sent, dropped, ..Default::default() }
    }

    /// The totals at the end of a window; true when it keeps dropping
    pub fn window(&mut self, sent: u64, dropped: u64) -> bool {
        let ds = sent.saturating_sub(self.sent);
        let dd = dropped.saturating_sub(self.dropped);
        (self.sent, self.dropped) = (sent, dropped);
        self.windows += 1;
        let bad = self.windows > 1 && dd >= Self::MIN_DROPS && dd * 100 >= (ds + dd) * Self::PERCENT;
        self.bad = if bad { self.bad + 1 } else { 0 };
        self.bad >= Self::BAD_WINDOWS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_takes_a_modest_codec_for_a_further_headphone() {
        let mut remote = RemoteCaps::default();
        remote.add_sbc(1);
        // LDAC and aptX HD listed: never taken by Auto here
        remote.add_vendor(2, &[0x2D, 0x01, 0, 0, 0xAA, 0x00, 0x3C, 0x07]);
        remote.add_vendor(3, &[0xD7, 0, 0, 0, 0x24, 0x00, 0x32, 0, 0, 0, 0]);
        assert_eq!(auto_codec(&remote, Some(CodecKind::Ldac), Budget::Modest), Some(CodecKind::Sbc));
        remote.add_vendor(4, &[0x4F, 0, 0, 0, 0x01, 0x00, 0x32]);
        let aptx = if CodecKind::Aptx.available() { CodecKind::Aptx } else { CodecKind::Sbc };
        assert_eq!(auto_codec(&remote, None, Budget::Modest), Some(aptx));
        // The stream's codec where it is a modest one, though aptX ranks higher
        assert_eq!(auto_codec(&remote, Some(CodecKind::Sbc), Budget::Modest), Some(CodecKind::Sbc));
        remote.add_aac(5);
        let aac = if CodecKind::Aac.available() { CodecKind::Aac } else { aptx };
        assert_eq!(auto_codec(&remote, Some(CodecKind::AptxHd), Budget::Modest), Some(aac));
        // A lower budget: no aptX
        let low = if CodecKind::Aac.available() { CodecKind::Aac } else { CodecKind::Sbc };
        assert_eq!(auto_codec(&remote, Some(CodecKind::Aptx), Budget::Low), Some(low));
        assert_eq!(auto_codec(&RemoteCaps::default(), None, Budget::Modest), None);
    }

    #[test]
    fn sustained_drops_step_down_after_three_windows() {
        let mut w = DropWatch::new(0, 0);
        // The first window holds the start: not counted
        assert!(!w.window(100, 50));
        // 20 of 120 dropped: bad; a clean window starts the count again
        assert!(!w.window(200, 70));
        assert!(!w.window(300, 70));
        assert!(!w.window(400, 90));
        assert!(!w.window(500, 110));
        assert!(w.window(600, 130));
        // Few drops, or under 2 %, do not count
        let mut w = DropWatch::new(0, 0);
        w.window(0, 0);
        for i in 1..=5 {
            assert!(!w.window(i * 1000, i * 9));
        }
        let mut w = DropWatch::new(0, 0);
        w.window(0, 0);
        for i in 1..=5 {
            assert!(!w.window(i * 1000, i * 15));
        }
    }
}
