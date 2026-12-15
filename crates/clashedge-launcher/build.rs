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
        let icon_rc = icon.to_string_lossy().replace('\\', "/");
        std::fs::write(&rc, format!("1 ICON \"{}\"\n", icon_rc)).unwrap();
        let _ = embed_resource::compile(&rc, embed_resource::NONE);
    }
}
