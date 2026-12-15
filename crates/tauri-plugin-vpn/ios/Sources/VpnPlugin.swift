import NetworkExtension
import Tauri
import WebKit

/// Arguments of the `startVpn` command. Property names match the Rust
/// `StartArgs` JSON field names (`config`, `home`).
class StartArgs: Decodable {
    let config: String
    let home: String
}

/// iOS VPN bridge.
///
/// The app owns the `NETunnelProviderManager` preferences; the actual packet
/// tunnel runs in the PacketTunnel app extension. Business logic (subscription
/// parsing, runtime config) stays in the shared Rust core.
class VpnPlugin: Plugin {
    /// Must match the PacketTunnel app-extension bundle identifier configured
    /// in the generated Xcode project.
    private static let tunnelBundleId = "com.clashedge.portable.PacketTunnel"
    private static let tunnelDescription = "ClashEdge"

    @objc public func startVpn(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(StartArgs.self)
        NETunnelProviderManager.loadAllFromPreferences { managers, error in
            if let error = error {
                invoke.reject(error.localizedDescription)
                return
            }
            let manager = managers?.first ?? NETunnelProviderManager()
            let proto = NETunnelProviderProtocol()
            proto.providerBundleIdentifier = Self.tunnelBundleId
            proto.serverAddress = "ClashEdge"
            proto.providerConfiguration = [
                "config": args.config,
                "home": args.home,
            ]
            manager.protocolConfiguration = proto
            manager.localizedDescription = Self.tunnelDescription
            manager.isEnabled = true
            manager.saveToPreferences { error in
                if let error = error {
                    invoke.reject(error.localizedDescription)
                    return
                }
                manager.loadFromPreferences { error in
                    if let error = error {
                        invoke.reject(error.localizedDescription)
                        return
                    }
                    do {
                        try manager.connection.startVPNTunnel()
                        invoke.resolve()
                    } catch {
                        invoke.reject(error.localizedDescription)
                    }
                }
            }
        }
    }

    @objc public func stopVpn(_ invoke: Invoke) throws {
        NETunnelProviderManager.loadAllFromPreferences { managers, error in
            if let error = error {
                invoke.reject(error.localizedDescription)
                return
            }
            managers?.forEach { $0.connection.stopVPNTunnel() }
            invoke.resolve()
        }
    }

    @objc public func vpnStatus(_ invoke: Invoke) throws {
        NETunnelProviderManager.loadAllFromPreferences { managers, error in
            if let error = error {
                invoke.reject(error.localizedDescription)
                return
            }
            let status = managers?.first?.connection.status ?? .invalid
            invoke.resolve([
                "running": status == .connected,
                "platform": "ios",
                "status": Self.describe(status),
            ])
        }
    }

    private static func describe(_ status: NEVPNStatus) -> String {
        switch status {
        case .connected: return "connected"
        case .connecting: return "connecting"
        case .reasserting: return "reasserting"
        case .disconnecting: return "disconnecting"
        case .disconnected: return "disconnected"
        case .invalid: return "invalid"
        @unknown default: return "unknown"
        }
    }
}

@_cdecl("init_plugin_vpn")
func initPlugin() -> Plugin {
    return VpnPlugin()
}
