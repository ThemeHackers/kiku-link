//! Any channel list a settings file may hold

use bt_config::afh::{classify, effective_policy};
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_policy(policy in "(auto|off|blend-mild|[-+ ,;é]{0,3}[0-9]{0,25}){0,6}", wifi in proptest::collection::vec(any::<u8>(), 0..6)) {
        let map = classify(&policy, || wifi).map;
        // Never fewer channels than the Bluetooth specification asks for
        prop_assert!(map.iter().map(|b| b.count_ones()).sum::<u32>() >= 20);
        prop_assert_eq!(map[9] & 0x80, 0);
        effective_policy(&policy, false);
    }
}
