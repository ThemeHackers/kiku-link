//! What earbuds report over their own control channel, as plain data:
//! batteries, noise control, equalizer, multipoint, where the buds are. The
//! core turns it into the types the window gets.

/// What earbuds report over their own control channel
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BudsStatus {
    /// None while unknown or not there (not in the case, say)
    pub left: Option<BudBattery>,
    pub right: Option<BudBattery>,
    pub case: Option<BudBattery>,
    /// The listening mode in force, None while unknown
    pub noise: Option<NoiseMode>,
    /// The listening modes the earbuds offer, in this order; empty: no
    /// noise control
    pub noise_modes: Vec<NoiseMode>,
    /// Another app controls the earbuds (over the RFCOMM passthrough):
    /// every control here shows what it set, as the earbuds reported it;
    /// nothing is offered (`noise_modes` empty) and nothing can be changed
    pub read_only: bool,
    /// Connections to two devices at once (multipoint) on or off; None: not
    /// offered
    pub multipoint: Option<bool>,
    /// The earbuds' equalizer; None: not offered
    pub eq: Option<EqStatus>,
    /// Where the buds are, the one that holds the link first; empty while
    /// unknown
    pub ear: Vec<EarState>,
    /// Low latency (Huawei earbuds / iSUPER Game Mode) on or off; None: not offered
    pub low_latency: Option<bool>,
    /// Firmware version reported by the earbuds' own service (read-only)
    pub firmware: Option<String>,
    /// LDAC switch state reported by the earbuds (read-only)
    pub ldac: Option<bool>,
    /// In-ear / wear detection state reported by the earbuds (read-only)
    pub wear_detection: Option<bool>,
    /// Sleep mode state reported by the earbuds (read-only)
    pub sleep_mode: Option<bool>,
    /// Active EQ preset index reported by the earbuds (read-only)
    pub eq_preset: Option<u8>,
    /// Raw ANC triple `[mode, sub_scene, noise_value]` (read-only diagnostics)
    pub noise_raw: Option<[u8; 3]>,
    /// How the status was read ("beacon" or "gatt")
    pub source: Option<String>,
    /// What the earbuds' LE Audio link favours (Sony earbuds); None: not
    /// offered
    pub le_quality: Option<LeQualityStatus>,
}

/// The earbuds' own LE Audio setting ([`BudsStatus::le_quality`])
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeQualityStatus {
    pub mode: LeQuality,
    /// Those the earbuds offer, in their order
    pub modes: Vec<LeQuality>,
}

/// What the earbuds' LE Audio link favours
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeQuality {
    HighReliability,
    LowLatency,
    /// Low latency, with less of the earbuds' own equalizer
    LowLatencyLimitedEq,
}

/// The earbuds' equalizer ([`BudsStatus::eq`])
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EqStatus {
    /// The earbuds' presets, as their maker's app names them, in its order;
    /// empty: custom bands only
    pub presets: Vec<String>,
    /// The preset in force, an index into `presets`; None: the custom bands
    /// (when there are any), or unknown
    pub preset: Option<u32>,
    /// The custom bands the earbuds take, low to high; empty: presets only
    pub bands: Vec<EqBand>,
    /// The custom bands' gains in force, tenths of a dB, one per band;
    /// empty while unknown
    pub gains: Vec<i16>,
}

/// A custom equalizer band ([`EqStatus::bands`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EqBand {
    /// Its centre frequency
    pub hz: u32,
    /// Its gain's range and step, tenths of a dB (-60, 60, 10: -6 to +6
    /// dB in 1 dB steps)
    pub min: i16,
    pub max: i16,
    pub step: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudBattery {
    /// 0..=100
    pub percent: u8,
    pub charging: bool,
}

/// A listening mode of earbuds with noise control
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoiseMode {
    Off,
    NoiseCancellation,
    Transparency,
    Adaptive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EarState {
    InEar,
    OutOfEar,
    InCase,
}
