use serde::{Deserialize, Serialize};

use crate::util::error::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct SystemProxyConfig {
    pub enabled: bool,
    pub address: String,
    pub bypass_list: Vec<String>,
    #[serde(default)]
    pub auto_config_url: Option<String>,
}

const KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

/// ClashEdge 接管期间写入 Windows 的完整、可比较状态。
///
/// ownership 判定必须比较完整状态，而不只是 `ProxyServer`。这样用户或其他软件
/// 在运行期间修改 ProxyOverride / PAC 后，退出路径也会认定 ownership 已丢失，
/// 不会覆盖对方的后续修改。
pub fn managed_proxy_config(mixed_port: u16) -> SystemProxyConfig {
    SystemProxyConfig {
        enabled: true,
        address: format!("127.0.0.1:{}", mixed_port),
        bypass_list: vec![
            "<local>".to_string(),
            "127.0.0.1".to_string(),
            "localhost".to_string(),
            "*.tauri.localhost".to_string(),
        ],
        auto_config_url: None,
    }
}

pub fn disabled_proxy_config() -> SystemProxyConfig {
    SystemProxyConfig {
        enabled: false,
        address: String::new(),
        bypass_list: Vec::new(),
        auto_config_url: None,
    }
}

const BYPASS_SEPARATOR: &str = ";";

fn join_bypass_list(bypass_list: &[String]) -> String {
    bypass_list.join(BYPASS_SEPARATOR)
}

fn parse_bypass_list(raw: &str) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split([';', ','])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// 打开 Internet Settings 注册表键。
/// 必须带 KEY_WRITE：winreg 0.11 的 `open_subkey` 默认只以 KEY_READ 打开，
/// 之后 `set_value` 会因拒绝访问（ERROR_ACCESS_DENIED / error 5）失败，
/// 这正是"系统代理"开关报 error 5 的根因。
#[cfg(windows)]
fn open_key() -> Result<winreg::RegKey> {
    open_key_at(KEY_PATH)
        .map_err(|e| Error::Other(format!("Failed to open registry key {}: {}", KEY_PATH, e)))
}

#[cfg(windows)]
fn open_key_at(subkey: &str) -> Result<winreg::RegKey> {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
    winreg::RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(subkey, KEY_READ | KEY_WRITE)
        .map_err(|e| Error::Other(format!("Failed to open registry key {}: {}", subkey, e)))
}

#[cfg(target_os = "windows")]
#[cfg(windows)]
fn notify_wininet_changed() {
    use windows_sys::Win32::Networking::WinInet::{
        InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
    };
    unsafe {
        let _ = InternetSetOptionW(
            std::ptr::null::<core::ffi::c_void>(),
            INTERNET_OPTION_SETTINGS_CHANGED,
            std::ptr::null::<core::ffi::c_void>(),
            0,
        );
        let _ = InternetSetOptionW(
            std::ptr::null::<core::ffi::c_void>(),
            INTERNET_OPTION_REFRESH,
            std::ptr::null::<core::ffi::c_void>(),
            0,
        );
    }
}

/// 精确恢复一份已经持久化的 Windows 代理快照。
///
/// 该函数会写回 ProxyServer、ProxyOverride、ProxyEnable 与 AutoConfigURL 的完整
/// 状态（快照无 PAC 时会删除 AutoConfigURL）。它只能由已经确认 ownership 的
/// journal 路径调用；普通“关闭”不能用它覆盖未知的用户状态。
#[cfg(windows)]
pub fn restore_system_proxy(snapshot: &SystemProxyConfig) -> Result<()> {
    let key = open_key()?;
    restore_to_key(&key, snapshot)
}

#[cfg(windows)]
fn apply_to_key(
    key: &winreg::RegKey,
    enabled: bool,
    address: &str,
    bypass_list: &[String],
    auto_config_url: Option<&str>,
) -> Result<()> {
    if enabled {
        // 先删 AutoConfigURL：PAC 与静态代理并存时 WinINet 行为不确定，
        // 接管期间必须保证只有我们的静态代理生效。
        let _ = key.delete_value("AutoConfigURL");
        key.set_value("ProxyServer", &address)
            .map_err(|e| Error::Other(format!("Failed to set ProxyServer: {}", e)))?;
        let bypass_str = join_bypass_list(bypass_list);
        key.set_value("ProxyOverride", &bypass_str)
            .map_err(|e| Error::Other(format!("Failed to set ProxyOverride: {}", e)))?;
        key.set_value("ProxyEnable", &1u32)
            .map_err(|e| Error::Other(format!("Failed to enable ProxyEnable: {}", e)))?;
    } else {
        key.set_value("ProxyEnable", &0u32)
            .map_err(|e| Error::Other(format!("Failed to clear ProxyEnable: {}", e)))?;
        if let Some(url) = auto_config_url {
            key.set_value("AutoConfigURL", &url)
                .map_err(|e| Error::Other(format!("Failed to restore AutoConfigURL: {}", e)))?;
        }
    }

    #[cfg(target_os = "windows")]
    notify_wininet_changed();

    Ok(())
}

#[cfg(windows)]
pub fn disable_system_proxy() -> Result<()> {
    let key = open_key()?;
    apply_to_key(&key, false, "", &[], None)
}

#[cfg(windows)]
fn restore_to_key(key: &winreg::RegKey, snapshot: &SystemProxyConfig) -> Result<()> {
    key.set_value("ProxyServer", &snapshot.address)
        .map_err(|e| Error::Other(format!("Failed to restore ProxyServer: {}", e)))?;
    key.set_value("ProxyOverride", &join_bypass_list(&snapshot.bypass_list))
        .map_err(|e| Error::Other(format!("Failed to restore ProxyOverride: {}", e)))?;
    match snapshot.auto_config_url.as_deref() {
        Some(url) => key
            .set_value("AutoConfigURL", &url)
            .map_err(|e| Error::Other(format!("Failed to restore AutoConfigURL: {}", e)))?,
        None => {
            let _ = key.delete_value("AutoConfigURL");
        }
    }
    key.set_value("ProxyEnable", &u32::from(snapshot.enabled))
        .map_err(|e| Error::Other(format!("Failed to restore ProxyEnable: {}", e)))?;

    #[cfg(target_os = "windows")]
    notify_wininet_changed();
    Ok(())
}

#[cfg(windows)]
pub fn get_system_proxy() -> Result<SystemProxyConfig> {
    let key = open_key()?;
    read_from_key(&key)
}

#[cfg(windows)]
fn read_from_key(key: &winreg::RegKey) -> Result<SystemProxyConfig> {
    let enabled: u32 = key.get_value("ProxyEnable").unwrap_or(0);
    let address: String = key.get_value("ProxyServer").unwrap_or_default();
    let bypass: String = key.get_value("ProxyOverride").unwrap_or_default();
    let auto_config_url: Option<String> = key.get_value("AutoConfigURL").ok();

    let bypass_list: Vec<String> = parse_bypass_list(&bypass);

    Ok(SystemProxyConfig {
        enabled: enabled == 1,
        address,
        bypass_list,
        auto_config_url,
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn test_system_proxy_config_roundtrip() {
        let config = SystemProxyConfig {
            enabled: true,
            address: "127.0.0.1:7890".to_string(),
            bypass_list: vec!["<local>".to_string(), "192.168.0.0/16".to_string()],
            auto_config_url: Some("http://127.0.0.1:1080/pac".to_string()),
        };

        let serialized = serde_json::to_string(&config).unwrap();
        let deserialized: SystemProxyConfig = serde_json::from_str(&serialized).unwrap();

        assert!(deserialized.enabled);
        assert_eq!(deserialized.address, "127.0.0.1:7890");
        assert!(deserialized.bypass_list.contains(&"<local>".to_string()));
        assert_eq!(
            deserialized.auto_config_url.as_deref(),
            Some("http://127.0.0.1:1080/pac")
        );
    }

    #[test]
    fn test_legacy_journal_json_with_enable_loopback_still_deserializes() {
        // 旧版本 journal 里存有已移除的 enable_loopback 字段：
        // serde 默认忽略未知字段，旧 JSON 必须继续可反序列化。
        let legacy = r#"{
            "enabled": false,
            "address": "",
            "bypass-list": [],
            "auto-config-url": null,
            "enable_loopback": true
        }"#;
        let config: SystemProxyConfig = serde_json::from_str(legacy).unwrap();
        assert!(!config.enabled);
        assert!(config.auto_config_url.is_none());
    }

    #[test]
    fn test_missing_auto_config_url_defaults_to_none() {
        // 旧快照没有 auto-config-url 键 → #[serde(default)] 容错为 None
        let legacy = r#"{ "enabled": true, "address": "1.2.3.4:8080", "bypass-list": ["a"] }"#;
        let config: SystemProxyConfig = serde_json::from_str(legacy).unwrap();
        assert!(config.auto_config_url.is_none());
    }

    #[test]
    fn test_override_bypass_join() {
        let bypass = ["<local>".to_string(), "lan".to_string()];
        assert_eq!(join_bypass_list(&bypass), "<local>;lan");
    }

    // A：新写入的 ProxyOverride 必须统一使用标准分号分隔。
    #[test]
    fn join_bypass_list_uses_semicolon_separator() {
        let s = join_bypass_list(&[
            "<local>".to_string(),
            "127.0.0.1".to_string(),
            "localhost".to_string(),
            "*.tauri.localhost".to_string(),
        ]);
        assert_eq!(s, "<local>;127.0.0.1;localhost;*.tauri.localhost");
    }

    // A：managed 状态的 bypass 序列化后必须是规范的分号串。
    #[test]
    fn managed_proxy_config_bypass_is_canonical_semicolon_form() {
        let cfg = managed_proxy_config(7890);
        assert_eq!(
            join_bypass_list(&cfg.bypass_list),
            "<local>;127.0.0.1;localhost;*.tauri.localhost"
        );
    }

    // A：写→读往返后 bypass_list 与写入一致（注册表层在下面的冒烟测试覆盖）。
    #[test]
    fn join_then_parse_roundtrips_bypass_list() {
        let list = vec![
            "<local>".to_string(),
            "127.0.0.1".to_string(),
            "localhost".to_string(),
            "*.tauri.localhost".to_string(),
        ];
        assert_eq!(parse_bypass_list(&join_bypass_list(&list)), list);
    }

    // B：历史遗留的逗号格式必须仍可读取。
    #[test]
    fn parse_bypass_list_reads_legacy_comma_form() {
        assert_eq!(
            parse_bypass_list("<local>,127.0.0.1,localhost"),
            vec![
                "<local>".to_string(),
                "127.0.0.1".to_string(),
                "localhost".to_string()
            ]
        );
    }

    // C：分号与逗号混合的格式必须可读取。
    #[test]
    fn parse_bypass_list_reads_mixed_separators() {
        assert_eq!(
            parse_bypass_list("<local>;127.0.0.1,localhost"),
            vec![
                "<local>".to_string(),
                "127.0.0.1".to_string(),
                "localhost".to_string()
            ]
        );
        // 反向混合同样成立。
        assert_eq!(
            parse_bypass_list("<local>,127.0.0.1;localhost"),
            vec![
                "<local>".to_string(),
                "127.0.0.1".to_string(),
                "localhost".to_string()
            ]
        );
    }

    // C：标准分号格式可读取。
    #[test]
    fn parse_bypass_list_reads_semicolon_form() {
        assert_eq!(
            parse_bypass_list("<local>;127.0.0.1;localhost;*.tauri.localhost"),
            vec![
                "<local>".to_string(),
                "127.0.0.1".to_string(),
                "localhost".to_string(),
                "*.tauri.localhost".to_string()
            ]
        );
    }

    // D：空 ProxyOverride 正常处理为空列表。
    #[test]
    fn parse_bypass_list_handles_empty_string() {
        assert!(parse_bypass_list("").is_empty());
        // 仅分隔符/空白也应被规整为空列表。
        assert!(parse_bypass_list(";,").is_empty());
        assert!(parse_bypass_list(" ; ").is_empty());
    }

    #[test]
    fn managed_proxy_config_is_the_canonical_owned_state() {
        let managed = managed_proxy_config(7890);
        assert!(managed.enabled);
        assert_eq!(managed.address, "127.0.0.1:7890");
        assert_eq!(
            managed.bypass_list,
            vec!["<local>", "127.0.0.1", "localhost", "*.tauri.localhost"]
        );
        assert!(managed.auto_config_url.is_none());
    }

    /// Windows Registry 冒烟测试：对**独立的测试子键**做真实的写→读→删，
    /// 验证 `apply_to_key` / `read_from_key` 与 winreg 的真实往返，而不是只测
    /// 纯数据结构。绝不动用户真实的 Internet Settings 键（`KEY_PATH`）。
    ///
    /// 需要 HKCU 可写（正常用户上下文即可，无需管理员）。
    /// 通过检查：写入 enabled=true→读取 enabled/address/bypass 一致；
    /// 写入 enabled=false→ProxyEnable 清 0 且 PAC 写回。
    #[test]
    fn registry_apply_and_read_roundtrip_on_test_subkey() {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};

        // 单层时间戳子键：delete_subkey_all 恰好删掉整棵测试键，不残留中间父层；
        // 并行/多次运行互不冲突。
        let subkey = format!(
            r"Software\ClashEdgeTestSysProxy-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let base = winreg::RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = base
            .create_subkey_with_flags(&subkey, KEY_READ | KEY_WRITE)
            .expect("create test subkey under HKCU");

        let baseline = read_from_key(&key).expect("read baseline from empty test subkey");
        assert!(!baseline.enabled, "fresh subkey must not be enabled");
        assert!(baseline.auto_config_url.is_none());

        // 1. 写入 enabled=true：ProxyServer / ProxyOverride / ProxyEnable=1
        apply_to_key(
            &key,
            true,
            "127.0.0.1:7890",
            &["<local>".to_string(), "localhost".to_string()],
            None,
        )
        .expect("apply enabled");
        // A：写入的 ProxyOverride 原始值必须使用标准分号，而非历史逗号。
        let raw_override: String = key
            .get_value("ProxyOverride")
            .expect("read raw ProxyOverride");
        assert_eq!(raw_override, "<local>;localhost");
        let enabled = read_from_key(&key).expect("read enabled");
        assert!(enabled.enabled);
        assert_eq!(enabled.address, "127.0.0.1:7890");
        assert_eq!(
            enabled.bypass_list,
            vec!["<local>".to_string(), "localhost".to_string()]
        );

        // 精确快照恢复必须把全部字段（包括 disabled 状态下的静态值和 PAC）写回。
        let exact = SystemProxyConfig {
            enabled: false,
            address: "10.0.0.5:8080".to_string(),
            bypass_list: vec!["intranet.example".to_string()],
            auto_config_url: Some("http://pac.example/proxy.pac".to_string()),
        };
        restore_to_key(&key, &exact).expect("restore exact snapshot");
        assert_eq!(read_from_key(&key).unwrap(), exact);

        // 无 PAC 快照必须删除接管/外部操作残留的 AutoConfigURL。
        let no_pac = disabled_proxy_config();
        restore_to_key(&key, &no_pac).expect("restore snapshot without PAC");
        assert_eq!(read_from_key(&key).unwrap(), no_pac);

        // 2. 写入 enabled=false 且带原 PAC：ProxyEnable=0 + AutoConfigURL 写回
        apply_to_key(&key, false, "", &[], Some("http://127.0.0.1:1080/pac"))
            .expect("apply disabled with pac");
        let disabled = read_from_key(&key).expect("read disabled");
        assert!(!disabled.enabled);
        assert_eq!(
            disabled.auto_config_url.as_deref(),
            Some("http://127.0.0.1:1080/pac")
        );

        // 3. 写入 enabled=false 且无 PAC：ProxyEnable 清 0。AutoConfigURL 保持
        //    上一步写入的值不变——apply_to_key 的语义是「调用方无 PAC 快照时
        //    不碰注册表里可能存在的其他值」，因此第 2 步写入的 PAC 应保留。
        apply_to_key(&key, false, "", &[], None).expect("apply disabled no pac");
        let cleared = read_from_key(&key).expect("read cleared");
        assert!(!cleared.enabled);
        assert_eq!(
            cleared.auto_config_url.as_deref(),
            Some("http://127.0.0.1:1080/pac"),
            "disable without PAC snapshot must not clobber existing AutoConfigURL"
        );

        // 清理：先释放 key 句柄再删除子键——Windows 上不能删除仍被句柄占用的键，
        // winreg 的 delete_subkey_all 在句柄未 drop 时会静默失败导致测试子键泄漏。
        // 用 expect 断言删除成功，泄漏即测试失败。
        drop(key);
        base.delete_subkey_all(&subkey)
            .expect("test subkey must be removed to avoid leaking into HKCU");
    }
}
// ── Non-Windows: macOS (scutil/networksetup) and Linux (GNOME gsettings) ───

/// Parse `scutil --proxy` output into a snapshot (pure; unit-tested).
/// Example lines: `HTTPEnable : 1`, `HTTPProxy : 127.0.0.1`, `HTTPPort : 7890`.
#[cfg_attr(windows, allow(dead_code))]
pub fn parse_scutil_proxy(text: &str) -> SystemProxyConfig {
    let mut enabled = false;
    let mut host = String::new();
    let mut port = String::new();
    let mut bypass = Vec::new();
    let mut in_exceptions = false;
    for line in text.lines() {
        let line = line.trim();
        if in_exceptions {
            if line.starts_with('}') {
                in_exceptions = false;
            } else if let Some((_, value)) = line.split_once(':') {
                let value = value.trim().trim_matches('"');
                if !value.is_empty() {
                    bypass.push(value.to_string());
                }
            }
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "HTTPEnable" | "HTTPSEnable" => {
                if value == "1" {
                    enabled = true;
                }
            }
            "HTTPProxy" | "HTTPSProxy" => {
                if host.is_empty() {
                    host = value.to_string();
                }
            }
            "HTTPPort" | "HTTPSPort" => {
                if port.is_empty() {
                    port = value.to_string();
                }
            }
            "ExceptionsList" => in_exceptions = true,
            _ => {}
        }
    }
    let address = if host.is_empty() {
        String::new()
    } else if port.is_empty() {
        host
    } else {
        format!("{host}:{port}")
    };
    SystemProxyConfig {
        enabled,
        address,
        bypass_list: bypass,
        auto_config_url: None,
    }
}

/// GNOME proxy mode (`gsettings get org.gnome.system.proxy mode`) is manual/auto.
#[cfg_attr(windows, allow(dead_code))]
pub fn parse_gsettings_mode(raw: &str) -> bool {
    matches!(raw.trim().trim_matches('\''), "manual" | "auto")
}

/// Strip the single quotes GNOME gsettings prints around string values.
#[cfg_attr(windows, allow(dead_code))]
pub fn parse_gsettings_string(raw: &str) -> String {
    raw.trim().trim_matches('\'').to_string()
}

/// Map a macOS default interface to its network service name (pure).
/// `networksetup -listnetworkserviceorder` output pairs `(N) Name` headers
/// with `(Hardware Port: ..., Device: en0)` lines.
#[cfg_attr(windows, allow(dead_code))]
pub fn macos_service_for_device(order_output: &str, device: &str) -> Option<String> {
    let mut current: Option<String> = None;
    for line in order_output.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix('(') {
            if let Some((_, name)) = rest.split_once(')') {
                let name = name.trim();
                if !name.is_empty() && !line.contains("Device:") {
                    current = Some(name.to_string());
                }
            }
        }
        if line.contains(&format!("Device: {device}")) {
            return current;
        }
    }
    None
}

#[cfg(not(windows))]
mod platform_proxy {
    use super::*;

    #[cfg(target_os = "macos")]
    mod imp {
        use super::*;
        use std::process::Command;

        fn default_device() -> Option<String> {
            let out = Command::new("route")
                .args(["-n", "get", "default"])
                .output()
                .ok()?;
            let text = String::from_utf8_lossy(&out.stdout);
            text.lines().find_map(|line| {
                line.trim()
                    .strip_prefix("interface:")
                    .map(|v| v.trim().to_string())
            })
        }

        fn primary_service() -> Option<String> {
            let device = default_device()?;
            let out = Command::new("networksetup")
                .arg("-listnetworkserviceorder")
                .output()
                .ok()?;
            macos_service_for_device(&String::from_utf8_lossy(&out.stdout), &device)
        }

        fn set_state(service: &str, enabled: bool) -> Result<()> {
            for key in ["-setwebproxystate", "-setsecurewebproxystate"] {
                let status = Command::new("networksetup")
                    .args([key, service, if enabled { "on" } else { "off" }])
                    .status()
                    .map_err(Error::Io)?;
                if !status.success() {
                    return Err(Error::Other(format!("networksetup {key} {service} failed")));
                }
            }
            Ok(())
        }

        pub(super) fn read() -> Result<SystemProxyConfig> {
            let out = Command::new("scutil")
                .arg("--proxy")
                .output()
                .map_err(Error::Io)?;
            if !out.status.success() {
                return Err(Error::Other("scutil --proxy failed".to_string()));
            }
            Ok(parse_scutil_proxy(&String::from_utf8_lossy(&out.stdout)))
        }

        pub(super) fn disable() -> Result<()> {
            if let Some(service) = primary_service() {
                set_state(&service, false)?;
            }
            Ok(())
        }

        pub(super) fn restore(snapshot: &SystemProxyConfig) -> Result<()> {
            let Some(service) = primary_service() else {
                return Ok(());
            };
            if snapshot.enabled && !snapshot.address.is_empty() {
                let (host, port) = snapshot
                    .address
                    .rsplit_once(':')
                    .map(|(h, p)| (h.to_string(), p.to_string()))
                    .unwrap_or((snapshot.address.clone(), String::new()));
                for key in ["-setwebproxy", "-setsecurewebproxy"] {
                    let mut args = vec![key, service.as_str(), host.as_str()];
                    if !port.is_empty() {
                        args.push(port.as_str());
                    }
                    let status = Command::new("networksetup")
                        .args(&args)
                        .status()
                        .map_err(Error::Io)?;
                    if !status.success() {
                        return Err(Error::Other(format!("networksetup {key} failed")));
                    }
                }
                set_state(&service, true)
            } else {
                set_state(&service, false)
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    mod imp {
        use super::*;
        use std::process::Command;

        const SCHEMA: &str = "org.gnome.system.proxy";

        fn get(key: &str) -> Option<String> {
            let out = Command::new("gsettings")
                .args(["get", SCHEMA, key])
                .output()
                .ok()?;
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        }

        fn set(key: &str, value: &str) -> Result<()> {
            let status = Command::new("gsettings")
                .args(["set", SCHEMA, key, value])
                .status()
                .map_err(Error::Io)?;
            if !status.success() {
                return Err(Error::Other(format!("gsettings set {SCHEMA} {key} failed")));
            }
            Ok(())
        }

        pub(super) fn read() -> Result<SystemProxyConfig> {
            let enabled = get("mode")
                .map(|raw| parse_gsettings_mode(&raw))
                .unwrap_or(false);
            let host = get("http host")
                .map(|raw| parse_gsettings_string(&raw))
                .unwrap_or_default();
            let port = get("http port").unwrap_or_default();
            let address = if host.is_empty() {
                String::new()
            } else {
                format!("{host}:{port}")
            };
            Ok(SystemProxyConfig {
                enabled,
                address,
                bypass_list: Vec::new(),
                auto_config_url: None,
            })
        }

        pub(super) fn disable() -> Result<()> {
            set("mode", "none")
        }

        pub(super) fn restore(snapshot: &SystemProxyConfig) -> Result<()> {
            if snapshot.enabled && !snapshot.address.is_empty() {
                let (host, port) = snapshot
                    .address
                    .rsplit_once(':')
                    .map(|(h, p)| (h.to_string(), p.to_string()))
                    .unwrap_or((snapshot.address.clone(), String::new()));
                if !port.is_empty() {
                    for key in ["http port", "https port"] {
                        set(key, &port)?;
                    }
                }
                for key in ["http host", "https host"] {
                    set(key, &format!("'{host}'"))?;
                }
                set("mode", "manual")
            } else {
                set("mode", "none")
            }
        }
    }

    pub(super) fn read() -> Result<SystemProxyConfig> {
        imp::read()
    }
    pub(super) fn disable() -> Result<()> {
        imp::disable()
    }
    pub(super) fn restore(snapshot: &SystemProxyConfig) -> Result<()> {
        imp::restore(snapshot)
    }
}

#[cfg(not(windows))]
pub fn get_system_proxy() -> Result<SystemProxyConfig> {
    platform_proxy::read()
}

#[cfg(not(windows))]
pub fn disable_system_proxy() -> Result<()> {
    platform_proxy::disable()
}

#[cfg(not(windows))]
pub fn restore_system_proxy(snapshot: &SystemProxyConfig) -> Result<()> {
    platform_proxy::restore(snapshot)
}

#[cfg(test)]
mod cross_platform_tests {
    use super::*;

    #[test]
    fn scutil_parser_reads_http_proxy_and_exceptions() {
        let text = "<dictionary> {\n  HTTPEnable : 1\n  HTTPPort : 7890\n  HTTPProxy : 127.0.0.1\n  ExceptionsList : <array> {\n    0 : localhost\n    1 : *.local\n  }\n}\n";
        let config = parse_scutil_proxy(text);
        assert!(config.enabled);
        assert_eq!(config.address, "127.0.0.1:7890");
        assert_eq!(config.bypass_list, vec!["localhost", "*.local"]);
    }

    #[test]
    fn scutil_parser_handles_disabled() {
        let config = parse_scutil_proxy("HTTPEnable : 0\nHTTPProxy : 127.0.0.1\n");
        assert!(!config.enabled);
    }

    #[test]
    fn gsettings_parsers() {
        assert!(parse_gsettings_mode("'manual'\n"));
        assert!(!parse_gsettings_mode("'none'\n"));
        assert_eq!(parse_gsettings_string("'127.0.0.1'"), "127.0.0.1");
    }

    #[test]
    fn macos_service_mapping() {
        let order = "(1) Wi-Fi\n(Hardware Port: Wi-Fi, Device: en0)\n\n(2) USB 10/100/1000 LAN\n(Hardware Port: Ethernet, Device: en5)\n";
        assert_eq!(
            macos_service_for_device(order, "en0").as_deref(),
            Some("Wi-Fi")
        );
        assert_eq!(
            macos_service_for_device(order, "en5").as_deref(),
            Some("USB 10/100/1000 LAN")
        );
        assert_eq!(macos_service_for_device(order, "en9"), None);
    }
}
