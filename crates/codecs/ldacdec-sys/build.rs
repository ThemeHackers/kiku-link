//! Builds libldacdec (MIT, https://github.com/hegdi/libldacdec) from the git
//! submodule extern/libldacdec: the decoder's C sources and a small shim that
//! gives the decoder an opaque handle. Its command line tools (ldacdec.c,
//! ldacenc.c) are not built.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const SOURCES: &[&str] =
    &["libldacdec.c", "bit_allocation.c", "huffCodes.c", "bit_reader.c", "utility.c", "imdct.c", "spectrum.c"];

fn main() {
    // Type checks for another system: no C (extern-version)
    if extern_version::check_only() {
        return;
    }
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let dir = dir_from_env("LIBLDACDEC_DIR", &manifest, "../../../extern/libldacdec");
    assert!(
        dir.join("libldacdec.c").exists(),
        "libldacdec not found at {} (git submodule update --init extern/libldacdec)",
        dir.display()
    );
    extern_version::check(&manifest, "libldacdec", &dir);

    let shim = manifest.join("csrc");
    let patched = patch_sources(&dir, &PathBuf::from(env::var("OUT_DIR").unwrap()));
    let mut build = cc::Build::new();
    build.files(SOURCES.iter().map(|f| patched.join(f)));
    build.file(shim.join("shim.c"));
    build.include(&patched).include(&shim);
    build.warnings(false).cargo_warnings(false).opt_level(2);
    if build.get_compiler().is_like_msvc() {
        // C11: declarations in for loops (MSVC's legacy C mode rejects them)
        let compat = shim.join("msvc_compat.h");
        build
            .flag("/W1")
            .flag("/std:c11")
            .flag("/utf-8")
            .flag(format!("/FI{}", compat.display()))
            .define("_CRT_SECURE_NO_WARNINGS", None)
            .define("_USE_MATH_DEFINES", None);
    } else {
        build.flag("-w").flag("-std=c11").define("_USE_MATH_DEFINES", None);
    }
    build.compile("ldacdec");

    println!("cargo:rerun-if-env-changed=LIBLDACDEC_DIR");
    rerun(&dir);
    rerun(&shim);
    println!("cargo:include={}", dir.display());
}

/// libldacdec reads the bitstream through an unbounded bit reader and trusts
/// packet fields (band count, gradient units, scale factors) without checking
/// the fixed arrays. A malformed frame from a source could read or write out
/// of bounds. Patch the C sources into OUT_DIR; the submodule stays untouched.
fn patch_sources(dir: &Path, out: &Path) -> PathBuf {
    let patched = out.join("libldacdec-patched");
    fs::create_dir_all(&patched).unwrap();
    // Copy every header and the compiled sources, so quoted includes resolve
    // to the patched headers everywhere
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".h") || SOURCES.contains(&name.as_str()) {
            fs::copy(entry.path(), patched.join(&name)).unwrap();
        }
    }

    let mut h = read(&patched, "bit_reader.h");
    h = replace_once(&h, "int Position;\n} BitReaderCxt;", "int Position;\n\tint Length;\n} BitReaderCxt;");
    h = replace_once(
        &h,
        "void InitBitReaderCxt(BitReaderCxt* br, const void * buffer);",
        "void InitBitReaderCxt(BitReaderCxt* br, const void * buffer, int length);",
    );
    write(&patched, "bit_reader.h", &h);

    let mut b = read(&patched, "bit_reader.c");
    b = replace_once(
        &b,
        "#include \"utility.h\"\n",
        "#include \"utility.h\"\n\nstatic uint32_t ReadByte(const BitReaderCxt* br, int index)\n{\n\treturn (index >= 0 && index < br->Length) ? br->Buffer[index] : 0;\n}\n",
    );
    b = replace_once(
        &b,
        "void InitBitReaderCxt(BitReaderCxt* br, const void * buffer)\n{\n\tbr->Buffer = buffer;\n\tbr->Position = 0;\n}",
        "void InitBitReaderCxt(BitReaderCxt* br, const void * buffer, int length)\n{\n\tbr->Buffer = buffer;\n\tbr->Position = 0;\n\tbr->Length = length;\n}",
    );
    for n in 0..4 {
        let (from, to) = if n == 0 {
            ("buffer[byteIndex]".to_string(), "ReadByte(br, (int)byteIndex)".to_string())
        } else {
            (format!("buffer[byteIndex + {n}]"), format!("ReadByte(br, (int)byteIndex + {n})"))
        };
        assert!(b.contains(&from), "bit_reader.c: missing {from}");
        b = b.replace(&from, &to);
    }
    write(&patched, "bit_reader.c", &b);

    let mut d = read(&patched, "ldacdec.h");
    d = replace_once(
        &d,
        "int ldacDecode( ldacdec_t *this, uint8_t *stream, int16_t *pcm, int *bytesUsed );",
        "int ldacDecode( ldacdec_t *this, uint8_t *stream, int streamLength, int16_t *pcm, int *bytesUsed );",
    );
    write(&patched, "ldacdec.h", &d);

    let mut l = read(&patched, "libldacdec.c");
    l = replace_once(
        &l,
        "    this->quantizationUnitCount = ga_nqus_ldac[this->nbrBands];",
        "    if( this->nbrBands < 0 || this->nbrBands > LDAC_MAXNBANDS )\n        return -1;\n    this->quantizationUnitCount = ga_nqus_ldac[this->nbrBands];",
    );
    l = replace_once(
        &l,
        "    this->gradientBoundary = ReadInt( br, LDAC_NADJQUBITS );",
        "    if( this->gradientMode == LDAC_MODE_0 &&\n        ( this->gradientStartUnit > this->gradientEndUnit || this->gradientEndUnit > LDAC_MAXNQUS ) )\n        return -1;\n\n    this->gradientBoundary = ReadInt( br, LDAC_NADJQUBITS );",
    );
    l = replace_once(
        &l,
        "            this->precisionsFine[i] = this->precisions[i] - LDAC_MAXIDWL1;\n            this->precisions[i] = LDAC_MAXIDWL1;",
        "            this->precisionsFine[i] = this->precisions[i] - LDAC_MAXIDWL1;\n            if( this->precisionsFine[i] > LDAC_MAXIDWL1 )\n                this->precisionsFine[i] = LDAC_MAXIDWL1;\n            this->precisions[i] = LDAC_MAXIDWL1;",
    );
    l = replace_once(
        &l,
        "    this->sampleRateId = ReadInt( br, LDAC_SMPLRATEBITS );\n    this->channelConfigId = ReadInt( br, LDAC_CHCONFIG2BITS );",
        "    this->sampleRateId = ReadInt( br, LDAC_SMPLRATEBITS );\n    this->channelConfigId = ReadInt( br, LDAC_CHCONFIG2BITS );\n    if( this->sampleRateId > 3 || this->channelConfigId >= 3 )\n        return -1;",
    );
    l = replace_once(
        &l,
        "int ldacDecode( ldacdec_t *this, uint8_t *stream, int16_t *pcm, int *bytesUsed )",
        "int ldacDecode( ldacdec_t *this, uint8_t *stream, int streamLength, int16_t *pcm, int *bytesUsed )",
    );
    l = replace_once(&l, "    InitBitReaderCxt( br, stream );", "    InitBitReaderCxt( br, stream, streamLength );");
    l = replace_once(
        &l,
        "    int ret = decodeFrame( frame, br );\n    if( ret < 0 )\n        return -1;",
        "    int ret = decodeFrame( frame, br );\n    if( ret < 0 )\n        return -1;\n    if( frame->frameLength < 1 || frame->frameLength + 3 > streamLength )\n        return -1;",
    );
    l = replace_once(
        &l,
        "        decodeBand( frame, br );\n        decodeGradient( frame, br );",
        "        if( decodeBand( frame, br ) < 0 )\n            return -1;\n        if( decodeGradient( frame, br ) < 0 )\n            return -1;",
    );
    write(&patched, "libldacdec.c", &l);

    let mut s = read(&patched, "spectrum.c");
    s = replace_once(
        &s,
        "spectra[sb] *= spectrumScale[this->scaleFactors[i]];",
        "spectra[sb] *= spectrumScale[this->scaleFactors[i] < 0 ? 0 : (this->scaleFactors[i] > 31 ? 31 : this->scaleFactors[i])];",
    );
    s = replace_once(
        &s,
        "            int wl = ga_wl_ldac[this->precisionsFine[i]];",
        "            int fine = this->precisionsFine[i];\n            if (fine > 15) fine = 15;\n            int wl = ga_wl_ldac[fine];",
    );
    write(&patched, "spectrum.c", &s);

    patched
}

fn read(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name))
        .unwrap_or_else(|e| panic!("{}: {e}", dir.join(name).display()))
        .replace("\r\n", "\n")
}

fn write(dir: &Path, name: &str, text: &str) {
    fs::write(dir.join(name), text).unwrap_or_else(|e| panic!("{}: {e}", dir.join(name).display()));
}

fn replace_once(text: &str, from: &str, to: &str) -> String {
    let n = text.matches(from).count();
    assert_eq!(n, 1, "patch anchor found {n} times: {from:?}");
    text.replacen(from, to, 1)
}

/// The directory in `var`, or `default` relative to the manifest
fn dir_from_env(var: &str, manifest: &Path, default: &str) -> PathBuf {
    let dir = env::var_os(var).map(PathBuf::from).unwrap_or_else(|| manifest.join(default));
    // std::path::absolute, not canonicalize: MSVC does not take \\?\ paths
    std::path::absolute(&dir).unwrap()
}

fn rerun(dir: &Path) {
    println!("cargo:rerun-if-changed={}", dir.display());
}
