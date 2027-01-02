//! Any buffer the driver hands back

use driver_proto::isoch_read_packets;
use proptest::collection::vec;
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_isochronous_read(
        entries in vec((prop_oneof![4 => 0u32..64, 1 => any::<u32>()], prop_oneof![4 => 0u32..64, 1 => any::<u32>()], 0u32..2), 0..8),
        data in vec(any::<u8>(), 0..80),
        packets in prop_oneof![4 => 0u32..10, 1 => any::<u32>()],
    ) {
        let mut buffer = Vec::new();
        for (offset, length, status) in entries {
            for v in [offset, length, status, 0] {
                buffer.extend(v.to_le_bytes());
            }
        }
        buffer.extend(data);
        for packet in isoch_read_packets(&buffer, packets) {
            prop_assert!(packet.map_or(0, <[u8]>::len) <= buffer.len());
        }
    }
}
