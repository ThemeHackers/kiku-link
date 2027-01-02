//! Any frame on the input helper's pipe

use input_helper::protocol::{
    MAX_BODY, ToHelper, clamp, decode_to_core, decode_to_helper, encode_to_core, encode_to_helper, valid,
};
use proptest::collection::vec;
use proptest::prelude::*;

/// Bodies as they are, mostly small numbers so that fields pass their checks
fn body() -> impl Strategy<Value = Vec<u8>> {
    let byte = || prop_oneof![3 => 0u8..4, 1 => any::<u8>()];
    let records = vec((1u8..8, vec(byte(), 11)), 0..8).prop_map(|records| {
        let mut b = vec![0x01, records.len() as u8];
        for (kind, rest) in records {
            b.push(kind);
            b.extend(rest);
        }
        b
    });
    let answer = (0x81u8..0x88, vec(byte(), 0..24)).prop_map(|(kind, rest)| [&[kind][..], &rest].concat());
    prop_oneof![3 => records, 3 => answer, 1 => vec(any::<u8>(), 0..MAX_BODY + 4)]
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    /// What is taken is written the same way, and holds only valid records
    #[test]
    fn any_frame(body in body()) {
        if let Ok(m) = decode_to_helper(&body) {
            if let ToHelper::Inject(records) = &m {
                for r in records {
                    prop_assert!(valid(r));
                    prop_assert_eq!(clamp(*r), Some(*r));
                }
            }
            let again = encode_to_helper(&m);
            prop_assert_eq!(&again[..2], &(body.len() as u16).to_le_bytes()[..]);
            prop_assert_eq!(&again[2..], &body[..]);
        }
        if let Ok(m) = decode_to_core(&body) {
            let again = encode_to_core(&m);
            prop_assert_eq!(decode_to_core(&again[2..]), Ok(m));
        }
    }
}
