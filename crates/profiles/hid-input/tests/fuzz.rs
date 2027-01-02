//! Any report descriptor and any report: no panic, nothing left held, and
//! the lights inside their report

use hid_input::descriptor::{MAX_FIELDS, MAX_REPORT_BITS};
use hid_input::inject::to_injects;
use hid_input::{Decoder, InputEvent, ReportDescriptor, leds};
use proptest::collection::vec;
use proptest::prelude::*;

/// One short item: its prefix without the size, and its value
fn item(tag: u8, value: impl Strategy<Value = u32>) -> impl Strategy<Value = Vec<u8>> {
    (value, 0u8..4).prop_map(move |(v, wider)| {
        let least = match v {
            0..=0xFF => 1,
            0x100..=0xFFFF => 2,
            _ => 4,
        };
        // Written wider than it must be now and then
        let size = if wider == 0 { 4 } else { least };
        let mut b = vec![tag | if size == 4 { 3 } else { size as u8 }];
        b.extend(&v.to_le_bytes()[..size]);
        b
    })
}

fn small_or_any() -> impl Strategy<Value = u32> {
    prop_oneof![6 => 0u32..300, 1 => any::<u32>()]
}

/// Items as descriptors have them, in any order
fn items() -> impl Strategy<Value = Vec<u8>> {
    let page = prop_oneof![5 => prop::sample::select(vec![0x01u32, 0x07, 0x08, 0x09, 0x0C]), 1 => any::<u32>()];
    let usage = prop_oneof![
        3 => 0u32..0x100,
        1 => Just(0x238),
        1 => prop::sample::select(vec![0x7_0004u32, 0x8_0001, 0x9_0001, 0xC_00E9, 0x1_0030]),
        1 => any::<u32>(),
    ];
    let one = prop_oneof![
        3 => item(0x04, page),
        4 => item(0x08, usage.clone()),
        2 => item(0x18, usage.clone()),
        2 => item(0x28, usage),
        2 => item(0x14, small_or_any()),
        2 => item(0x24, small_or_any()),
        3 => item(0x74, prop_oneof![8 => 0u32..33, 1 => any::<u32>()]),
        3 => item(0x94, prop_oneof![8 => 0u32..20, 1 => any::<u32>()]),
        1 => item(0x84, 0u32..5),
        6 => item(0x80, 0u32..8),
        2 => item(0x90, 0u32..8),
        1 => item(0xA0, 0u32..3),
        1 => Just(vec![0xC0]),
        1 => Just(vec![0xA4]),
        1 => Just(vec![0xB4]),
        1 => vec(any::<u8>(), 1..6),
    ];
    vec(one, 0..60).prop_map(|items| items.concat())
}

fn run(descriptor: &[u8], reports: &[(u8, Vec<u8>)]) -> Result<(), TestCaseError> {
    let Ok(d) = ReportDescriptor::parse(descriptor) else { return Ok(()) };
    prop_assert!(d.reports.values().map(Vec::len).sum::<usize>() <= MAX_FIELDS);
    prop_assert!(d.report_bits.values().all(|&b| b <= MAX_REPORT_BITS));
    if let Some(l) = &d.led_output {
        prop_assert!(l.len <= MAX_REPORT_BITS as usize / 8);
        for (offset, size) in l.fields.into_iter().flatten() {
            prop_assert!((offset + size) as usize <= 8 * l.len, "{l:?}");
        }
        prop_assert_eq!(l.report(leds::ALL).len(), l.len);
    }
    let mut decoder = Decoder::new(&d);
    decoder.kind();
    let mut down = Vec::new();
    let mut follow = |events: Vec<InputEvent>| {
        to_injects(&events);
        for e in events {
            let (what, is_down) = match e {
                InputEvent::Key { usage, down } => ((0, usage), down),
                InputEvent::Consumer { usage, down } => ((1, usage), down),
                InputEvent::Button { index, down } => ((2, u16::from(index)), down),
                _ => continue,
            };
            // Down only what is up, up only what is down
            prop_assert_eq!(down.contains(&what), !is_down, "{:?}", e);
            down.retain(|d| *d != what);
            if is_down {
                down.push(what);
            }
        }
        Ok(down.len())
    };
    for (id, report) in reports {
        follow(decoder.decode_with_id(*id, report))?;
        follow(decoder.decode(report))?;
    }
    prop_assert_eq!(follow(decoder.release_all())?, 0, "left down");
    prop_assert!(!decoder.any_held());
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_items_and_reports(
        descriptor in items(),
        reports in vec((0u8..5, vec(prop_oneof![any::<u8>(), 0u8..8], 0..80)), 0..12),
    ) {
        run(&descriptor, &reports)?;
    }

    #[test]
    fn any_bytes(descriptor in vec(any::<u8>(), 0..200), report in vec(any::<u8>(), 0..80)) {
        run(&descriptor, &[(1, report)])?;
    }
}
