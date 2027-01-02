//! Linux's udev rule (packaging/linux/60-bluecaster.rules) lists the adapters
//! of the chip tables. After a change of the tables, write the list again:
//!
//! ```text
//! UPDATE_GOLDEN=1 cargo test -p bt-chips --test udev_rule
//! ```

use bt_chips::chips;

const RULE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../packaging/linux/60-bluecaster.rules");
/// The list is between these lines
const BEGIN: &str = "# --- Generated from BlueCaster's chip tables: begin ---\n";
const END: &str = "# --- Generated from BlueCaster's chip tables: end ---\n";

fn list() -> String {
    let line =
        |(vid, pid)| format!("ATTR{{idVendor}}==\"{vid:04x}\", ATTR{{idProduct}}==\"{pid:04x}\", TAG+=\"uaccess\"\n");
    chips::known_usb_ids().into_iter().map(line).collect()
}

#[test]
fn the_rule_lists_the_adapters_of_the_chip_tables() {
    let rule = std::fs::read_to_string(RULE).unwrap().replace("\r\n", "\n");
    let (before, rest) = rule.split_once(BEGIN).expect("the line before the list");
    let (listed, after) = rest.split_once(END).expect("the line after the list");
    let now = list();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(RULE, format!("{before}{BEGIN}{now}{END}{after}")).unwrap();
        return;
    }
    assert!(
        listed == now,
        "packaging/linux/60-bluecaster.rules does not list the adapters of the chip tables: run this test with UPDATE_GOLDEN=1"
    );
}

/// Only the logged-in user gets access, to USB devices only, and the list is
/// inside the rule's own section
#[test]
fn the_rule_grants_nothing_else() {
    let rule = std::fs::read_to_string(RULE).unwrap().replace("\r\n", "\n");
    let lines: Vec<&str> = rule.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    let [subsystem, device, matches @ .., end] = &lines[..] else { panic!("{lines:?}") };
    assert_eq!(*subsystem, r#"SUBSYSTEM!="usb", GOTO="bluecaster_end""#);
    assert_eq!(*device, r#"ENV{DEVTYPE}!="usb_device", GOTO="bluecaster_end""#);
    assert_eq!(*end, r#"LABEL="bluecaster_end""#);
    for line in matches {
        let (condition, action) = line.rsplit_once(", ").unwrap();
        assert_eq!(action, r#"TAG+="uaccess""#, "{line}");
        assert!(condition.split(", ").all(|c| c.contains("==")), "{line}");
    }
}
