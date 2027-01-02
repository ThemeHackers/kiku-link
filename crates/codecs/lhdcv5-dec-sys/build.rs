//! Builds the portable LHDC V5 decoder (Apache-2.0,
//! https://github.com/WillyBilly06/LHDC-V5-Decoder) from decoder/, copied
//! from upstream (SOURCE.txt), with LHDC_HOST_BUILD and a small shim that owns
//! the decoder handle and workspace.

use std::env;
use std::path::{Path, PathBuf};

const SOURCES: &[&str] = &[
    "lhdc_bit_reader.c",
    "lhdc_dec.c",
    "lhdc_diag_config.c",
    "lhdc_entropy_dec.c",
    "lhdc_imdct.c",
    "lhdc_sns_synth.c",
    "lhdc_tables.c",
];

fn main() {
    // Type checks for another system: no C (extern-version)
    if extern_version::check_only() {
        return;
    }
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let decoder = manifest.join("decoder");
    let shim = manifest.join("csrc");
    let mut build = cc::Build::new();
    build.files(SOURCES.iter().map(|f| decoder.join(f)));
    build.file(shim.join("shim.c"));
    build.include(&decoder).include(&shim);
    build.define("LHDC_HOST_BUILD", None);
    build.warnings(false).cargo_warnings(false).opt_level(2);
    // The host build's diagnostics off
    let hosted = shim.join("hosted.h");
    if build.get_compiler().is_like_msvc() {
        let compat = shim.join("msvc_compat.h");
        build
            .flag("/W1")
            .flag("/std:c11")
            .flag("/utf-8")
            .flag(format!("/FI{}", compat.display()))
            .flag(format!("/FI{}", hosted.display()))
            .define("_CRT_SECURE_NO_WARNINGS", None)
            .define("_USE_MATH_DEFINES", None);
    } else {
        build.flag("-w").flag("-std=c11").flag("-include").flag(hosted).define("_USE_MATH_DEFINES", None);
    }
    build.compile("lhdcv5_dec");

    rerun(&decoder);
    rerun(&shim);
    println!("cargo:include={}", decoder.display());
}

fn rerun(dir: &Path) {
    println!("cargo:rerun-if-changed={}", dir.display());
}
