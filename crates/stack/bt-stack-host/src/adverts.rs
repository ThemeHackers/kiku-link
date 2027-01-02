//! What LE devices advertise: the list of a scan, and which of them stands
//! for a device looked for. The rules are bt-host's, learnt from users'
//! devices; the issue numbers say which.

use bt_api::asha::UUID_SERVICE_ASHA;
use bt_api::tuning::le_side_names;
use bt_api::{HearingAidAdvert, LeAddr, LeAdvertType, LeScanResult, NearbyLe};
use bt_stack::AdvReport;
use le_audio::defs::{UUID_SERVICE_ASCS, UUID_SERVICE_CAS, UUID_SERVICE_GMAS, UUID_SERVICE_PACS, UUID_SERVICE_TMAS};

/// AD types
const UUID16_SOME: u8 = 0x02;
const UUID16_ALL: u8 = 0x03;
const NAME_SHORT: u8 = 0x08;
const NAME: u8 = 0x09;
const SERVICE_DATA: u8 = 0x16;
const APPEARANCE: u8 = 0x19;
/// Resolvable Set Identifier: one of a coordinated set
const RSI: u8 = 0x2E;

/// Categories of appearance: audio sink, wearable audio device
const AUDIO: [u16; 2] = [0x021, 0x025];
/// Advertisers kept at most: a busy place has hundreds
const MAX_SURVEYED: usize = 128;
const MAX_LISTED: usize = 1024;
/// Parts of extended data joined at most
const MAX_DATA: usize = 1650;

/// The AD structures of a report; a broken one ends them
fn structures(mut data: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        // Length 0 fills up what is left
        while let [0, rest @ ..] = data {
            data = rest;
        }
        let (&len, rest) = data.split_first()?;
        let (item, rest) = rest.split_at_checked(len.into())?;
        data = rest;
        item.split_first().map(|(&kind, value)| (kind, value))
    })
}

fn u16_at(v: &[u8], at: usize) -> Option<u16> {
    v.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

pub fn address(r: &AdvReport) -> LeAddr {
    LeAddr { addr: r.addr.addr.0, addr_type: r.addr.random.into() }
}

/// Every advertiser heard, by name and appearance only
pub fn survey(found: &mut Vec<NearbyLe>, r: &AdvReport) {
    let (addr, random) = (r.addr.addr.0, r.addr.random);
    let i = match found.iter().position(|e| e.addr == addr && e.random == random) {
        Some(i) => i,
        None if found.len() < MAX_SURVEYED => {
            found.push(NearbyLe { addr, random, ..NearbyLe::default() });
            found.len() - 1
        }
        None => return,
    };
    let e = &mut found[i];
    e.rssi = r.rssi;
    // A scan response says nothing of it
    if !r.scan_response {
        e.connectable = r.connectable;
    }
    for (kind, v) in structures(&r.data) {
        match kind {
            NAME => e.name = String::from_utf8_lossy(v).trim().to_owned(),
            NAME_SHORT if e.name.is_empty() => e.name = String::from_utf8_lossy(v).trim().to_owned(),
            APPEARANCE => e.appearance = u16_at(v, 0).unwrap_or(e.appearance),
            _ => {}
        }
    }
}

/// Takes a report into the list. The entry's place, if it was not there or
/// not known for LE Audio before and is now.
pub fn list(
    found: &mut Vec<LeScanResult>,
    r: &AdvReport,
    resolve: impl Fn(&LeAddr) -> Option<LeAddr>,
) -> Option<usize> {
    let addr = address(r);
    let i = match found.iter().position(|e| e.addr == addr) {
        Some(i) => i,
        None if found.len() < MAX_LISTED => {
            found.push(LeScanResult { addr, connectable: true, ..LeScanResult::default() });
            found.len() - 1
        }
        None => return None,
    };
    let e = &mut found[i];
    if e.identity.is_none() {
        e.identity = resolve(&addr);
    }
    e.rssi = r.rssi;
    take_data(e, r);
    let known = e.le_audio;
    let (adv, rsp) = (std::mem::take(&mut e.adv), std::mem::take(&mut e.scan_rsp));
    parse(e, &adv);
    parse(e, &rsp);
    (e.adv, e.scan_rsp) = (adv, rsp);
    (e.le_audio && !known).then_some(i)
}

/// Extended data may come in several reports, cut anywhere: they are joined
fn take_data(e: &mut LeScanResult, r: &AdvReport) {
    let (data, more) = if r.scan_response { (&mut e.scan_rsp, &mut e.rsp_more) } else { (&mut e.adv, &mut e.adv_more) };
    let continued = std::mem::replace(more, r.more);
    if !continued || data.len() + r.data.len() > MAX_DATA {
        data.clear();
    }
    data.extend_from_slice(&r.data);
    if !r.scan_response && !continued {
        e.connectable = r.connectable;
        e.advert = Some(LeAdvertType {
            extended: r.extended,
            event_type: r.event_type,
            primary_phy: r.primary_phy,
            secondary_phy: r.secondary_phy,
        });
    }
}

/// The ASHA service data: version, capabilities, the first four bytes of
/// the HiSyncId
fn hearing_aid(data: &[u8]) -> Option<HearingAidAdvert> {
    let [_version, caps, set @ ..] = data else { return None };
    Some(HearingAidAdvert { right: caps & 0x01 != 0, binaural: caps & 0x02 != 0, set: *set.first_chunk()? })
}

fn has_audio_service(e: &LeScanResult) -> bool {
    let audio = [UUID_SERVICE_ASCS, UUID_SERVICE_PACS, UUID_SERVICE_TMAS, UUID_SERVICE_GMAS];
    e.uuids16.iter().any(|u| audio.contains(u))
}

fn parse(e: &mut LeScanResult, data: &[u8]) {
    let add = |e: &mut LeScanResult, u: u16| {
        if !e.uuids16.contains(&u) {
            e.uuids16.push(u);
        }
    };
    for (kind, v) in structures(data) {
        match kind {
            NAME => e.name = String::from_utf8_lossy(v).into_owned(),
            NAME_SHORT if e.name.is_empty() => e.name = String::from_utf8_lossy(v).into_owned(),
            APPEARANCE => e.appearance = u16_at(v, 0).unwrap_or(e.appearance),
            UUID16_SOME | UUID16_ALL => v.as_chunks::<2>().0.iter().for_each(|u| add(e, u16::from_le_bytes(*u))),
            SERVICE_DATA => {
                let Some(service) = u16_at(v, 0) else { continue };
                add(e, service);
                // Announcement type 1: targeted, the device wants a link
                let targeted = v.get(2) == Some(&1);
                if service == UUID_SERVICE_ASHA {
                    e.hearing_aid = hearing_aid(&v[2..]).or(e.hearing_aid);
                }
                match (service, u16_at(v, 3)) {
                    (UUID_SERVICE_ASCS, Some(contexts)) => (e.targeted, e.ascs_sink_contexts) = (targeted, contexts),
                    (UUID_SERVICE_CAS, _) => e.targeted |= targeted,
                    _ => {}
                }
            }
            RSI => e.rsi = v.first_chunk().copied().or(e.rsi),
            _ => {}
        }
    }
    // CAS alone without a name: another advertising set of a device listed
    // under its own address (issue #86), nothing to connect to
    let named_cas = e.uuids16.contains(&UUID_SERVICE_CAS) && !e.name.trim().is_empty();
    let audio = has_audio_service(e) || named_cas;
    if audio || e.rsi.is_some() {
        e.appearance_only = false;
    }
    if audio {
        e.le_audio = true;
    } else if !e.le_audio && e.connectable && AUDIO.contains(&(e.appearance >> 6)) {
        // It looks like headphones: listed, connecting tells
        e.le_audio = true;
        e.appearance_only = e.rsi.is_none();
        if e.note.is_empty() {
            e.note = "audio appearance, LE Audio not advertised".into();
        }
    }
    // Developer mode: a name that tells the LE side of a dual-mode device,
    // which may advertise nothing else. No proof, so not for everyone.
    if !e.le_audio && e.connectable && le_side_names() && le_side_name(&e.name) {
        e.le_audio = true;
        e.appearance_only = e.rsi.is_none();
        if e.note.is_empty() {
            e.note = "LE side by its name, LE Audio not advertised".into();
        }
    }
}

/// A name that ends in "-LE", " LE", "_LE" or "-LEA" (any case)
fn le_side_name(name: &str) -> bool {
    let n = name.trim().to_ascii_uppercase();
    ["-LE", " LE", "_LE", "-LEA", " LEA", "_LEA"].iter().any(|s| n.len() > s.len() && n.ends_with(s))
}

/// Of several advertisers of one device: its LE Audio services advertised,
/// then a name. Some also advertise from a nameless address whose services
/// are its app's only.
fn rank(e: &LeScanResult) -> u8 {
    if has_audio_service(e) { 2 } else { u8::from(!e.name.trim().is_empty()) }
}

/// The best connectable advertiser of `want`: this address, or one that
/// resolves to it or to the same identity (`want_identity`)
pub fn find(
    found: &[LeScanResult],
    want: &[u8; 6],
    want_identity: Option<LeAddr>,
    avoid: &[[u8; 6]],
) -> Option<LeScanResult> {
    let is = |e: &&LeScanResult| {
        let id = e.identity.map(|i| i.addr);
        e.addr.addr == *want || id == Some(*want) || (id.is_some() && id == want_identity.map(|i| i.addr))
    };
    let usable = |e: &&LeScanResult| e.connectable && !avoid.contains(&e.addr.addr);
    let told = |e: &&LeScanResult| !e.name.is_empty() || !e.scan_rsp.is_empty() || e.le_audio;
    found.iter().filter(is).filter(usable).filter(told).max_by_key(|e| rank(e)).cloned()
}

/// A connectable hearing aid that advertises this, whatever its address
pub fn find_hearing_aid(found: &[LeScanResult], advert: HearingAidAdvert) -> Option<LeScanResult> {
    found.iter().find(|e| e.connectable && e.hearing_aid == Some(advert)).cloned()
}

#[cfg(test)]
mod tests {
    use bt_stack::BdAddr;

    use super::*;

    fn report(n: u8, data: &[u8]) -> AdvReport {
        AdvReport {
            addr: bt_stack::LeAddr { random: true, addr: BdAddr([0x40, 0, 0, 0, 0, n]) },
            connectable: true,
            scan_response: false,
            more: false,
            extended: false,
            event_type: 0,
            primary_phy: 0,
            secondary_phy: 0,
            rssi: -60,
            data: data.to_vec(),
        }
    }

    fn listed(reports: &[AdvReport]) -> Vec<LeScanResult> {
        let mut found = Vec::new();
        for r in reports {
            list(&mut found, r, |_| None);
        }
        found
    }

    #[test]
    fn le_audio_is_told_by_services_or_looks() {
        // PACS and ASCS listed, ASCS targeted with its contexts, a set
        let services = [5, 3, 0x50, 0x18, 0x4E, 0x18, 6, 0x16, 0x4E, 0x18, 1, 4, 0, 7, 0x2E, 1, 2, 3, 4, 5, 6];
        let e = &listed(&[report(1, &services)])[0];
        assert!(e.le_audio && e.targeted && !e.appearance_only && e.asks_to_connect());
        assert_eq!((e.ascs_sink_contexts, e.rsi, &e.uuids16[..]), (4, Some([1, 2, 3, 4, 5, 6]), &[0x1850, 0x184E][..]));
        // Earbuds by their appearance only
        let e = &listed(&[report(1, &[3, 0x19, 0x41, 0x09])])[0];
        assert!(e.le_audio && e.appearance_only && !e.note.is_empty());
        let none = AdvReport { connectable: false, ..report(1, &[3, 0x19, 0x41, 0x09]) };
        assert!(!listed(&[none])[0].le_audio);
        // CAS needs a name
        let cas = [4, 0x16, 0x53, 0x18, 1];
        assert!(!listed(&[report(1, &cas)])[0].le_audio);
        let named = AdvReport { scan_response: true, ..report(1, &[2, 9, b'X']) };
        assert!(listed(&[report(1, &cas), named])[0].le_audio);
    }

    #[test]
    fn a_name_can_tell_the_le_side_in_developer_mode() {
        let ad = |name: &[u8]| [&[name.len() as u8 + 1, 9][..], name].concat();
        let buds = ad(b"Buds-LE");
        assert!(!listed(&[report(1, &buds)])[0].le_audio);
        bt_api::tuning::set_le_side_names(true);
        let e = &listed(&[report(1, &buds)])[0];
        assert!(e.le_audio && e.appearance_only);
        assert_eq!(e.note, "LE side by its name, LE Audio not advertised");
        assert!(!listed(&[AdvReport { connectable: false, ..report(1, &buds) }])[0].le_audio);
        assert!(!listed(&[report(1, &ad(b"TABLE"))])[0].le_audio);
        bt_api::tuning::set_le_side_names(false);
        assert!(le_side_name("Buds LEA") && le_side_name("x_le ") && !le_side_name("LE") && !le_side_name("APPLE"));
    }

    #[test]
    fn parts_are_joined_and_nonsense_is_survived() {
        let part = |more, data: &[u8]| AdvReport { extended: true, more, ..report(1, data) };
        let e = &listed(&[part(true, &[5, 9, b'A']), part(false, b"BCD")])[0];
        assert_eq!((e.name.as_str(), e.adv.len()), ("ABCD", 6));
        let e = &listed(&[part(false, &[5, 9, b'A']), part(false, &[2, 9, b'B'])])[0];
        assert_eq!(e.name, "B");
        for n in 0..=255 {
            let data: Vec<u8> = (0..31u8).map(|i| n ^ i.wrapping_mul(37)).collect();
            survey(&mut Vec::new(), &report(1, &data));
            listed(&[report(1, &data), report(1, &[n]), report(1, &[1, n, 0, 0, 2, n, 1])]);
        }
        let endless: Vec<_> = (0..20).map(|_| part(true, &[0xFF; 229])).collect();
        assert!(listed(&endless)[0].adv.len() <= MAX_DATA);
    }

    #[test]
    fn an_advertiser_with_le_audio_stands_for_the_device() {
        let id = LeAddr { addr: [9; 6], addr_type: 0 };
        let mut found = listed(&[report(1, &[2, 9, b'X']), report(2, &[3, 3, 0x4E, 0x18]), report(3, &[2, 9, b'Y'])]);
        found[0].identity = Some(id);
        found[1].identity = Some(id);
        let at =
            |want: &[u8; 6], identity, avoid: &[[u8; 6]]| find(&found, want, identity, avoid).map(|e| e.addr.addr[5]);
        assert_eq!(at(&[9; 6], None, &[]), Some(2));
        assert_eq!(at(&[9; 6], None, &[found[1].addr.addr]), Some(1));
        // An address it had before
        assert_eq!(at(&[7; 6], Some(id), &[]), Some(2));
        assert_eq!(at(&[7; 6], None, &[]), None);
        assert_eq!(at(&found[2].addr.addr, None, &[]), Some(3));
    }

    #[test]
    fn a_hearing_aid_is_known_by_its_service_data() {
        // Flags, the ASHA service data (version 1, right of a pair), a name
        let ad = [2, 0x01, 0x06, 9, 0x16, 0xF0, 0xFD, 1, 0x03, 0xA2, 0xD0, 0, 1, 3, 0x09, b'B', b'C'];
        let aid = HearingAidAdvert { right: true, binaural: true, set: [0xA2, 0xD0, 0, 1] };
        let found = listed(&[report(1, &[2, 9, b'X']), report(2, &ad)]);
        assert_eq!((found[0].hearing_aid, found[1].hearing_aid), (None, Some(aid)));
        assert_eq!(find_hearing_aid(&found, aid).map(|e| e.addr), Some(found[1].addr));
        assert!(find_hearing_aid(&found, HearingAidAdvert { right: false, ..aid }).is_none());
        // Too short for the HiSyncId, cut, without anything
        for ad in [&[6, 0x16, 0xF0, 0xFD, 1, 0, 9][..], &[9, 0x16, 0xF0, 0xFD, 1], &[3, 0x16, 0xF0, 0xFD]] {
            assert_eq!(listed(&[report(1, ad)])[0].hearing_aid, None);
        }
    }

    #[test]
    fn a_survey_has_names_and_looks() {
        let mut found = Vec::new();
        survey(&mut found, &report(1, &[2, 1, 6, 3, 0x19, 0xC4, 0x03]));
        let rsp = AdvReport { scan_response: true, connectable: false, ..report(1, &[4, 9, b'P', b'a', b'd']) };
        survey(&mut found, &rsp);
        assert_eq!((found[0].name.as_str(), found[0].appearance, found[0].connectable), ("Pad", 0x03C4, true));
        (0..=255).for_each(|n| survey(&mut found, &report(n, &[])));
        assert_eq!(found.len(), MAX_SURVEYED);
    }

    mod fuzz {
        use proptest::collection::vec;
        use proptest::prelude::*;
        use proptest::sample::select;

        use super::*;

        /// Advertising data: structures of the types looked at, and bytes
        fn data() -> impl Strategy<Value = Vec<u8>> {
            let kinds = vec![UUID16_SOME, UUID16_ALL, NAME_SHORT, NAME, SERVICE_DATA, APPEARANCE, RSI];
            let service = select(vec![[0x4E, 0x18], [0x53, 0x18], [0xF0, 0xFD], [0x50, 0x18]]);
            let item = (select(kinds), service, vec(any::<u8>(), 0..12), 0u8..8).prop_map(|(kind, uuid, rest, off)| {
                let v = [&[kind][..], &uuid, &rest].concat();
                // The length is wrong now and then
                let len = if off == 0 { v.len() as u8 + 3 } else { v.len() as u8 };
                [&[len][..], &v].concat()
            });
            prop_oneof![5 => vec(item, 0..6).prop_map(|i| i.concat()), 1 => vec(any::<u8>(), 0..256)]
        }

        proptest! {
            #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

            #[test]
            fn any_advertisers(
                reports in vec((0u8..4, data(), any::<[bool; 4]>(), any::<i8>()), 0..30),
            ) {
                let (mut found, mut near) = (Vec::new(), Vec::new());
                for (n, data, [connectable, scan_response, more, extended], rssi) in &reports {
                    let r = AdvReport {
                        connectable: *connectable,
                        scan_response: *scan_response,
                        more: *more,
                        extended: *extended,
                        rssi: *rssi,
                        ..report(*n, data)
                    };
                    if let Some(i) = list(&mut found, &r, |_| None) {
                        prop_assert!(found[i].le_audio);
                    }
                    survey(&mut near, &r);
                }
                prop_assert!(found.len() <= 4 && near.len() == found.len());
                for e in &found {
                    prop_assert!(e.adv.len() <= MAX_DATA && e.scan_rsp.len() <= MAX_DATA);
                    find(&found, &e.addr.addr, None, &[]);
                    if let Some(h) = e.hearing_aid {
                        prop_assert_eq!(find_hearing_aid(&found, h).is_some(), found.iter().any(|f| f.connectable && f.hearing_aid == Some(h)));
                    }
                }
            }
        }
    }
}
