import Foundation

/// C ABI of the embedded Mihomo core (gomobile `c-archive` build).
///
/// Symbols mirror `apps/android/mihomo-wrapper/wrapper.go` so both mobile
/// platforms drive the same core entry points. The Go library is linked into
/// the extension target; iOS forbids spawning external processes.
@_silgen_name("clashedge_mihomo_start")
func clashedge_mihomo_start(
    _ configYaml: UnsafePointer<CChar>?,
    _ tunFd: Int32,
    _ homeDir: UnsafePointer<CChar>?
) -> UnsafeMutablePointer<CChar>?

@_silgen_name("clashedge_mihomo_stop")
func clashedge_mihomo_stop() -> UnsafeMutablePointer<CChar>?

@_silgen_name("clashedge_mihomo_free_string")
func clashedge_mihomo_free_string(_ value: UnsafeMutablePointer<CChar>?)

/// Thin Swift owner of the core lifecycle. Returns nil on success or an error
/// message produced by the core.
final class MihomoBridge {
    private var running = false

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
