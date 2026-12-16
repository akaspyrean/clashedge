// src-tauri/src/util/autostart.rs
//! Windows 注册表自启动管理
//!
//! 自启动值固定为 `"<launcher>\ClashEdge.exe" --clash-edge-autostart`：
//! - 参考包 参考包启动器布局：launcher = 包根 `ClashEdge.exe`（负责设置
//!   `CLASH_EDGE_DATA_DIR`/`HOME`/`APPDATA` 并拉起内层应用）；
//! - 原生便携布局：launcher = 应用本体自身。
//!
//! `repair_autostart` 会在便携包移动/改名后把 Run 键路径自愈重写为当前位置。
//!
//! 写注册表 `HKCU\...\Run` 时，值固定为 `"<root>\ClashEdge.exe" --clash-edge-autostart`。
//! 同时还维护 `HKCU\...\Explorer\StartupApproved\Run`（12 字节 REG_BINARY，
//! 首字节 0x02=启用 / 0x03=禁用）——Windows 启动管理器会用 StartupApproved
//! 覆盖 Run 键的启用状态，只写 Run 键不写 StartupApproved，用户在任务管理器
//! 里禁用后再由本程序启用会失效。

use crate::util::error::{Error, Result};
#[cfg(windows)]
use std::ffi::OsString;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use winreg::enums::*;
#[cfg(windows)]
use winreg::RegKey;

#[cfg(windows)]
const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const APPROVED_KEY_PATH: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
#[cfg(windows)]
const VALUE_NAME: &str = "ClashEdge";
#[cfg(windows)]
const AUTOSTART_ARG: &str = "--clash-edge-autostart";

/// 解析注册表 Run 键的自启值，提取可执行文件路径。
///
/// 格式形如 `"<path>\ClashEdge.exe" --clash-edge-autostart`，
/// 需去除外层引号并取第一个空格分隔的 token（可执行文件路径）。
/// 裸路径含空格时只取第一个 token（Windows Run 键对含空格路径必须加引号，
/// 因此未加引号的裸路径视为异常数据，能做多好做多好）。
/// 返回 `None` 表示值不是合法的引导路径（空、空引号、引号未闭合）。
pub fn parse_launcher_path(value: &std::ffi::OsStr) -> Option<PathBuf> {
    let s = value.to_string_lossy();
    let s = s.trim();

    if let Some(stripped) = s.strip_prefix('"') {
        // 引号未闭合 → 非法，不猜测
        let inner_end = stripped.find('"')?;
        let inner = &stripped[..inner_end];
        if inner.is_empty() {
            return None;
        }
        return Some(PathBuf::from(inner));
    }

    let token = s.split_whitespace().next()?;
    if token.is_empty() {
        return None;
    }
    Some(PathBuf::from(token))
}

#[cfg(windows)]
fn paths_equal(a: &Path, b: &Path) -> bool {
    if a.to_string_lossy()
        .eq_ignore_ascii_case(&b.to_string_lossy())
    {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

#[cfg(windows)]
pub fn repair_autostart() -> Result<()> {
    use crate::util::paths;
    if !paths::is_portable_mode() {
        return Ok(());
    }

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let run = match hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_READ | KEY_WRITE) {
        Ok(k) => k,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Error::Io(e)),
    };

    let value: OsString = match run.get_value(VALUE_NAME) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Error::Io(e)),
    };

    let stored = match parse_launcher_path(&value) {
        Some(p) => p,
        None => return Ok(()),
    };

    let launcher = root_launcher_path();

    if paths_equal(&stored, &launcher) {
        return Ok(());
    }

    tracing::info!(
        "Repairing autostart path: stored {:?} -> launcher {:?}",
        stored,
        launcher
    );
    let new_value = format!("\"{}\" {}", launcher.display(), AUTOSTART_ARG);
    run.set_value(VALUE_NAME, &new_value)?;

    // 注意：**不**触碰 StartupApproved。任务管理器里用户对「ClashEdge」的启用/禁用
    // 状态按值名存储在 StartupApproved\Run（REG_BINARY，不含启动路径），与 Run 值
    // 的路径内容无关；只重写路径不会改变该开关，用户手动关闭的自启不会被重新打开。

    Ok(())
}

/// 获取根启动器路径（开机自启 Run 键应指向它，而不是内层应用 exe）。
///
/// - 参考包 参考包启动器布局（`CLASH_EDGE_DATA_DIR` 已设置，包根 `Data/` 的父目录
///   存在 `ClashEdge.exe`）：返回包根 `<root>\ClashEdge.exe`。开机自启时必须走
///   启动器，否则 `CLASH_EDGE_DATA_DIR`/`HOME`/`APPDATA` 不会被设置，内层 exe
///   会误判数据目录。
/// - 原生便携布局（`App/portable.dat`，exe 自身就是应用本体）：返回 exe 自身。
/// - 非便携模式：返回 exe 自身。
#[cfg(windows)]
fn root_launcher_path() -> PathBuf {
    use crate::util::paths;
    if let Some(root) = paths::portable_root() {
        let launcher = root.join("ClashEdge.exe");
        if launcher.exists() {
            return launcher;
        }
    }
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("ClashEdge.exe"))
}

/// 读取启动批准状态。
/// 返回 `None` 表示没有 StartupApproved 记录（视为未受覆盖）。
/// 返回 `Some(true)` = 已批准（首字节 0x02）；`Some(false)` = 被用户禁用（0x03）。
#[cfg(windows)]
fn approved_state() -> Option<bool> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let approved = hkcu
        .open_subkey_with_flags(APPROVED_KEY_PATH, KEY_READ)
        .ok()?;
    let raw = approved.get_raw_value(VALUE_NAME).ok()?;
    let first = raw.bytes.first().copied()?;
    Some(first == 0x02)
}

#[cfg(windows)]
pub fn get_autostart() -> Result<bool> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let run = match hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_READ) {
        Ok(k) => k,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(Error::Io(e)),
    };
    // 值不存在 = 未开启（默认状态 / 关闭自启后）。不能把 NotFound 当错误上抛：
    // 托盘的切换处理用 `!get_autostart()?`，否则未开启时永远无法从托盘开启。
    let value: OsString = match run.get_value(VALUE_NAME) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(Error::Io(e)),
    };
    if !value.to_string_lossy().contains(AUTOSTART_ARG) {
        return Ok(false);
    }
    if let Some(approved) = approved_state() {
        return Ok(approved);
    }
    Ok(true)
}

/// 写入 StartupApproved 状态（12 字节 REG_BINARY，首字节 0x02 启用 / 0x03 禁用）。
#[cfg(windows)]
fn set_approved_state(enable: bool) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (approved, _) = hkcu.create_subkey(APPROVED_KEY_PATH)?;
    let mut bytes = [0u8; 12];
    bytes[0] = if enable { 0x02 } else { 0x03 };
    let value = winreg::RegValue {
        bytes: std::borrow::Cow::Owned(bytes.to_vec()),
        vtype: REG_BINARY,
    };
    approved.set_raw_value(VALUE_NAME, &value)?;
    Ok(())
}

#[cfg(windows)]
pub fn set_autostart(enable: bool) -> Result<()> {
    let launcher = root_launcher_path();
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let run = hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_READ | KEY_WRITE)?;

    if enable {
        let value = format!("\"{}\" {}", launcher.display(), AUTOSTART_ARG);
        run.set_value(VALUE_NAME, &value)?;
        set_approved_state(true)?;
        tracing::info!("Autostart enabled via {:?}", value);
    } else {
        match run.delete_value(VALUE_NAME) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::Io(e)),
        }
        set_approved_state(false)?;
        tracing::info!("Autostart disabled");
    }
    Ok(())
}

#[cfg(windows)]
pub fn is_light_taskbar() -> bool {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu
        .open_subkey_with_flags(
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            KEY_READ,
        )
        .ok();
    let Some(key) = key else {
        return false;
    };
    match key.get_value::<u32, _>("AppsUseLightTheme") {
        Ok(v) => v == 1,
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launcher_path(value: &str) -> Option<PathBuf> {
        parse_launcher_path(std::ffi::OsStr::new(value))
    }

    #[test]
    fn parses_quoted_path_with_args() {
        let p = launcher_path(r#""D:\Apps\ClashEdge Port\ClashEdge.exe" --clash-edge-autostart"#);
        assert_eq!(
            p,
            Some(PathBuf::from(r"D:\Apps\ClashEdge Port\ClashEdge.exe"))
        );
    }

    #[test]
    fn parses_quoted_path_with_unicode_and_spaces() {
        let p = launcher_path(r#""D:\工具\ClashEdge 便携版\ClashEdge.exe" --clash-edge-autostart"#);
        assert_eq!(
            p,
            Some(PathBuf::from(r"D:\工具\ClashEdge 便携版\ClashEdge.exe"))
        );
    }

    #[test]
    fn parses_bare_path_with_args() {
        let p = launcher_path(r"C:\Portable\ClashEdge.exe --clash-edge-autostart");
        assert_eq!(p, Some(PathBuf::from(r"C:\Portable\ClashEdge.exe")));
    }

    #[test]
    fn parses_quoted_path_trailing_quote_with_spaces() {
        // 路径含空格但带引号：必须完整解析
        let p = launcher_path(r#""D:\My Folder\ClashEdge.exe"--clash-edge-autostart"#);
        assert_eq!(p, Some(PathBuf::from(r"D:\My Folder\ClashEdge.exe")));
    }

    #[test]
    fn rejects_empty_quotes() {
        assert_eq!(launcher_path(r#""""#), None);
    }

    #[test]
    fn rejects_unclosed_quote() {
        assert_eq!(launcher_path(r#""D:\foo"#), None);
    }

    /// 回归：Run 键下不存在的值读取必须是 NotFound（get_autostart 据此返回 Ok(false)）。
    #[cfg(windows)]
    #[test]
    fn missing_run_value_reports_not_found() {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        // CI/精简用户配置下 Run 键可能不存在；此时 get_autostart 走键 NotFound 分支同样返回 Ok(false)，
        // 与「值不存在」语义一致，直接视为回归通过，避免对环境做硬性假设。
        let run = match hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_READ) {
            Ok(k) => k,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => panic!("unexpected error opening Run key: {e}"),
        };
        let r: std::io::Result<OsString> = run.get_value("ClashEdgeNoSuchValue-regression");
        assert_eq!(r.unwrap_err().kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn rejects_empty() {
        assert_eq!(launcher_path(""), None);
        assert_eq!(launcher_path("   "), None);
    }
}
// ── Non-Windows autostart: macOS LaunchAgent / Linux XDG desktop entry ─────
// Both formats point at the current executable with the same autostart flag
// the Windows Run key uses, so the shell's "--clash-edge-autostart" handling is
// identical on every platform.

/// Autostart argument shared by every platform's launcher entry.
#[cfg_attr(windows, allow(dead_code))]
pub const AUTOSTART_ARG_ALL: &str = "--clash-edge-autostart";

/// Minimal XML text escaping for a plist string.
#[cfg_attr(windows, allow(dead_code))]
pub fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// macOS LaunchAgent property list (pure; unit-tested on every host).
#[cfg_attr(windows, allow(dead_code))]
pub fn launch_agent_plist(exe: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.clashedge.portable</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>{}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#,
        xml_escape(&exe.to_string_lossy()),
        AUTOSTART_ARG_ALL
    )
}

/// Linux XDG autostart desktop entry (pure; unit-tested on every host).
#[cfg_attr(windows, allow(dead_code))]
pub fn xdg_desktop_entry(exe: &Path) -> String {
    // Desktop entries are double-quoted; backslash and quote are escaped.
    let exec = exe
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!(
        "[Desktop Entry]\nType=Application\nName=ClashEdge\nExec=\"{exec}\" {AUTOSTART_ARG_ALL}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

/// Where this platform stores the autostart entry.
#[cfg(not(windows))]
fn autostart_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join("Library/LaunchAgents/com.clashedge.portable.plist"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(base.join("autostart/clashedge.desktop"))
    }
}

/// The entry content for this platform.
#[cfg(not(windows))]
fn autostart_content(exe: &Path) -> String {
    #[cfg(target_os = "macos")]
    {
        launch_agent_plist(exe)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        xdg_desktop_entry(exe)
    }
}

#[cfg(not(windows))]
pub fn repair_autostart() -> Result<()> {
    // Only rewrite an enabled entry whose recorded path no longer matches.
    let Some(path) = autostart_path() else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(Error::Io)?;
    let expected = autostart_content(&exe);
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    if current != expected {
        std::fs::write(&path, expected).map_err(Error::Io)?;
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn get_autostart() -> Result<bool> {
    Ok(autostart_path().is_some_and(|path| path.is_file()))
}

#[cfg(not(windows))]
pub fn set_autostart(enable: bool) -> Result<()> {
    let path = autostart_path().ok_or_else(|| {
        Error::Other("cannot resolve the autostart directory (HOME unset)".to_string())
    })?;
    if !enable {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::Io(e)),
        }
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(Error::Io)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(Error::Io)?;
    }
    std::fs::write(&path, autostart_content(&exe)).map_err(Error::Io)
}

#[cfg(not(windows))]
pub fn is_light_taskbar() -> bool {
    false
}

#[cfg(test)]
mod cross_platform_tests {
    use super::*;

    #[test]
    fn launch_agent_plist_escapes_and_names_the_exe() {
        let plist = launch_agent_plist(Path::new("/Applications/A & B/ClashEdge"));
        assert!(plist.contains("<string>/Applications/A &amp; B/ClashEdge</string>"));
        assert!(plist.contains("<string>--clash-edge-autostart</string>"));
        assert!(plist.starts_with("<?xml"));
        assert!(plist.trim_end().ends_with("</plist>"));
    }

    #[test]
    fn xdg_entry_quotes_exec_and_escapes() {
        let entry = xdg_desktop_entry(Path::new(r#"/opt/My "App"/ClashEdge"#));
        assert!(entry.starts_with("[Desktop Entry]\n"));
        assert!(entry.contains(r#"Exec="/opt/My \"App\"/ClashEdge" --clash-edge-autostart"#));
        assert!(entry.contains("X-GNOME-Autostart-enabled=true"));
    }

    #[test]
    fn xml_escape_covers_markup_characters() {
        assert_eq!(xml_escape("a&b<c>d\"e"), "a&amp;b&lt;c&gt;d&quot;e");
    }
}
