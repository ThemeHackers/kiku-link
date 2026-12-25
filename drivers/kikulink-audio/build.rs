//! Links the driver against the WDK and generates the bindings wdk-sys does
//! not have: the ACX (Audio Class Extensions) headers and the few kernel
//! streaming types an audio format needs. See README.md, "Bindings".

use std::error::Error;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

use bindgen::CodegenConfig;
use bindgen::callbacks::{DeriveTrait, ImplementsTrait, ParseCallbacks};
use wdk_build::{ApiSubset, BuilderExt, Config};

/// The ACX version of Windows 10 2004, the oldest Windows the app supports
const ACX_VERSION: (u32, u32) = (1, 1);

/// Types of ks.h, ksmedia.h and mmreg.h the driver uses
const KS_TYPES: &str = "KSDATAFORMAT(_WAVEFORMATEXTENSIBLE)?(__bindgen.*)?|PKSDATAFORMAT|WORD|t?WAVEFORMATEX|\
                        WAVEFORMATEXTENSIBLE(__bindgen.*)?";

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=acx-bindings.h");

    let config = Config::from_env_auto()?;
    let version = format!("acx/km/{}.{}", ACX_VERSION.0, ACX_VERSION.1);
    let out = PathBuf::from(env::var("OUT_DIR")?);

    // The WDK's own include paths end with "km", where the acx folder is
    let km = config.include_paths()?.find(|p| p.ends_with("km")).ok_or("no km include path")?;
    let bindings = generate_types(&config, &km.join(&version))?;
    fs::write(out.join("acx_types.rs"), &bindings)?;
    fs::write(out.join("acx_call.rs"), call_macro(&bindings)?)?;

    let lib = config
        .library_paths()?
        .map(|p| p.join(&version))
        .find(|p| p.join("acxstub.lib").is_file())
        .ok_or("the WDK has no acxstub.lib")?;
    println!("cargo::rustc-link-search=native={}", lib.display());
    // The stub registers the driver with the ACX class extension and holds
    // the function table the extension fills in when the driver loads
    println!("cargo::rustc-link-lib=static=acxstub");

    config.configure_binary_build()?;
    Ok(())
}

/// Tells bindgen what the types it leaves to wdk-sys implement; otherwise
/// it assumes nothing, and the structures that contain them get neither Copy
/// nor Default
#[derive(Debug)]
struct WdkSysTypes;

impl ParseCallbacks for WdkSysTypes {
    fn blocklisted_type_implements_trait(&self, _name: &str, derive: DeriveTrait) -> Option<ImplementsTrait> {
        match derive {
            DeriveTrait::Copy | DeriveTrait::Default => Some(ImplementsTrait::Yes),
            _ => Some(ImplementsTrait::No),
        }
    }
}

/// The types and constants of the ACX headers. Everything they refer to
/// comes from wdk-sys, so a WDFDEVICE is the same type in both.
fn generate_types(config: &Config, acx_include: &Path) -> Result<String, Box<dyn Error>> {
    let wdk = config.bindgen_header_contents([ApiSubset::Base, ApiSubset::Wdf])?;
    let header = format!("{wdk}\n{}", fs::read_to_string("acx-bindings.h")?);
    Ok(bindgen::Builder::wdk_default(config)?
        .with_codegen_config(CodegenConfig::TYPES | CodegenConfig::VARS)
        .clang_arg(format!("--include-directory={}", acx_include.display()))
        .clang_arg(format!("--define-macro=ACX_VERSION_MAJOR={}", ACX_VERSION.0))
        .clang_arg(format!("--define-macro=ACX_VERSION_MINOR={}", ACX_VERSION.1))
        .header_contents("acx-input.h", &header)
        .allowlist_recursively(false)
        .allowlist_file(r"(?i).*[/\\]acx[a-z]*\.h")
        .allowlist_type(KS_TYPES)
        .parse_callbacks(Box::new(WdkSysTypes))
        .generate()?
        .to_string())
}

/// `acx_call!(AcxName(args))` for every function of the table. The headers
/// define each one as an inline function that casts AcxFunctions[AcxNameTableIndex]
/// to PFN_ACXNAME; bindgen skips inline functions, so this does the same.
/// Generated, so that an index can never meet another function's type.
fn call_macro(bindings: &str) -> Result<String, Box<dyn Error>> {
    let mut arms = String::new();
    for line in bindings.lines() {
        let Some((name, _)) =
            line.trim().strip_prefix("pub const ").and_then(|rest| rest.split_once("TableIndex: Type"))
        else {
            continue;
        };
        let pfn = format!("PFN_{}", name.to_uppercase());
        if !bindings.contains(&format!("pub type {pfn} ")) {
            return Err(format!("{name} has no {pfn}").into());
        }
        writeln!(
            arms,
            "    ({name}($($arg:expr),* $(,)?)) => {{ $crate::acx::table_call!({name}TableIndex, {pfn}, $($arg),*) }};"
        )?;
    }
    if arms.is_empty() {
        return Err("no ACX function table in the bindings".into());
    }
    Ok(format!("macro_rules! acx_call {{\n{arms}}}\n"))
}
