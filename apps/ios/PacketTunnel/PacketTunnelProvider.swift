import NetworkExtension
import os.log

/// Network Extension entry point.
///
/// Responsibilities are platform-only: configure the TUN interface, hand its
/// file descriptor to the embedded Mihomo core and report lifecycle state.
/// Subscription parsing and runtime config generation happen in the main app
/// through the shared Rust core (`crates/clashedge-core`).
final class PacketTunnelProvider: NEPacketTunnelProvider {
    private let log = Logger(subsystem: "com.clashedge.ios", category: "PacketTunnel")
    private let bridge = MihomoBridge()
    private var tunnelFd: Int32 = -1

    override func startTunnel(
        options: [String: NSObject]?,
        completionHandler: @escaping (Error?) -> Void
    ) {
        // The containing app passes the generated runtime config through the
        // provider configuration when it starts the tunnel. App Group storage
        // is only for state the two processes share afterwards.
        let providerConfig = (protocolConfiguration as? NETunnelProviderProtocol)?.providerConfiguration
        guard let configYaml = providerConfig?["config"] as? String, !configYaml.isEmpty else {
            completionHandler(Self.error("no runtime configuration; open ClashEdge and connect first"))
            return
        }

        let settings = NEPacketTunnelNetworkSettings(tunnelRemoteAddress: "127.0.0.1")
        let ipv4 = NEIPv4Settings(addresses: ["198.18.0.1"], subnetMasks: ["255.255.0.0"])
        ipv4.includedRoutes = [NEIPv4Route.default()]
        settings.ipv4Settings = ipv4
        settings.dnsSettings = NEDNSSettings(servers: ["198.18.0.2"])
        settings.mtu = 1500

        setTunnelNetworkSettings(settings) { [weak self] error in
            guard let self else { return }
            if let error {
                completionHandler(error)
                return
            }
            self.tunnelFd = self.packetFlow.value(forKeyPath: "socket.fileDescriptor") as? Int32 ?? -1
            if self.tunnelFd < 0 {
                completionHandler(Self.error("packet flow has no socket file descriptor"))
                return
            }
            // Prefer the data dir the app already manages (rules/geodata live
            // there); fall back to the App Group container, then a temp dir.
            let home = (providerConfig?["home"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                ?? FileManager.default.containerURL(
                    forSecurityApplicationGroupIdentifier: AppGroup.identifier
                )?.appendingPathComponent("mihomo").path
                ?? NSTemporaryDirectory()
            try? FileManager.default.createDirectory(
                atPath: home, withIntermediateDirectories: true)
            if let failure = self.bridge.start(
                configYaml: configYaml,
                tunFd: self.tunnelFd,
                homeDir: home
            ) {
                completionHandler(Self.error(failure))
                return
            }
            self.log.info("mihomo \(self.bridge.version, privacy: .public) started on the packet tunnel")
            completionHandler(nil)
        }
    }

    override func stopTunnel(
        with reason: NEProviderStopReason,
        completionHandler: @escaping () -> Void
    ) {
        if let failure = bridge.stop() {
            log.error("mihomo stop failed: \(failure, privacy: .public)")
        }
        completionHandler()
    }

    private static func error(_ message: String) -> NSError {
        NSError(domain: "com.clashedge.ios", code: 1, userInfo: [NSLocalizedDescriptionKey: message])
    }
}
