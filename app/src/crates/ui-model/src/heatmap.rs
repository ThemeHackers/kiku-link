//! Bluetooth Proximity Signal Radar & Room Coverage Heat Map math.
//!
//! Single-antenna USB Bluetooth adapters cannot measure Angle of Arrival (AoA),
//! so this module provides two honest, practical spatial visualizations:
//!
//! 1. **Proximity Signal Radar (`RadarTracker`)**: estimates radial distance
//!    from EMA-smoothed BLE advertising RSSI (and advertised TX power when
//!    present) using the indoor Log-Distance Path Loss Model, groups devices
//!    into proximity zones (Immediate / Near / Medium / Far), resolves angular
//!    layout deterministically without overlap, and computes a radial thermal
//!    density grid around the PC adapter.
//! 2. **Room Signal Coverage Heat Map (`RoomHeatMap`)**: lets the user click
//!    locations on a room floor plan to record live link RSSI / Link Quality
//!    readings (walk-test mapping) and builds a 2D spatial signal heat grid via
//!    Inverse Distance Weighting (IDW) with Gaussian influence decay.

use std::f64::consts::TAU;

use ipc::NearbyBtDevice;

/// Indoor path-loss exponent (typical office / bedroom with light obstructions)
pub const PATH_LOSS_EXPONENT: f64 = 2.5;
/// Default BLE reference RSSI at 1 meter when no TX power AD field is advertised
pub const DEFAULT_REF_RSSI_1M: f64 = -59.0;
/// Free-space path loss at 1 meter for 2.44 GHz (~40.2 dB, standard BLE 41 dB)
pub const FSPL_1M_24GHZ_DB: f64 = 41.0;
/// Distance bounds (meters)
pub const DIST_MIN_M: f64 = 0.2;
pub const DIST_MAX_M: f64 = 25.0;
/// Radar display outer radius (meters)
pub const RADAR_MAX_M: f64 = 15.0;
/// Concentric reference rings drawn on the radar (meters)
pub const RADAR_RINGS_M: [f64; 4] = [1.0, 3.0, 7.0, 15.0];
/// Resolution of the radar background thermal density field
pub const RADAR_GRID: usize = 28;
/// Missed scans before a previously seen device expires from the radar
const MAX_STALE_SCANS: u32 = 3;
/// Temporal EMA factor across scans
const TRACKER_EMA_ALPHA: f64 = 0.45;

/// Honest radial proximity bands derived from RSSI distance estimation
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProximityZone {
    /// < 1.0 m (strong signal, right next to the adapter)
    Immediate,
    /// 1.0 - 3.0 m (same desk / immediate area)
    Near,
    /// 3.0 - 7.0 m (same room)
    Medium,
    /// > 7.0 m (adjacent room / weak fringe signal)
    Far,
}

impl ProximityZone {
    pub fn label_key(self) -> &'static str {
        match self {
            ProximityZone::Immediate => "ui.heatmap.zone_immediate",
            ProximityZone::Near => "ui.heatmap.zone_near",
            ProximityZone::Medium => "ui.heatmap.zone_medium",
            ProximityZone::Far => "ui.heatmap.zone_far",
        }
    }
}

/// Estimates radial distance in meters from RSSI (dBm) and optional advertised
/// TX Power (dBm, AD type 0x0A) via the Log-Distance Path Loss Model.
///
/// For typical 0 dBm BLE devices with PCB/chip antennas, measured RSSI at 1 m is
/// empirically around -59 dBm (~41 dB free-space loss + ~18 dB combined antenna loss).
pub fn estimate_distance_m(rssi: f64, tx_power: Option<i32>) -> f64 {
    let ref_1m = match tx_power {
        // iBeacon-style calibrated 1m measured power
        Some(p) if (-85..=-45).contains(&p) => f64::from(p),
        // Standard BLE AD 0x0A TX power at the antenna (0 m), offset from 0 dBm baseline (-59 dBm @ 1 m)
        Some(p) if (-20..=20).contains(&p) => (DEFAULT_REF_RSSI_1M + f64::from(p)).clamp(-85.0, -35.0),
        _ => DEFAULT_REF_RSSI_1M,
    };
    let exponent = (ref_1m - rssi) / (10.0 * PATH_LOSS_EXPONENT);
    10f64.powf(exponent).clamp(DIST_MIN_M, DIST_MAX_M)
}

/// Classifies an estimated distance (meters) into a proximity zone
pub fn zone_of(distance_m: f64) -> ProximityZone {
    if distance_m < 1.0 {
        ProximityZone::Immediate
    } else if distance_m < 3.0 {
        ProximityZone::Near
    } else if distance_m < 7.0 {
        ProximityZone::Medium
    } else {
        ProximityZone::Far
    }
}

/// Maps distance in meters to normalized radar radius `0.0..=1.0` using a
/// smooth log curve so 1m, 3m, 7m and 15m rings are all clearly legible.
pub fn radar_radius_norm(distance_m: f64) -> f64 {
    let d = distance_m.clamp(0.0, RADAR_MAX_M);
    ((1.0 + d).ln() / (1.0 + RADAR_MAX_M).ln()).clamp(0.06, 0.98)
}

/// Lookup for common Bluetooth SIG Company Identifiers (Manufacturer Specific Data 0xFF)
pub fn company_name(company_id: u32) -> Option<&'static str> {
    Some(match company_id {
        0x0001 => "Nokia",
        0x0002 => "Intel",
        0x0006 => "Microsoft",
        0x000A => "Qualcomm",
        0x000F => "Broadcom",
        0x0046 => "MediaTek",
        0x004C => "Apple",
        0x0057 => "Harman / JBL",
        0x0059 => "Nordic Semi",
        0x005D => "Realtek",
        0x0075 => "Samsung",
        0x0087 => "Garmin",
        0x009E => "Bose",
        0x00E0 => "Google",
        0x012D => "Sony",
        0x01DA => "Logitech",
        0x027D => "Huawei",
        0x038F => "Xiaomi",
        0x03F5 => "Audio-Technica",
        0x0494 => "Sennheiser",
        0x0553 => "Nintendo",
        0x055D => "Valve",
        0x067C => "Tile",
        0x0767 => "Anker / Soundcore",
        0x0B08 => "Nothing",
        _ => return None,
    })
}

/// Human-readable category key from Bluetooth GAP Appearance value
pub fn appearance_category_key(appearance: u32) -> &'static str {
    match appearance {
        0x03C1 => "ui.heatmap.cat_keyboard",
        0x03C2 => "ui.heatmap.cat_mouse",
        0x03C3 | 0x03C4 => "ui.heatmap.cat_gamepad",
        0x0941..=0x0944 => "ui.heatmap.cat_audio",
        0x0840..=0x087F => "ui.heatmap.cat_audio",
        _ => match appearance >> 6 {
            1 => "ui.heatmap.cat_phone",
            2 => "ui.heatmap.cat_computer",
            3 => "ui.heatmap.cat_watch",
            15 => "ui.heatmap.cat_hid",
            33 | 37 => "ui.heatmap.cat_audio",
            _ => "ui.heatmap.cat_other",
        },
    }
}

/// Deterministic base angle `[0, 2π)` from a Bluetooth address (FNV-1a 64-bit)
fn address_angle(address: &str) -> f64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in address.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    ((hash as f64) / (u64::MAX as f64)) * TAU
}

/// One smoothed device plotted on the proximity radar
#[derive(Debug, Clone, PartialEq)]
pub struct RadarDevice {
    pub address: String,
    pub name: String,
    pub vendor: Option<&'static str>,
    pub category_key: &'static str,
    pub rssi_ema: f64,
    pub rssi_min: i32,
    pub rssi_max: i32,
    pub samples: u32,
    pub tx_power: Option<i32>,
    pub distance_m: f64,
    pub zone: ProximityZone,
    /// Visual spread angle in radians (single antenna has no direction finding)
    pub angle_rad: f64,
    /// Normalized radius `0.0..=1.0` on the radar
    pub radius_norm: f64,
    pub random: bool,
    pub connectable: bool,
    /// True for the currently connected audio device synthesized from the live link
    pub connected_audio: bool,
    pub stale_scans: u32,
}

impl RadarDevice {
    /// Cartesian `(x, y)` in normalized radar coordinates `[-1.0, 1.0]`
    pub fn xy(&self) -> (f64, f64) {
        (self.radius_norm * self.angle_rad.cos(), self.radius_norm * self.angle_rad.sin())
    }
}

/// Count of devices per proximity zone
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RadarZoneCounts {
    pub immediate: usize,
    pub near: usize,
    pub medium: usize,
    pub far: usize,
}

impl RadarZoneCounts {
    pub fn total(self) -> usize {
        self.immediate + self.near + self.medium + self.far
    }
}

/// Temporal EMA tracker for Bluetooth devices around the adapter
#[derive(Debug, Clone, Default)]
pub struct RadarTracker {
    devices: Vec<RadarDevice>,
    pub scans_completed: u32,
}

impl RadarTracker {
    pub fn devices(&self) -> &[RadarDevice] {
        &self.devices
    }

    pub fn clear(&mut self) {
        self.devices.clear();
        self.scans_completed = 0;
    }

    /// Merges a fresh `diag.bt_survey` scan with EMA smoothing and ages out stale entries.
    pub fn ingest(&mut self, found: &[NearbyBtDevice]) {
        self.scans_completed = self.scans_completed.saturating_add(1);
        for d in &mut self.devices {
            d.stale_scans = d.stale_scans.saturating_add(1);
        }

        for item in found {
            let vendor = item.company_id.and_then(company_name);
            let category_key = appearance_category_key(item.appearance);
            if let Some(existing) = self.devices.iter_mut().find(|d| d.address == item.address) {
                existing.rssi_ema =
                    TRACKER_EMA_ALPHA * f64::from(item.rssi) + (1.0 - TRACKER_EMA_ALPHA) * existing.rssi_ema;
                existing.rssi_min = existing.rssi_min.min(item.rssi_min);
                existing.rssi_max = existing.rssi_max.max(item.rssi_max);
                existing.samples = existing.samples.saturating_add(item.samples.max(1));
                if !item.name.is_empty() {
                    existing.name = item.name.clone();
                }
                if item.tx_power.is_some() {
                    existing.tx_power = item.tx_power;
                }
                if vendor.is_some() {
                    existing.vendor = vendor;
                }
                if item.appearance != 0 {
                    existing.category_key = category_key;
                }
                existing.connectable = item.connectable;
                existing.distance_m = estimate_distance_m(existing.rssi_ema, existing.tx_power);
                existing.zone = zone_of(existing.distance_m);
                existing.radius_norm = radar_radius_norm(existing.distance_m);
                existing.stale_scans = 0;
            } else {
                let rssi_ema = f64::from(item.rssi);
                let distance_m = estimate_distance_m(rssi_ema, item.tx_power);
                self.devices.push(RadarDevice {
                    address: item.address.clone(),
                    name: item.name.clone(),
                    vendor,
                    category_key,
                    rssi_ema,
                    rssi_min: item.rssi_min,
                    rssi_max: item.rssi_max,
                    samples: item.samples.max(1),
                    tx_power: item.tx_power,
                    distance_m,
                    zone: zone_of(distance_m),
                    angle_rad: address_angle(&item.address),
                    radius_norm: radar_radius_norm(distance_m),
                    random: item.random,
                    connectable: item.connectable,
                    connected_audio: false,
                    stale_scans: 0,
                });
            }
        }

        self.devices.retain(|d| d.stale_scans <= MAX_STALE_SCANS);
        self.devices.sort_by(|a, b| b.rssi_ema.total_cmp(&a.rssi_ema).then(a.address.cmp(&b.address)));
        self.spread_angles();
    }

    /// Gently separates devices whose blips would otherwise overlap on the radar
    fn spread_angles(&mut self) {
        for _ in 0..4 {
            let coords: Vec<(f64, f64)> = self.devices.iter().map(RadarDevice::xy).collect();
            for i in 0..self.devices.len() {
                for j in (i + 1)..self.devices.len() {
                    let dx = coords[i].0 - coords[j].0;
                    let dy = coords[i].1 - coords[j].1;
                    let dist = dx.hypot(dy);
                    if dist < 0.11 {
                        let push = 0.14;
                        self.devices[i].angle_rad = (self.devices[i].angle_rad - push).rem_euclid(TAU);
                        self.devices[j].angle_rad = (self.devices[j].angle_rad + push).rem_euclid(TAU);
                    }
                }
            }
        }
    }

    /// Devices grouped by proximity zone
    pub fn zone_counts(&self) -> RadarZoneCounts {
        let mut c = RadarZoneCounts::default();
        for d in &self.devices {
            match d.zone {
                ProximityZone::Immediate => c.immediate += 1,
                ProximityZone::Near => c.near += 1,
                ProximityZone::Medium => c.medium += 1,
                ProximityZone::Far => c.far += 1,
            }
        }
        c
    }

    /// Computes a `RADAR_GRID x RADAR_GRID` thermal intensity grid (`0.0..=1.0`)
    /// over `[-1, 1] x [-1, 1]` centered on the adapter, weighting each detected
    /// device by its normalized signal power so dense/strong clusters glow warmly.
    pub fn thermal_grid(&self) -> Vec<f32> {
        let mut grid = vec![0.0f32; RADAR_GRID * RADAR_GRID];
        if self.devices.is_empty() {
            return grid;
        }
        let emitters: Vec<(f64, f64, f64)> = self
            .devices
            .iter()
            .map(|d| {
                let (x, y) = d.xy();
                // Stronger signals (-40 dBm -> 1.0, -95 dBm -> 0.15) contribute more heat
                let power = ((d.rssi_ema + 95.0) / 55.0).clamp(0.15, 1.0);
                let freshness = 1.0 - (f64::from(d.stale_scans) * 0.22);
                (x, y, power * freshness)
            })
            .collect();

        let sigma2 = 0.045f64;
        let mut max_val = 0.0f64;
        let mut raw = vec![0.0f64; RADAR_GRID * RADAR_GRID];
        for row in 0..RADAR_GRID {
            let cy = -1.0 + (row as f64 + 0.5) * (2.0 / RADAR_GRID as f64);
            for col in 0..RADAR_GRID {
                let cx = -1.0 + (col as f64 + 0.5) * (2.0 / RADAR_GRID as f64);
                if cx * cx + cy * cy > 1.02 {
                    continue;
                }
                let mut sum = 0.0f64;
                for &(ex, ey, w) in &emitters {
                    let d2 = (cx - ex) * (cx - ex) + (cy - ey) * (cy - ey);
                    sum += w * (-d2 / (2.0 * sigma2)).exp();
                }
                raw[row * RADAR_GRID + col] = sum;
                if sum > max_val {
                    max_val = sum;
                }
            }
        }
        let norm = max_val.max(1.0);
        for (dst, src) in grid.iter_mut().zip(raw) {
            *dst = (src / norm).clamp(0.0, 1.0) as f32;
        }
        grid
    }
}

// ======================================================================
// Room Signal Coverage Heat Map (Walk-Test Floor Plan Mapping)
// ======================================================================

pub const ROOM_GRID_W: usize = 32;
pub const ROOM_GRID_H: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomPreset {
    Small,
    Medium,
    Large,
}

impl RoomPreset {
    pub fn dimensions_m(self) -> (f64, f64) {
        match self {
            RoomPreset::Small => (4.0, 4.0),
            RoomPreset::Medium => (6.0, 5.0),
            RoomPreset::Large => (10.0, 8.0),
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            RoomPreset::Small => "ui.heatmap.room_small",
            RoomPreset::Medium => "ui.heatmap.room_medium",
            RoomPreset::Large => "ui.heatmap.room_large",
        }
    }
}

/// Normalizes a BR/EDR `HCI_Read_RSSI` value (dB relative to Golden Receive
/// Power Range: 0 = optimal, -35 = severe loss) to `0.0..=1.0`.
pub fn signal_score_from_br_rssi(rssi: i8) -> f32 {
    ((f32::from(rssi) + 35.0) / 35.0).clamp(0.0, 1.0)
}

/// Normalizes an absolute dBm RSSI reading (-95 dBm weak .. -45 dBm strong) to `0.0..=1.0`.
pub fn signal_score_from_dbm(dbm: i32) -> f32 {
    ((dbm as f32 + 95.0) / 50.0).clamp(0.0, 1.0)
}

/// One walk-test measurement point recorded on the room floor plan
#[derive(Debug, Clone, PartialEq)]
pub struct RoomSample {
    /// Normalized room coordinates `0.0..=1.0`
    pub x: f64,
    pub y: f64,
    /// Normalized signal quality `0.0` (dead zone) .. `1.0` (strong optimal)
    pub signal_score: f32,
    /// Human-readable RSSI label captured at this point (e.g. "-6 dB" or "-62 dBm")
    pub rssi_label: String,
    pub link_quality: Option<u8>,
}

/// Interpolated coverage statistics over measured areas of the room
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RoomCoverageStats {
    pub sample_count: usize,
    /// Share of covered room cells with strong Hi-Fi signal (>= 0.65)
    pub strong_pct: u8,
    /// Share with moderate margin (0.35..0.65)
    pub fair_pct: u8,
    /// Share with weak / dead-zone risk (< 0.35)
    pub weak_pct: u8,
}

/// Interactive walk-test room coverage heat map state
#[derive(Debug, Clone)]
pub struct RoomHeatMap {
    pub preset: RoomPreset,
    /// PC / Bluetooth adapter position in normalized room coordinates `0.0..=1.0`
    pub adapter_pos: (f64, f64),
    pub samples: Vec<RoomSample>,
}

impl Default for RoomHeatMap {
    fn default() -> Self {
        RoomHeatMap { preset: RoomPreset::Medium, adapter_pos: (0.5, 0.12), samples: Vec::new() }
    }
}

impl RoomHeatMap {
    pub fn dimensions_m(&self) -> (f64, f64) {
        self.preset.dimensions_m()
    }

    pub fn set_adapter_pos(&mut self, x: f64, y: f64) {
        self.adapter_pos = (x.clamp(0.04, 0.96), y.clamp(0.04, 0.96));
    }

    pub fn add_sample(&mut self, sample: RoomSample) {
        let mut s = sample;
        s.x = s.x.clamp(0.02, 0.98);
        s.y = s.y.clamp(0.02, 0.98);
        s.signal_score = s.signal_score.clamp(0.0, 1.0);
        self.samples.push(s);
    }

    pub fn undo(&mut self) {
        self.samples.pop();
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    /// Evaluates a `ROOM_GRID_W x ROOM_GRID_H` 2D spatial signal heat grid using
    /// Inverse Distance Weighting (p = 2.2) with Gaussian influence radius so
    /// unmeasured corners stay transparent rather than misleading.
    /// Each cell returns `Option<(signal_score, confidence_alpha)>`.
    pub fn compute_grid(&self) -> (Vec<Option<(f32, f32)>>, RoomCoverageStats) {
        let total_cells = ROOM_GRID_W * ROOM_GRID_H;
        let mut cells = vec![None; total_cells];
        if self.samples.is_empty() {
            return (cells, RoomCoverageStats::default());
        }

        let influence_sigma2 = 0.085f64;
        let mut covered = 0usize;
        let (mut strong, mut fair, mut weak) = (0usize, 0usize, 0usize);

        for row in 0..ROOM_GRID_H {
            let gy = (row as f64 + 0.5) / ROOM_GRID_H as f64;
            for col in 0..ROOM_GRID_W {
                let gx = (col as f64 + 0.5) / ROOM_GRID_W as f64;
                let mut num = 0.0f64;
                let mut den = 0.0f64;
                let mut min_d2 = f64::INFINITY;
                for s in &self.samples {
                    let dx = gx - s.x;
                    let dy = gy - s.y;
                    let d2 = dx * dx + dy * dy;
                    if d2 < min_d2 {
                        min_d2 = d2;
                    }
                    let w = 1.0 / (d2.powf(1.1) + 0.0015);
                    num += w * f64::from(s.signal_score);
                    den += w;
                }
                let confidence = (-min_d2 / (2.0 * influence_sigma2)).exp();
                if confidence < 0.08 || den <= 0.0 {
                    continue;
                }
                let score = (num / den).clamp(0.0, 1.0) as f32;
                let alpha = (confidence as f32).clamp(0.15, 0.85);
                cells[row * ROOM_GRID_W + col] = Some((score, alpha));
                covered += 1;
                if score >= 0.65 {
                    strong += 1;
                } else if score >= 0.35 {
                    fair += 1;
                } else {
                    weak += 1;
                }
            }
        }

        let pct = |n: usize| (n * 100 + covered / 2).checked_div(covered).unwrap_or(0) as u8;
        let stats = RoomCoverageStats {
            sample_count: self.samples.len(),
            strong_pct: pct(strong),
            fair_pct: pct(fair),
            weak_pct: pct(weak),
        };
        (cells, stats)
    }

    /// Exports the walk-test survey points as CSV
    pub fn export_csv(&self) -> String {
        let (w, h) = self.dimensions_m();
        let mut lines = vec![
            format!("# BlueCaster Room Signal Coverage Heat Map ({w:.1}m x {h:.1}m)"),
            format!("# Adapter Position: ({:.2}m, {:.2}m)", self.adapter_pos.0 * w, self.adapter_pos.1 * h),
            "point,x_m,y_m,signal_pct,rssi,link_quality".to_owned(),
        ];
        for (i, s) in self.samples.iter().enumerate() {
            let lq = s.link_quality.map_or(String::new(), |v| v.to_string());
            lines.push(format!(
                "{},{:.2},{:.2},{:.0},{},{}",
                i + 1,
                s.x * w,
                s.y * h,
                s.signal_score * 100.0,
                s.rssi_label,
                lq
            ));
        }
        lines.join("\r\n") + "\r\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(address: &str, name: &str, rssi: i32, tx_power: Option<i32>, company_id: Option<u32>) -> NearbyBtDevice {
        NearbyBtDevice {
            address: address.into(),
            name: name.into(),
            rssi,
            rssi_min: rssi - 2,
            rssi_max: rssi + 2,
            samples: 3,
            tx_power,
            company_id,
            appearance: 0x0942,
            random: false,
            connectable: true,
        }
    }

    #[test]
    fn path_loss_distance_and_zones_behave_monotonically() {
        let close = estimate_distance_m(-48.0, None);
        let mid = estimate_distance_m(-68.0, None);
        let far = estimate_distance_m(-86.0, None);
        assert!(close < mid && mid < far);
        assert_eq!(zone_of(close), ProximityZone::Immediate);
        assert_eq!(zone_of(mid), ProximityZone::Near);
        assert_eq!(zone_of(far), ProximityZone::Far);
        // Stronger advertised TX power increases estimated distance for the same RSSI
        assert!(estimate_distance_m(-70.0, Some(8)) > estimate_distance_m(-70.0, Some(-4)));
    }

    #[test]
    fn tracker_smooths_rssi_spreads_angles_and_builds_thermal_grid() {
        let mut t = RadarTracker::default();
        t.ingest(&[
            dev("AA:BB:CC:DD:EE:01", "Sony WH-1000XM5", -52, Some(0), Some(0x012D)),
            dev("AA:BB:CC:DD:EE:02", "iPhone", -74, None, Some(0x004C)),
        ]);
        assert_eq!(t.devices().len(), 2);
        assert_eq!(t.devices()[0].vendor, Some("Sony"));
        assert_eq!(t.devices()[0].category_key, "ui.heatmap.cat_audio");
        assert_eq!(t.zone_counts().total(), 2);
        let grid = t.thermal_grid();
        assert_eq!(grid.len(), RADAR_GRID * RADAR_GRID);
        assert!(grid.iter().any(|&v| v > 0.5));

        // Second scan smooths RSSI via EMA
        t.ingest(&[dev("AA:BB:CC:DD:EE:01", "Sony WH-1000XM5", -62, Some(0), Some(0x012D))]);
        let sony = t.devices().iter().find(|d| d.address == "AA:BB:CC:DD:EE:01").unwrap();
        assert!(sony.rssi_ema < -52.0 && sony.rssi_ema > -62.0);
        // Missed device ages by 1 scan and expires after MAX_STALE_SCANS
        for _ in 0..=MAX_STALE_SCANS {
            t.ingest(&[dev("AA:BB:CC:DD:EE:01", "Sony WH-1000XM5", -58, Some(0), Some(0x012D))]);
        }
        assert_eq!(t.devices().len(), 1);
    }

    #[test]
    fn room_heatmap_interpolates_idw_grid_and_exports_csv() {
        let mut room = RoomHeatMap::default();
        room.add_sample(RoomSample {
            x: 0.2,
            y: 0.2,
            signal_score: signal_score_from_br_rssi(0),
            rssi_label: "0 dB".into(),
            link_quality: Some(255),
        });
        room.add_sample(RoomSample {
            x: 0.8,
            y: 0.8,
            signal_score: signal_score_from_br_rssi(-32),
            rssi_label: "-32 dB".into(),
            link_quality: Some(180),
        });
        let (grid, stats) = room.compute_grid();
        assert_eq!(grid.len(), ROOM_GRID_W * ROOM_GRID_H);
        assert_eq!(stats.sample_count, 2);
        assert!(stats.strong_pct > 0 && stats.weak_pct > 0);
        // Cell near strong sample has higher score than cell near weak sample
        let strong_cell = grid[4 * ROOM_GRID_W + 6].unwrap().0;
        let weak_cell = grid[19 * ROOM_GRID_W + 25].unwrap().0;
        assert!(strong_cell > 0.75 && weak_cell < 0.35);

        let csv = room.export_csv();
        assert!(csv.contains("point,x_m,y_m,signal_pct,rssi,link_quality"));
        assert!(csv.contains("0 dB,255"));
    }
}
