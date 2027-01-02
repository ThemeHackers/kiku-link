//! Any driver information file, version and device ID

use driver_info::generated_package::{classify, published_name};
use driver_info::inf::{Inf, text, usb_id};
use driver_info::node::interface_number;
use driver_info::usb::{parse_usb_class_id, parse_vid_pid};
use driver_info::version::{DriverDate, DriverVer, is_own_package};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

/// Lines as such files have them, in any order
fn inf() -> impl Strategy<Value = String> {
    let words = [
        "[Version]",
        "[Manufacturer]",
        "[Strings]",
        "[Models.NTamd64]",
        "[Install.NT]",
        "[Install.NT.Services]",
        "[SourceDisksFiles]",
        "[CopyFiles]",
        "Class",
        "Provider",
        "DriverVer",
        "CatalogFile",
        "CopyFiles",
        "AddReg",
        "Include",
        "Needs",
        "%Name%",
        "%",
        "\"",
        "=",
        ",",
        ";",
        "\\",
        "\n",
        "\r\n",
        " ",
        "@",
        "Models",
        "NTamd64",
        "Install",
        "USB\\VID_0BDA&PID_8771",
        "USB\\VID_0BDA&PID_8771&MI_00",
        "01/02/2024",
        "1.2.3.4",
        "Name",
        "é",
        "99/99/99999",
        "65536.0.0.1",
    ];
    vec(select(words.to_vec()), 0..80).prop_map(|w| w.concat())
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_inf(s in inf()) {
        let inf = Inf::parse(&s);
        let _ = (inf.provider(), inf.class(), inf.driver_ver(), inf.usb_ids(), inf.hardware_ids(), inf.has_catalog());
        for arch in ["amd64", "arm64", ""] {
            let _ = (inf.install_for(0x0BDA, 0x8771, arch), inf.source_files(arch));
        }
        let _ = (classify(&inf), is_own_package(&inf), DriverVer::of_inf(&inf));
    }

    #[test]
    fn any_file(data in vec(any::<u8>(), 0..300), bom in 0u8..4) {
        let bom: &[u8] = match bom {
            0 => &[0xFF, 0xFE],
            1 => &[0xFE, 0xFF],
            2 => &[0xEF, 0xBB, 0xBF],
            _ => &[],
        };
        Inf::parse(&text(&[bom, &data].concat()));
    }

    #[test]
    fn any_text(s in prop_oneof![".{0,40}", "[0-9./, ]{0,24}", "(USB|usb)\\\\(VID_|PID_|Class_|&|MI_|SubClass_|Prot_|[0-9A-Fa-fé]){0,12}"], t in any::<u64>()) {
        let _ = (usb_id(&s), interface_number(&s), parse_vid_pid(&s), parse_usb_class_id(&s), published_name(&s));
        let _ = (DriverDate::parse(&s), DriverVer::parse(&s), DriverDate::from_filetime(t));
    }
}
