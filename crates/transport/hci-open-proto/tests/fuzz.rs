//! Any arguments of the helper and any answer of it

use hci_open_proto::{Answer, Refusal, Request, arguments, controller_index, parse_arguments};
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_arguments(args in proptest::collection::vec("1|2|hci[0-9]{0,6}|virtual|[ -~é/]{0,12}", 0..4), name in "hci[0-9]{0,6}|.{0,8}") {
        if let Ok(Request::Controller(i)) = parse_arguments(&args) {
            prop_assert_eq!(&args[1], &format!("hci{i}"));
        }
        prop_assert_eq!(
            parse_arguments(&arguments(&name)) == Ok(Request::Virtual) || controller_index(&name).is_some(),
            parse_arguments(&arguments(&name)).is_ok()
        );
    }

    #[test]
    fn any_answer(line in prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..40),
        "(ok|error (busy|name|system -?[0-9]{0,12}))\n?".prop_map(String::into_bytes),
    ], errno in any::<i32>()) {
        if let Some(a) = Answer::parse(&line) {
            prop_assert_eq!(Answer::parse(a.line().as_bytes()), Some(a));
        }
        let a = Answer::Refused(Refusal::Other(errno));
        prop_assert_eq!(Answer::parse(a.line().as_bytes()), Some(a));
    }
}
