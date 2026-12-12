//! A plain LE scan for Adapter > Share with Windows (experimental): every
//! advertiser heard, with its name and appearance, whether LE Audio runs or
//! not ([`crate::BtHost::le_survey`]).

use btstack_sys::events::AdvReport;

/// AD types read here
const AD_NAME_SHORT: u8 = 0x08;
const AD_NAME_COMPLETE: u8 = 0x09;
const AD_TX_POWER: u8 = 0x0A;
const AD_APPEARANCE: u8 = 0x19;
const AD_MANUFACTURER_DATA: u8 = 0xFF;
/// Advertisers kept at most: a busy place has hundreds
const MAX_FOUND: usize = 128;
/// Smoothing factor for EMA-filtered RSSI across repeated advertisements
const RSSI_EMA_ALPHA: f32 = 0.4;

/// An LE advertiser heard
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NearbyLe {
    pub addr: [u8; 6],
    /// A random address (else public)
    pub random: bool,
    pub name: String,
    /// dBm (EMA-smoothed across reports heard during the scan)
    pub rssi: i8,
    /// Weakest and strongest raw RSSI readings observed during this scan (dBm)
    pub rssi_min: i8,
    pub rssi_max: i8,
    /// Number of advertising packets heard during this scan
    pub samples: u32,
    /// Advertised TX power level (AD type 0x0A, dBm), if present
    pub tx_power: Option<i8>,
    /// Bluetooth SIG company identifier from Manufacturer Specific Data (0xFF)
    pub company_id: Option<u16>,
    pub appearance: u16,
    pub connectable: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Survey {
    pub found: Vec<(NearbyLe, f32)>,
}

impl Survey {
    pub(crate) fn on_report(&mut self, r: &AdvReport<'_>) {
        // 0x02 / 0x03: an identity the controller resolved
        let random = r.addr_type & 0x01 != 0;
        let i = match self.found.iter().position(|(e, _)| e.addr == r.addr && e.random == random) {
            Some(i) => i,
            None if self.found.len() < MAX_FOUND => {
                self.found.push((
                    NearbyLe {
                        addr: r.addr,
                        random,
                        rssi: r.rssi,
                        rssi_min: r.rssi,
                        rssi_max: r.rssi,
                        samples: 0,
                        ..NearbyLe::default()
                    },
                    f32::from(r.rssi),
                ));
                self.found.len() - 1
            }
            None => return,
        };
        let (e, ema) = &mut self.found[i];
        if e.samples == 0 {
            *ema = f32::from(r.rssi);
            e.rssi_min = r.rssi;
            e.rssi_max = r.rssi;
        } else {
            *ema = RSSI_EMA_ALPHA * f32::from(r.rssi) + (1.0 - RSSI_EMA_ALPHA) * *ema;
            e.rssi_min = e.rssi_min.min(r.rssi);
            e.rssi_max = e.rssi_max.max(r.rssi);
        }
        e.samples = e.samples.saturating_add(1);
        e.rssi = ema.round().clamp(f32::from(i8::MIN), f32::from(i8::MAX)) as i8;
        // A scan response says nothing about connectability
        let (scan_rsp, connectable) = if r.extended {
            (r.event_type & 0x08 != 0, r.event_type & 0x01 != 0)
        } else {
            (r.event_type == 4, r.event_type == 0 || r.event_type == 1)
        };
        if !scan_rsp {
            e.connectable = connectable;
        }
        read_ad(e, r.data);
    }

    /// Strongest first
    pub(crate) fn take(&mut self) -> Vec<NearbyLe> {
        let mut found: Vec<NearbyLe> = std::mem::take(&mut self.found).into_iter().map(|(e, _)| e).collect();
        found.sort_by_key(|e| std::cmp::Reverse(e.rssi));
        found
    }
}

fn read_ad(e: &mut NearbyLe, data: &[u8]) {
    let mut i = 0usize;
    while i < data.len() {
        let len = data[i] as usize;
        if len == 0 {
            i += 1;
            continue;
        }
        let Some(item) = data.get(i + 1..i + 1 + len) else { break };
        i += 1 + len;
        let (ty, v) = (item[0], &item[1..]);
        match ty {
            AD_NAME_COMPLETE => e.name = String::from_utf8_lossy(v).trim().to_owned(),
            AD_NAME_SHORT if e.name.is_empty() => e.name = String::from_utf8_lossy(v).trim().to_owned(),
            AD_TX_POWER if !v.is_empty() => e.tx_power = Some(v[0] as i8),
            AD_APPEARANCE if v.len() >= 2 => e.appearance = u16::from_le_bytes([v[0], v[1]]),
            AD_MANUFACTURER_DATA if v.len() >= 2 && e.company_id.is_none() => {
                e.company_id = Some(u16::from_le_bytes([v[0], v[1]]));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(addr_type: u8, rssi: i8, event_type: u16, data: &[u8]) -> AdvReport<'_> {
        AdvReport {
            event_type,
            addr_type,
            addr: [1, 2, 3, 4, 5, 6],
            rssi,
            data,
            extended: false,
            primary_phy: 0,
            secondary_phy: 0,
        }
    }

    #[test]
    fn names_appearance_tx_power_vendor_and_order() {
        let mut s = Survey::default();
        // ADV_IND: flags, appearance 0x03C4 (gamepad), TX power +4 dBm, Apple company ID (0x004C)
        s.on_report(&report(
            0,
            -70,
            0,
            &[2, 0x01, 0x06, 3, 0x19, 0xC4, 0x03, 2, 0x0A, 0x04, 4, 0xFF, 0x4C, 0x00, 0x01],
        ));
        // Its scan response carries the name and a stronger RSSI (-60)
        let name = [16, 0x09, b'X', b'b', b'o', b'x', b' ', b'W', b'i', b'r', b'e', b'l', b'e', b's', b's', b' ', b'C'];
        s.on_report(&report(0, -60, 4, &name));
        let other = AdvReport { addr: [9; 6], ..report(1, -40, 3, &[]) };
        s.on_report(&other);
        let found = s.take();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].addr, [9; 6]);
        assert!(found[0].random && !found[0].connectable);
        assert_eq!(found[0].samples, 1);
        assert_eq!(found[1].name, "Xbox Wireless C");
        // EMA of -70 then -60 with alpha=0.4 -> -66
        assert_eq!(found[1].rssi, -66);
        assert_eq!((found[1].rssi_min, found[1].rssi_max, found[1].samples), (-70, -60, 2));
        assert_eq!(found[1].tx_power, Some(4));
        assert_eq!(found[1].company_id, Some(0x004C));
        assert_eq!((found[1].appearance, found[1].connectable), (0x03C4, true));
    }

    #[test]
    fn a_broken_ad_structure_ends_the_parse() {
        let mut e = NearbyLe::default();
        read_ad(&mut e, &[5, 0x09, b'a']);
        assert!(e.name.is_empty());
    }
}
