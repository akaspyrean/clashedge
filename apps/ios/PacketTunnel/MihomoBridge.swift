import Foundation

/// C ABI of the embedded Mihomo core.
///
/// The Go core is shared with Android (`packaging/android/mihomo-wrapper`), but
/// Android consumes gomobile's generated Java class while iOS needs a
/// `c-archive` build of the same wrapper. The C symbols below are the intended
/// contract: they do NOT exist yet, so this file will not link until the
/// wrapper exports them and the archive is built on macOS. iOS forbids
/// spawning external processes, so the core must be linked into the extension.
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
