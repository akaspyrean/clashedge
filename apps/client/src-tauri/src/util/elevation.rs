use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::util::error::{Error, Result};

#[cfg(windows)]
pub fn is_elevated() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation: TOKEN_ELEVATION = std::mem::zeroed();
        let mut size: u32 = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut _ as *mut _,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        ) != 0;
        CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

#[cfg_attr(windows, allow(dead_code))]
pub fn parse_uid(raw: &str) -> Option<u32> {
    raw.trim().parse().ok()
}

#[cfg_attr(windows, allow(dead_code))]
pub const CAP_NET_ADMIN_BIT: u32 = 12;

#[cfg_attr(windows, allow(dead_code))]
pub fn has_cap_net_admin(cap_eff_hex: &str) -> bool {
    u64::from_str_radix(cap_eff_hex.trim(), 16)
        .map(|mask| mask & (1 << CAP_NET_ADMIN_BIT) != 0)
        .unwrap_or(false)
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    let root = std::process::Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| parse_uid(&String::from_utf8_lossy(&out.stdout)))
        .map(|uid| uid == 0)
        .unwrap_or(false);
    if root {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        let cap_eff = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|status| {
                status
                    .lines()
                    .find_map(|line| line.strip_prefix("CapEff:").map(|v| v.trim().to_string()))
            });
        if let Some(mask) = cap_eff {
            return has_cap_net_admin(&mask);
        }
    }
    false
}

/// 提权重启时携带的数据目录参数前缀（`--clash-edge-data-dir=`）。
///
/// **便携数据目录必须显式透传**：参考包 参考包启动器靠 `CLASH_EDGE_DATA_DIR`
/// （以及 `HOME`/`APPDATA`/`LOCALAPPDATA`）把内层应用的数据目录指向包根
/// `Data/`。`ShellExecuteExW("runas")` 走 shell 提权，**不会**可靠继承当前
/// 进程的环境块；若不显式携带，新实例会退化成“安装版”判定、写到
/// `%APPDATA%`，表现为**配置与订阅全部丢失**（原 `Data/` 仍在，只是没被读到）。
pub const RELAUNCH_DATA_DIR_ARG: &str = "--clash-edge-data-dir=";
const RELAUNCH_IMAGE_ARG: &str = "--clash-edge-elevated-image=";
const RELAUNCH_CREATION_TIME_ARG: &str = "--clash-edge-elevated-created=";
static RELAUNCH_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

fn normalize_data_dir(path: &Path) -> PathBuf {
    path.components()
        .fold(PathBuf::new(), |mut normalized, component| {
            normalized.push(component.as_os_str());
            normalized
        })
}

fn quote_windows_arg(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    let mut backslashes = 0usize;
    for ch in value.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                quoted.push(ch);
                backslashes = 0;
            }
        }
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

#[cfg(windows)]
pub fn relaunch_elevated(enable_tun: bool, data_dir: Option<&std::path::Path>) -> Result<()> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_CANCELLED};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let pid = std::process::id();
    let identity = crate::util::process::process_identity(pid)
        .ok_or_else(|| Error::Other(format!("无法查询当前进程身份（PID {pid}）")))?;
    let exe =
        std::env::current_exe().map_err(|e| Error::Other(format!("无法定位可执行文件：{e}")))?;
    let mut params = format!("--clash-edge-elevated-relaunch={pid}");
    if enable_tun {
        params.push_str(" --clash-edge-enable-tun");
    }
    params.push(' ');
    params.push_str(RELAUNCH_IMAGE_ARG);
    params.push_str(&quote_windows_arg(&identity.image_path.to_string_lossy()));
    params.push(' ');
    params.push_str(RELAUNCH_CREATION_TIME_ARG);
    params.push_str(&identity.creation_time.to_string());
    if let Some(dir) = data_dir {
        params.push(' ');
        let dir = normalize_data_dir(dir);
        params.push_str(&quote_windows_arg(&format!(
            "{}{}",
            RELAUNCH_DATA_DIR_ARG,
            dir.to_string_lossy()
        )));
    }
    let w = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let verb = w("runas");
    let file = w(&exe.to_string_lossy());
    let args = w(&params);

    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = args.as_ptr();
    info.nShow = SW_SHOWNORMAL;

    // SAFETY: 各 UTF-16 缓冲区在本作用域内保持存活；结构体已零初始化并填齐必需字段。
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let err = unsafe { GetLastError() };
        return Err(Error::Other(if err == ERROR_CANCELLED {
            "已取消管理员授权，未重启。".to_string()
        } else {
            format!("以管理员身份启动失败（Windows 错误 {err}）。")
        }));
    }
    Ok(())
}

#[cfg_attr(windows, allow(dead_code))]
pub fn shell_quote(value: &str) -> String {
    let safe = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@".contains(c));
    if safe {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

#[cfg_attr(windows, allow(dead_code))]
pub fn elevated_command(exe: &std::path::Path, args: &[String]) -> String {
    let mut parts = vec![shell_quote(&exe.to_string_lossy())];
    parts.extend(args.iter().map(|a| shell_quote(a)));
    parts.join(" ")
}

#[cfg_attr(windows, allow(dead_code))]
pub fn apple_script_literal(command: &str) -> String {
    format!("\"{}\"", command.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg_attr(windows, allow(dead_code))]
fn relaunch_args(enable_tun: bool, data_dir: Option<&std::path::Path>) -> Vec<String> {
    let mut args = Vec::new();
    if enable_tun {
        args.push("--clash-edge-enable-tun".to_string());
    }
    if let Some(dir) = data_dir {
        args.push(format!("{}{}", RELAUNCH_DATA_DIR_ARG, dir.display()));
    }
    args
}

#[cfg(not(windows))]
pub fn relaunch_elevated(enable_tun: bool, data_dir: Option<&std::path::Path>) -> Result<()> {
    let exe = std::env::current_exe().map_err(Error::Io)?;
    let args = relaunch_args(enable_tun, data_dir);

    #[cfg(target_os = "macos")]
    {
        let command = elevated_command(&exe, &args);
        let script = format!(
            "do shell script {} with administrator privileges",
            apple_script_literal(&command)
        );
        let status = std::process::Command::new("osascript")
            .args(["-e", &script])
            .status()
            .map_err(Error::Io)?;
        if !status.success() {
            return Err(Error::Other("已取消管理员授权，未重启。".to_string()));
        }
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let status = std::process::Command::new("pkexec")
            .arg(&exe)
            .args(&args)
            .status()
            .map_err(|e| Error::Other(format!("无法启动 pkexec 提权（{e}）；请以 root 运行")))?;
        if !status.success() {
            return Err(Error::Other("已取消授权，未重启。".to_string()));
        }
        Ok(())
    }
}

pub fn apply_relaunch_data_dir() {
    let raw =
        std::env::args().find_map(|a| a.strip_prefix(RELAUNCH_DATA_DIR_ARG).map(|s| s.to_string()));
    let Some(raw) = raw else {
        return;
    };
    if raw.is_empty() {
        return;
    }
    let dir = PathBuf::from(&raw);
    if !dir.is_absolute() {
        return;
    }
    let _ = RELAUNCH_DATA_DIR.set(normalize_data_dir(&dir));
}

pub fn relaunch_data_dir() -> Option<&'static Path> {
    RELAUNCH_DATA_DIR.get().map(PathBuf::as_path)
}

#[cfg(windows)]
pub fn wait_for_previous_instance() {
    let pid = std::env::args().find_map(|a| {
        a.strip_prefix("--clash-edge-elevated-relaunch=")
            .and_then(|p| p.parse::<u32>().ok())
    });
    let expected_image =
        std::env::args().find_map(|a| a.strip_prefix(RELAUNCH_IMAGE_ARG).map(PathBuf::from));
    let expected_creation_time = std::env::args().find_map(|a| {
        a.strip_prefix(RELAUNCH_CREATION_TIME_ARG)
            .and_then(|value| value.parse::<u64>().ok())
    });
    let (Some(pid), Some(expected_image), Some(expected_creation_time)) =
        (pid, expected_image, expected_creation_time)
    else {
        return;
    };
    for _ in 0..200 {
        if !crate::util::process::owns_pid_with_creation_time(
            pid,
            Some(expected_image.as_path()),
            expected_creation_time,
        ) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[cfg(not(windows))]
pub fn wait_for_previous_instance() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_elevated_returns_bool() {
        let _ = is_elevated();
    }

    /// 回归：提权重启必须显式携带数据目录参数。
    ///
    /// 曾经的真实故障：参考包启动器靠 `CLASH_EDGE_DATA_DIR` 指向包根 `Data/`，
    /// 而 `ShellExecuteExW("runas")` 提权不继承环境变量 → 提权实例退化成
    /// 安装版判定、写到 `%APPDATA%`，用户看到"配置与订阅全部丢失"。
    /// 本测试锁定参数名与解析规则，防止后续再引入同类问题。
    #[test]
    fn relaunch_data_dir_arg_is_parsed() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-relaunch-dir-{}-{}",
            std::process::id(),
            "relaunch"
        ));
        assert!(dir.is_absolute());
        let arg = format!("{}{}", RELAUNCH_DATA_DIR_ARG, dir.to_string_lossy());

        let parsed = arg
            .strip_prefix(RELAUNCH_DATA_DIR_ARG)
            .map(|s| s.to_string())
            .expect("arg must carry the data dir");
        assert_eq!(parsed, dir.to_string_lossy());

        // 参数前缀本身必须是稳定的 CLI 约定（启动器/文档/测试共用）
        assert_eq!(RELAUNCH_DATA_DIR_ARG, "--clash-edge-data-dir=");
    }

    #[test]
    fn windows_argument_quoting_handles_spaces_quotes_and_trailing_backslashes() {
        assert_eq!(
            quote_windows_arg(r"C:\Program Files\ClashEdge\Data\"),
            r#""C:\Program Files\ClashEdge\Data\\""#
        );
        assert_eq!(
            quote_windows_arg(r#"C:\Data\quoted"name"#),
            r#""C:\Data\quoted\"name""#
        );
        assert_eq!(quote_windows_arg(""), r#""""#);
    }

    #[cfg(windows)]
    #[test]
    fn windows_argument_quoting_round_trips_through_command_line_to_argv() {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

        for original in [
            r"C:\Program Files\ClashEdge\Data",
            r"C:\Program Files\ClashEdge\Data\",
            r#"C:\Data\quoted"name"#,
            r"C:\Data\\",
            "",
        ] {
            let command_line = format!("app.exe {}", quote_windows_arg(original));
            let wide: Vec<u16> = command_line
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut count = 0i32;
            let parsed = unsafe { CommandLineToArgvW(wide.as_ptr(), &mut count) };
            assert!(!parsed.is_null(), "CommandLineToArgvW must succeed");
            let args: Vec<String> = (0..count)
                .map(|index| unsafe {
                    let ptr = *parsed.add(index as usize);
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 {
                        len += 1;
                    }
                    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
                })
                .collect();
            unsafe {
                LocalFree(parsed.cast());
            }
            assert_eq!(args.len(), 2, "argv must contain program + one argument");
            assert_eq!(args[1], original, "quoted argument must round-trip");
        }
    }

    #[cfg(windows)]
    #[test]
    fn data_dir_normalization_strips_trailing_separators_without_dropping_root() {
        assert_eq!(
            normalize_data_dir(Path::new(r"C:\Portable Data\\\")),
            PathBuf::from(r"C:\Portable Data")
        );
        assert_eq!(normalize_data_dir(Path::new(r"C:\")), PathBuf::from(r"C:\"));
    }
}

#[cfg(test)]
mod unix_privilege_tests {
    use super::*;

    #[test]
    fn uid_parser() {
        assert_eq!(parse_uid("0\n"), Some(0));
        assert_eq!(parse_uid("1000"), Some(1000));
        assert_eq!(parse_uid("not-a-uid"), None);
    }

    #[test]
    fn capability_mask_detects_net_admin() {
        // Bit 12 set.
        assert!(has_cap_net_admin("0000000000001000"));
        // No capabilities.
        assert!(!has_cap_net_admin("0000000000000000"));
        // Invalid hex is a conservative false.
        assert!(!has_cap_net_admin("zzz"));
    }
}

#[cfg(test)]
mod relaunch_quoting_tests {
    use super::*;

    #[test]
    fn shell_quote_keeps_safe_values_and_escapes_others() {
        assert_eq!(shell_quote("/opt/app/ClashEdge"), "/opt/app/ClashEdge");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn elevated_command_joins_quoted_parts() {
        let command = elevated_command(
            std::path::Path::new("/Applications/My App/ClashEdge"),
            &["--clash-edge-enable-tun".to_string()],
        );
        assert_eq!(
            command,
            "'/Applications/My App/ClashEdge' --clash-edge-enable-tun"
        );
    }

    #[test]
    fn apple_script_literal_escapes_quotes_and_backslashes() {
        assert_eq!(
            apple_script_literal(r#"echo "hi" \ok"#),
            r#""echo \"hi\" \\ok""#
        );
    }
}
