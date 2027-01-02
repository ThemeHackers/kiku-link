//! Any command line the service control manager may hold

#![cfg(windows)]

use proptest::prelude::*;
use service_trust::server::service_program;

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_command_line(line in "( |\"|C:\\\\|a|é|İ|\\.exe|\\.EXE|--service){0,10}") {
        if let Some(p) = service_program(&line) {
            prop_assert!(line.contains(p.to_str().unwrap()));
        }
    }
}
