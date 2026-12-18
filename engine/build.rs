//! Embeds the app icon, version information and manifest (see tools/winres).
fn main() {
    chroma_winres::link(&chroma_winres::Info {
        description: "OpenChroma lighting engine",
        original_filename: "openchroma-engine.exe",
        icon: Some("../assets/openchroma.ico"),
        common_controls: false,
    });
}
