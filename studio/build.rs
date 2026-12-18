//! Embeds the app icon, version information and manifest (see tools/winres).
fn main() {
    chroma_winres::link(&chroma_winres::Info {
        description: "OpenChroma",
        original_filename: "OpenChroma.exe",
        icon: Some("../assets/openchroma.ico"),
        common_controls: true,
    });
}
