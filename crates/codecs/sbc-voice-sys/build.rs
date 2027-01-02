//! Builds the codecs BTstack ships, as plain codecs and nothing else of
//! BTstack: the Bluedroid SBC encoder and decoder (Apache-2.0, from
//! 3rd-party/bluedroid), BTstack's Bluedroid glue (instance API, mSBC with
//! H2 sync) and its SBC and CVSD packet loss concealment (src/classic), and
//! the C wrappers in csrc/ for the safe layer in src/. Same compiler and
//! flags as crate btstack-sys, which builds the rest of BTstack.
//!
//! The BTstack sources come from the git submodule extern/btstack of the
//! repository (override with the BTSTACK_DIR environment variable).

use std::env;
use std::path::PathBuf;

/// Bluedroid SBC encoder (Apache-2.0): mSBC for the headset microphone, and
/// the reference of feature "sbc-reference". Without sbc_dct_coeffs.c and
/// sbc_enc_coeffs.c: with these options they are empty (the tables of the
/// slow DCT and of another window), which macOS' ranlib warns about.
const SBC_ENCODER: &[&str] = &[
    "sbc_analysis.c",
    "sbc_dct.c",
    "sbc_enc_bit_alloc_mono.c",
    "sbc_enc_bit_alloc_ste.c",
    "sbc_encoder.c",
    "sbc_packing.c",
];

/// Headset microphone voice codecs (csrc/voice_codecs.c, src/voice.rs):
/// BTstack's Bluedroid SBC glue (instance API, mSBC with H2 sync), the SBC
/// and CVSD packet loss concealment from src/classic
const VOICE_CLASSIC: &[&str] = &["btstack_sbc_bluedroid.c", "btstack_sbc_plc.c", "btstack_cvsd_plc.c"];

/// The Bluedroid SBC decoder (Apache-2.0) from 3rd-party/bluedroid/decoder/srce:
/// mSBC (src/voice.rs) and plain A2DP SBC (src/sbc_decoder.rs)
const SBC_DECODER: &[&str] = &[
    "alloc.c",
    "bitalloc.c",
    "bitalloc-sbc.c",
    "bitstream-decode.c",
    "decoder-oina.c",
    "decoder-private.c",
    "decoder-sbc.c",
    "dequant.c",
    "framing.c",
    "framing-sbc.c",
    "oi_codec_version.c",
    "synthesis-sbc.c",
    "synthesis-dct8.c",
    "synthesis-8-generated.c",
];

fn main() {
    // Type checks for another system: no C (extern-version)
    if extern_version::check_only() {
        return;
    }
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let btstack =
        env::var_os("BTSTACK_DIR").map(PathBuf::from).unwrap_or_else(|| manifest.join("../../../extern/btstack"));
    // std::path::absolute, not canonicalize: MSVC does not take \\?\ paths
    let btstack = std::path::absolute(&btstack).unwrap();
    assert!(
        btstack.join("src/classic/btstack_sbc_bluedroid.c").exists(),
        "BTstack not found at {} (git submodule update --init extern/btstack)",
        btstack.display()
    );
    extern_version::check(&manifest, "btstack", &btstack);
    let csrc = manifest.join("csrc");
    let enc = btstack.join("3rd-party/bluedroid/encoder");
    let dec = btstack.join("3rd-party/bluedroid/decoder");

    // The target's system, not the one this script runs on
    let windows = env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows";

    let mut build = cc::Build::new();
    build
        // csrc first: its btstack_config.h, not BTstack's port configs
        .include(&csrc)
        .include(btstack.join("src"))
        .include(enc.join("include"))
        .include(dec.join("include"));
    // A function called without a declaration (C4013) links against nothing
    // when it is a static inline of a header: an error
    if windows {
        build
            .define("_WIN32_WINNT", "0x0A00")
            .define("NOMINMAX", None)
            .define("WIN32_LEAN_AND_MEAN", None)
            .define("_CRT_SECURE_NO_WARNINGS", None)
            .warnings(false)
            .flag_if_supported("/utf-8")
            .flag_if_supported("/W1")
            .flag_if_supported("/we4013");
    } else {
        // Not warnings(false): it passes -w, and gcc then drops the error too.
        // -Wno-all takes back the -Wall that `cc` passes instead.
        build.warnings(true).extra_warnings(false).flag("-Wno-all").flag("-Werror=implicit-function-declaration");
        // Bluedroid's fixed-point code shifts negative values and shifts into
        // the sign bit, which C leaves undefined: as MSVC does it
        build.flag("-fwrapv");
    }
    build.files(SBC_ENCODER.iter().map(|f| enc.join("srce").join(f)));
    build.files(SBC_DECODER.iter().map(|f| dec.join("srce").join(f)));
    build.files(VOICE_CLASSIC.iter().map(|f| btstack.join("src/classic").join(f)));
    build.file(csrc.join("voice_codecs.c"));
    if env::var_os("CARGO_FEATURE_SBC_REFERENCE").is_some() {
        build.file(csrc.join("sbc_reference.c"));
    }
    build.compile("sbc_voice");

    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-env-changed=BTSTACK_DIR");
    for dir in [btstack.join("src/classic"), enc.join("srce"), dec.join("srce")] {
        println!("cargo:rerun-if-changed={}", dir.display());
    }
}
