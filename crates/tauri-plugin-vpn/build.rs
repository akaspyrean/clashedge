fn main() {
    // No `.ios_path` yet: the Swift side of the VPN bridge does not exist, and
    // pointing at a missing directory makes the build script fail on iOS. Add
    // it back together with `crates/tauri-plugin-vpn/ios`.
    tauri_plugin::Builder::new(&["start_vpn", "stop_vpn", "vpn_status"])
        .android_path("android")
        .build();
}
