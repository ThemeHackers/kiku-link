//! Embeds the app icon (ID 101) and the version information, like the
//! window process: one product identity across every program we ship.
//! Code signing checks these fields (product name and version).

include!("../../resources/version_rc.rs");

fn main() {
    embed_resource::compile("resources/island.rc", embed_resource::NONE).manifest_optional().unwrap();
    let rc = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("version.rc");
    std::fs::write(&rc, version_rc("kikulink-island.exe", "KikuLink Island")).unwrap();
    embed_resource::compile(&rc, embed_resource::NONE).manifest_optional().unwrap();
    println!("cargo:rerun-if-changed=resources/island.rc");
    println!("cargo:rerun-if-changed=../../resources/app.ico");
    println!("cargo:rerun-if-changed=../../resources/version_rc.rs");
}
