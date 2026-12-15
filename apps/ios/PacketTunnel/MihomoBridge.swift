import Foundation

@_silgen_name("clashedge_mihomo_start")
func clashedge_mihomo_start(
    _ configYaml: UnsafePointer<CChar>?,
    _ tunFd: Int32,
    _ homeDir: UnsafePointer<CChar>?
) -> UnsafeMutablePointer<CChar>?

@_silgen_name("clashedge_mihomo_stop")
func clashedge_mihomo_stop() -> UnsafeMutablePointer<CChar>?

@_silgen_name("clashedge_mihomo_version")
func clashedge_mihomo_version() -> UnsafeMutablePointer<CChar>?

@_silgen_name("clashedge_mihomo_is_running")
func clashedge_mihomo_is_running() -> Int32

@_silgen_name("clashedge_mihomo_free_string")
func clashedge_mihomo_free_string(_ value: UnsafeMutablePointer<CChar>?)

final class MihomoBridge {
    private var running = false

    var isRunning: Bool {
        running || clashedge_mihomo_is_running() != 0
    }

    var version: String {
        guard let result = clashedge_mihomo_version() else { return "unknown" }
        defer { clashedge_mihomo_free_string(result) }
        return String(cString: result)
    }

    func start(configYaml: String, tunFd: Int32, homeDir: String) -> String? {
        guard !running else { return "mihomo already running" }
        let result = configYaml.withCString { config in
            homeDir.withCString { home in
                clashedge_mihomo_start(config, tunFd, home)
            }
        }
        guard let result else {
            running = true
            return nil
        }
        defer { clashedge_mihomo_free_string(result) }
        return String(cString: result)
    }

    func stop() -> String? {
        guard running else { return nil }
        let result = clashedge_mihomo_stop()
        running = false
        guard let result else { return nil }
        defer { clashedge_mihomo_free_string(result) }
        return String(cString: result)
    }
}
