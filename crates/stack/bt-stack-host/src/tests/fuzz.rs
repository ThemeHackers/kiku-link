//! Devices that say anything: earbuds with every LE Audio service and any
//! values, a phone at the PC's GATT server, and headphones on every channel.
//! The stack's thread is there afterwards.
//!
//! Each case is a whole session, so there are few: `PROPTEST_CASES` for more.

use ::le_audio::db_hash::AttUuid;
use bt_api::{Adapter as _, GattClient as _, LeAddr, LeCentral as _, LeSinkTool as _, Pairing as _};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use super::earbud::{EARBUD, EARBUD_KEY};
use super::le::bond;
use super::*;
use crate::le_audio::server::{
    ATT_PROPERTY_INDICATE, ATT_PROPERTY_NOTIFY, ATT_PROPERTY_READ, ATT_PROPERTY_WRITE,
    ATT_PROPERTY_WRITE_WITHOUT_RESPONSE, Access, GattServer, answer, error,
};

const WAIT: Duration = Duration::from_secs(10);

/// Services with their characteristics, as LE Audio earbuds have them
const SERVICES: [(u16, &[u16]); 9] = [
    // PACS, ASCS
    (0x1850, &[0x2BC9, 0x2BC9, 0x2BCA, 0x2BCB, 0x2BCC, 0x2BCD, 0x2BCE]),
    (0x184E, &[0x2BC4, 0x2BC4, 0x2BC5, 0x2BC6]),
    // CSIS, CAS
    (0x1846, &[0x2B84, 0x2B85, 0x2B86, 0x2B87]),
    (0x1853, &[]),
    // VCS
    (0x1844, &[0x2B7D, 0x2B7E, 0x2B7F]),
    // TMAS, GMAS, battery
    (0x1855, &[0x2B51]),
    (0x1858, &[0x2C00, 0x2C01, 0x2C02, 0x2C03, 0x2C04, 0x2C05]),
    (0x180F, &[0x2A19]),
    // BASS
    (0x184F, &[0x2BC7, 0x2BC8]),
];

fn cases(few: u32) -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES").ok().and_then(|c| c.parse().ok()).unwrap_or(few);
    ProptestConfig { failure_persistence: None, cases, max_shrink_iters: 200, ..ProptestConfig::default() }
}

/// Values that make sense for some characteristic, or none
fn value() -> impl Strategy<Value = Vec<u8>> {
    let sensible = select(vec![
        // A PAC record of LC3; ASE states; a volume; locations; contexts
        vec![1, 6, 0, 0, 0, 0, 16, 3, 1, 0xFF, 0, 2, 2, 3, 2, 3, 1, 5, 4, 26, 0, 155, 0, 0],
        vec![1, 0],
        vec![1, 1, 0, 2, 2, 20, 0, 0x40, 0x9C, 0, 0x40, 0x9C, 0, 0x40, 0x9C, 0, 0x40, 0x9C, 0, 6, 0, 0, 0, 0, 0],
        vec![1, 2, 0, 0, 0x10, 0x27, 0, 0, 2, 40, 0, 2, 10, 0, 0x40, 0x9C, 0],
        vec![2, 4, 0, 0, 4, 3, 2, 4, 0],
        vec![2, 1, 1, 0, 0],
        vec![100, 0, 1],
        vec![3, 0, 0, 0],
        vec![0xFF, 0x0F, 0xFF, 0x0F],
        // A set's key, in the clear; its size; its lock
        vec![1, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
        vec![2],
        vec![1],
    ]);
    let changed =
        (sensible.clone(), any::<prop::sample::Index>(), any::<u8>(), 0usize..30).prop_map(|(mut v, i, b, n)| {
            let at = i.index(v.len());
            v[at] = b;
            v.truncate(n);
            v
        });
    prop_oneof![4 => sensible, 3 => changed, 2 => vec(any::<u8>(), 0..60)]
}

/// What the earbuds' characteristics say, in turn; writes are taken
struct Says {
    values: Vec<Vec<u8>>,
    next: usize,
}

impl Says {
    fn take(&mut self) -> Vec<u8> {
        self.next += 1;
        self.values[self.next % self.values.len()].clone()
    }
}

impl Access for Says {
    fn read(&mut self, _: u16, offset: u16) -> Result<Vec<u8>, u8> {
        // The rest of a long value is of another one
        let v = self.take();
        if v.len() < usize::from(offset) { Err(error::INVALID_OFFSET) } else { Ok(v) }
    }
    fn write(&mut self, _: u16, _: &[u8]) -> Result<(), u8> {
        Ok(())
    }
    fn prepare(&mut self, _: u16, _: u16, _: &[u8]) -> Result<(), u8> {
        Ok(())
    }
    fn execute(&mut self, _: bool) -> Result<(), (u16, u8)> {
        Ok(())
    }
}

/// The earbuds' side of ATT: every request answered, and after each write
/// some of the values notified
fn earbuds(values: Vec<Vec<u8>>) -> impl FnMut(&[u8]) -> Vec<Vec<u8>> + Send {
    let mut server = GattServer::default();
    server.build_base("Bud");
    let mut told = Vec::new();
    for (service, characteristics) in SERVICES {
        let mut b = server.builder(0);
        b.begin_service(AttUuid::Uuid16(service), true);
        for &c in characteristics {
            let all = ATT_PROPERTY_READ
                | ATT_PROPERTY_WRITE
                | ATT_PROPERTY_WRITE_WITHOUT_RESPONSE
                | ATT_PROPERTY_NOTIFY
                | ATT_PROPERTY_INDICATE;
            told.push(b.add_characteristic(AttUuid::Uuid16(c), all, 0, 0));
        }
        b.end_service();
    }
    server.start();
    let db = server.database();
    let mut says = Says { values, next: 0 };
    move |pdu| {
        let mut out = Vec::new();
        match pdu.first() {
            Some(0x02) => out.push(vec![0x03, 64, 0]),
            // Answers, and confirmations
            Some(c) if c % 2 == 1 && *c != 0x1E => {}
            Some(0x1E) => {}
            _ => out.extend(answer(&db, pdu, 64, true, &mut says)),
        }
        if matches!(pdu.first(), Some(0x12 | 0x52)) {
            for _ in 0..3 {
                let handle = told[says.next % told.len()];
                let mut v = says.take();
                v.truncate(61);
                let code = if says.next.is_multiple_of(5) { 0x1D } else { 0x1B };
                out.push([&[code][..], &handle.to_le_bytes(), &v].concat());
            }
        }
        out
    }
}

fn start_le(phone: bool) -> (Fake, StackHost) {
    let fake = Fake::new(Behaviour { le: true, phone, ..paired() });
    let le = LeSetup { files: BondFiles::default(), audio: Some(LeAudio::default()), asha: false, cross_keys: true };
    let host = try_start(&fake, HostConfig { le: Some(le), ..config() }).unwrap();
    host.add_le_bond(HEADPHONES, bond(EARBUD_KEY));
    (fake, host)
}

/// A frame for one of the channels, or of a device's requests
fn frame() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        3 => vec(prop_oneof![3 => 0u8..8, 1 => any::<u8>()], 0..24),
        1 => vec(any::<u8>(), 0..60),
    ]
}

proptest! {
    #![proptest_config(cases(12))]

    #[test]
    fn earbuds_with_any_values(values in vec(value(), 1..40), more in vec((1u8..70, value()), 0..40)) {
        let (fake, host) = start_le(false);
        fake.world().earbud.gatt = Some(Box::new(earbuds(values)));
        // It may well be refused
        let connected = host.le_connect_with_keys(LeAddr { addr: EARBUD, addr_type: 1 }, WAIT);
        for (handle, v) in &more {
            fake.world().earbud_asks(&[&[0x1B, *handle, 0][..], &v[..v.len().min(20)]].concat());
        }
        prop_assert!(host.controller_responds(WAIT), "{connected:?}");
        host.le_devices();
        host.le_request_volume(50);
        host.le_disconnect_all();
        prop_assert!(host.controller_responds(WAIT), "{connected:?}");
    }

    #[test]
    fn a_phone_that_asks_anything(
        requests in vec((select(vec![0x04u8, 0x06, 0x08, 0x0A, 0x0C, 0x0E, 0x10, 0x12, 0x16, 0x18, 0x20, 0x52]), 0u8..90, value()), 0..80),
        others in vec((select(vec![4u16, 5, 6, 0x40]), frame()), 0..20),
    ) {
        let (fake, host) = start_le(true);
        let (media, heard) = std::sync::mpsc::sync_channel(8);
        host.le_sink_enable(bt_api::LeSinkSetup { media }).unwrap();
        fake.world().phone_connects();
        fake.world().phone_encrypts();
        for (code, handle, rest) in &requests {
            fake.world().earbud_asks(&[&[*code, *handle, 0][..], &rest[..rest.len().min(20)]].concat());
        }
        for (cid, f) in &others {
            fake.world().earbud_sends(*cid, f);
        }
        prop_assert!(host.controller_responds(WAIT));
        drop(heard);
        host.le_sink_disable();
        prop_assert!(host.controller_responds(WAIT));
    }

    #[test]
    fn headphones_that_say_anything(frames in vec((0u8..8, frame()), 0..60)) {
        let (fake, host) = start(paired());
        play(&*host);
        for (to, f) in &frames {
            let mut w = fake.world();
            // Signaling, security, the fixed channels, the open ones
            let cid = match to {
                0 => 1,
                1 => 2,
                2 => 7,
                n => 0x3D + u16::from(*n),
            };
            w.send(cid, f);
        }
        prop_assert!(host.controller_responds(WAIT));
        host.disconnect();
        prop_assert!(host.controller_responds(WAIT));
    }
}
