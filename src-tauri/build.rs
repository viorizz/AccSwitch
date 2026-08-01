fn main() {
    // Re-embed the window/bundle icons whenever they change (e.g. after
    // `tauri icon`), so `tauri dev` picks up new icons without a full clean.
    for icon in ["icon.ico", "icon.png", "32x32.png", "128x128.png", "128x128@2x.png", "icon.icns"] {
        println!("cargo:rerun-if-changed=icons/{icon}");
    }
    tauri_build::build()
}
