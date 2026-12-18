//! Embeds the icon, version information and manifest, and the program files to install:
//! `scripts/package.ps1` packs them and passes the file in `OPENCHROMA_PAYLOAD`. Without
//! it (ordinary workspace builds) the payload is empty and the setup says so.
use std::path::PathBuf;

fn main() {
    chroma_winres::link(&chroma_winres::Info {
        description: "OpenChroma Setup",
        original_filename: "OpenChroma-Setup.exe",
        icon: Some("../assets/openchroma.ico"),
        common_controls: true,
    });
    println!("cargo:rerun-if-env-changed=OPENCHROMA_PAYLOAD");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("payload.bin");
    match std::env::var("OPENCHROMA_PAYLOAD") {
        Ok(path) if !path.is_empty() => {
            println!("cargo:rerun-if-changed={path}");
            std::fs::copy(&path, &out).unwrap_or_else(|e| panic!("payload {path}: {e}"));
        }
        _ => std::fs::write(&out, []).expect("write empty payload"),
    }
}
