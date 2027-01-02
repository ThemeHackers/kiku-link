//! What headphones are for, and what the client says it is for: the Telephony
//! and Media Audio Service (TMAP 1.0, 4) and the Gaming Audio Service (GMAP
//! 1.0, 4).

use std::time::{Duration, Instant};

use bluecaster_emu_host::client::{Gatt, GattError};
use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::runtime::{Application, Runtime};

const TELEPHONY_AND_MEDIA: u16 = 0x1855;
const TMAP_ROLE: u16 = 0x2B51;
const GAMING: u16 = 0x1858;
const GMAP_ROLE: u16 = 0x2C00;
const GATEWAY_FEATURES: u16 = 0x2C01;
const TERMINAL_FEATURES: u16 = 0x2C02;

/// The bits of the two roles, the lowest first
const TMAP_NAMES: [&str; 6] = ["CG", "CT", "UMS", "UMR", "BMS", "BMR"];
const GMAP_NAMES: [&str; 4] = ["UGG", "UGT", "BGS", "BGR"];
/// "Unicast Media Receiver": it plays what a unicast client sends
pub const PLAYS_MEDIA: u16 = 1 << 3;
/// "Unicast Game Terminal"
const TERMINAL: u8 = 1 << 1;
/// "Unicast Game Gateway"
const GATEWAY: u32 = 1;

const TIMEOUT: Duration = Duration::from_secs(20);

/// The role in games, and what a game terminal can do
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gaming {
    pub role: u8,
    pub features: u8,
}

fn told(uuid: u16, value: Vec<u8>) -> Characteristic {
    Characteristic { uuid, properties: property::READ, protected: true, value, descriptors: Vec::new() }
}

/// The services that say so
pub fn services(tmap: u16, gaming: Option<Gaming>) -> Vec<Service> {
    let role = told(TMAP_ROLE, tmap.to_le_bytes().into());
    let mut services = vec![Service { uuid: TELEPHONY_AND_MEDIA, characteristics: vec![role] }];
    if let Some(Gaming { role, features }) = gaming {
        let mut characteristics = vec![told(GMAP_ROLE, vec![role])];
        // Each role has features of its own
        if role & TERMINAL != 0 {
            characteristics.push(told(TERMINAL_FEATURES, vec![features]));
        }
        services.push(Service { uuid: GAMING, characteristics });
    }
    services
}

fn names(value: u32, table: &[&str]) -> String {
    let set: Vec<&str> = table.iter().enumerate().filter(|(i, _)| value >> i & 1 != 0).map(|(_, n)| *n).collect();
    if set.is_empty() { "none".into() } else { set.join("+") }
}

/// Reads what the client is for: one line for each of the two
pub fn read<A: Application>(runtime: &Runtime<A>, link: u16) -> Result<Vec<String>, GattError> {
    let gatt = Gatt { runtime, link, deadline: Instant::now() + TIMEOUT };
    let mut lines = Vec::new();
    for (service, role, name, table, digits) in [
        (TELEPHONY_AND_MEDIA, TMAP_ROLE, "TMAP Role", &TMAP_NAMES[..], 4),
        (GAMING, GMAP_ROLE, "GMAP Role", &GMAP_NAMES[..], 2),
    ] {
        let Some(range) = gatt.find_service(service)? else {
            lines.push(format!("peer has no {name}"));
            continue;
        };
        let found = gatt.characteristics(range)?;
        let value = |uuid: u16| -> Result<Option<u32>, GattError> {
            let Some(c) = found.iter().find(|c| c.uuid == Some(uuid)) else { return Ok(None) };
            Ok(Some(gatt.read(c.handle)?.iter().rev().fold(0, |n, b| n << 8 | u32::from(*b))))
        };
        let Some(bits) = value(role)? else {
            lines.push(format!("peer {name} missing"));
            continue;
        };
        let mut line = format!("peer {name} 0x{bits:0digits$x} ({})", names(bits, table));
        if role == GMAP_ROLE && bits & GATEWAY != 0 {
            match value(GATEWAY_FEATURES)? {
                Some(features) => line.push_str(&format!(", UGG Features 0x{features:02x}")),
                None => line.push_str(", no UGG Features"),
            }
        }
        lines.push(line);
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_have_names() {
        assert_eq!(names(5, &TMAP_NAMES), "CG+UMS");
        assert_eq!(names(PLAYS_MEDIA.into(), &TMAP_NAMES), "UMR");
        assert_eq!(names(0, &GMAP_NAMES), "none");
    }

    #[test]
    fn only_a_game_terminal_has_its_features() {
        assert_eq!(services(PLAYS_MEDIA, None).len(), 1);
        let count = |role| services(PLAYS_MEDIA, Some(Gaming { role, features: 0x3C }))[1].characteristics.len();
        assert_eq!((count(TERMINAL), count(1 << 3)), (2, 1));
    }
}
