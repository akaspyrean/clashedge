fn main() {
    tauri_plugin::Builder::new(&["start_vpn", "stop_vpn", "vpn_status"])
        .android_path("android")
        .ios_path("ios")
        .build();
}
