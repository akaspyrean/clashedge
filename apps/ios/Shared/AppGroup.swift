import Foundation

enum AppGroup {
    static let identifier = "group.com.clashedge.ios"

    static var defaults: UserDefaults {
        guard let defaults = UserDefaults(suiteName: identifier) else {
            fatalError("App Group \(identifier) is not configured; check entitlements")
        }
        return defaults
    }

    private static let runtimeConfigKey = "runtime_config_yaml"
    private static let controllerPortKey = "controller_port"
    private static let controllerSecretKey = "controller_secret"

    static var runtimeConfig: String? {
        get { defaults.string(forKey: runtimeConfigKey) }
        set { defaults.set(newValue, forKey: runtimeConfigKey) }
    }

    static var controllerPort: Int {
        get { defaults.integer(forKey: controllerPortKey) }
        set { defaults.set(newValue, forKey: controllerPortKey) }
    }

    static var controllerSecret: String? {
        get { defaults.string(forKey: controllerSecretKey) }
        set { defaults.set(newValue, forKey: controllerSecretKey) }
    }
}
