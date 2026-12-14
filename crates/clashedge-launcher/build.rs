//! Embeds the product icon into the launcher executable on Windows.
//!
//! The launcher is the first thing a user double-clicks, so it must carry the
//! same cat icon as the inner Tauri app instead of the generic Rust binary icon.
//! On non-Windows hosts the build is a no-op (the launcher itself is Windows-only).

fn main() {
    println!("cargo:rerun-if-changed=../../apps/windows/src-tauri/icons/cat.ico");
    #[cfg(windows)]
    {
        use std::path::PathBuf;
        let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
        let icon = manifest.join("../../apps/windows/src-tauri/icons/cat.ico");
        if !icon.is_file() {
            println!("cargo:warning=launcher icon missing: {}", icon.display());
            return;
        }
        let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
        let rc = out.join("launcher.rc");
        // Forward slashes keep the resource compiler from treating the path as
        // an escape sequence; the repository path may contain spaces.
        let icon_rc = icon.to_string_lossy().replace('\\', "/");
        std::fs::write(&rc, format!("1 ICON \"{}\"\n", icon_rc)).unwrap();
        let _ = embed_resource::compile(&rc, embed_resource::NONE);
    }
}
