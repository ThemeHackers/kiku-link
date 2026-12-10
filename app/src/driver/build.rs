//! Embeds the app icon (ID 101) and the version information (no
//! manifest: see main.rs, Elevation)

include!("../../resources/version_rc.rs");

fn main() {
    embed_resource::compile("resources/driver.rc", embed_resource::NONE).manifest_optional().unwrap();
    let rc = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("version.rc");
    std::fs::write(&rc, version_rc("kikulink-driver.exe", "KikuLink driver helper")).unwrap();
    embed_resource::compile(&rc, embed_resource::NONE).manifest_optional().unwrap();
    println!("cargo:rerun-if-changed=resources/driver.rc");
    println!("cargo:rerun-if-changed=../../resources/app.ico");
    println!("cargo:rerun-if-changed=../../resources/version_rc.rs");
}
