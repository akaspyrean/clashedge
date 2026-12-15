// swift-tools-version:5.5
import PackageDescription

let package = Package(
    name: "tauri-plugin-vpn",
    platforms: [
        .macOS(.v10_13),
        .iOS(.v13)
    ],
    products: [
        .library(
            name: "tauri-plugin-vpn",
            type: .static,
            targets: ["tauri-plugin-vpn"]
        )
    ],
    dependencies: [
        .package(name: "Tauri", path: "../.tauri/tauri-api")
    ],
    targets: [
        .target(
            name: "tauri-plugin-vpn",
            dependencies: [
                .byName(name: "Tauri")
            ],
            path: "Sources"
        )
    ]
)
