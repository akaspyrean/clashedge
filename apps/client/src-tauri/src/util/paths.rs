use crate::util::error::{Error, Result};
use std::path::{Path, PathBuf};
use tauri::Manager;

fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    let trimmed = if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else if let Some(rest) = s.strip_prefix(r"\??\") {
        PathBuf::from(rest)
    } else if let Some(rest) = s.strip_prefix(r"\\.\") {
        PathBuf::from(rest)
    } else {
        path
    };
    trimmed
}

/// （Tauri 应用本体）。因此内层 exe 不能靠 `current_exe` 旁边的 `portable.dat`
/// 判断数据目录（它在 `App\ClashEdge\` 子目录里），必须优先读环境变量。
fn env_data_dir() -> Option<PathBuf> {
    crate::util::elevation::relaunch_data_dir()
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("CLASH_EDGE_DATA_DIR")
                .map(PathBuf::from)
                .filter(|p| !p.as_os_str().is_empty())
        })
}

fn current_exe_normalized() -> Option<PathBuf> {
    std::env::current_exe().ok().map(strip_verbatim_prefix)
}

pub fn redact_path_for_log(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if raw.is_empty() {
        return String::new();
    }
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        if home.as_os_str().is_empty() {
            return raw.to_string();
        }
        if let Ok(rest) = path.strip_prefix(&home) {
            if rest.as_os_str().is_empty() {
                return "~".to_string();
            }
            return format!("~\\{}", rest.display());
        }
        let home_str = home.to_string_lossy();
        if let Some(rest) = raw.strip_prefix(home_str.as_ref()) {
            if rest.is_empty() {
                return "~".to_string();
            }
            return format!("~\\{}", rest.trim_start_matches(['\\', '/']));
        }
    }
    raw.to_string()
}

pub fn is_portable_mode() -> bool {
    env_data_dir().is_some() || portable_indicators(current_exe_normalized().as_deref()).0
}

pub fn portable_root() -> Option<PathBuf> {
    if let Some(data) = env_data_dir() {
        return data.parent().map(|p| p.to_path_buf());
    }
    current_exe_normalized().and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
}

pub fn portable_indicators(exe_dir: Option<&Path>) -> (bool, Option<PathBuf>, bool) {
    let Some(root) = exe_dir else {
        return (false, None, false);
    };
    let app_dir = root.join("App");

    let marker = app_dir.join("portable.dat");
    if marker.exists() {
        return (true, Some(app_dir), true);
    }

    if app_dir.join("clash-edge-core.exe").exists() {
        return (true, Some(app_dir), false);
    }

    if app_dir.is_dir() {
        return (true, Some(app_dir), false);
    }

    (false, None, false)
}

pub fn get_app_data_dir(app_handle: &tauri::AppHandle) -> Result<PathBuf> {
    // 内层 exe 在 App\ClashEdge\ 子目录，无法靠自身位置推断，必须优先用环境变量。
    if let Some(dir) = env_data_dir() {
        std::fs::create_dir_all(&dir)?;
        return Ok(dir);
    }

    if is_portable_mode() {
        if let Some(root) = portable_root() {
            let path = root.join("Data");
            std::fs::create_dir_all(&path)?;
            return Ok(path);
        }
    }

    let path = app_handle.path().app_data_dir()?;
    std::fs::create_dir_all(&path)?;
    Ok(path)
}

pub fn get_resource_dir(app_handle: &tauri::AppHandle) -> Result<PathBuf> {
    let path = app_handle.path().resource_dir()?;
    Ok(path)
}

pub fn get_sidecar_dir(app_handle: &tauri::AppHandle) -> Result<PathBuf> {
    Ok(get_resource_dir(app_handle)?.join("sidecar"))
}

pub fn get_mihomo_path(app_handle: &tauri::AppHandle) -> Result<PathBuf> {
    let mut integrity_errors = Vec::new();

    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Some(exe_dir) =
        current_exe_normalized().and_then(|e| e.parent().map(|p| p.to_path_buf()))
    {
        candidates.push(exe_dir.join("sidecar").join("mihomo-win64.exe"));
        candidates.push(exe_dir.join("sidecar").join("clash-edge-core.exe"));
    }

    if is_portable_mode() {
        if let Some(root) = portable_root() {
            candidates.push(root.join("App").join("clash-edge-core.exe"));
            candidates.push(root.join("App").join("mihomo-win64.exe"));
        }
    }

    if let Ok(sidecar_dir) = get_sidecar_dir(app_handle) {
        candidates.push(sidecar_dir.join("clash-edge-core.exe"));
        candidates.push(sidecar_dir.join("mihomo-win64.exe"));
    }

    for path in candidates {
        if !path.is_file() {
            continue;
        }
        match crate::core::integrity::verify_core_binary(&path) {
            Ok(()) => return Ok(path),
            Err(e) => {
                tracing::warn!("Ignoring Mihomo binary with failed integrity check: {}", e);
                integrity_errors.push(e.to_string());
            }
        }
    }

    if !integrity_errors.is_empty() {
        return Err(Error::Other(format!(
            "No trusted Mihomo binary is available: {}",
            integrity_errors.join("; ")
        )));
    }
    Err(mihomo_missing_error(app_handle))
}

pub fn mihomo_missing_hint(app_handle: &tauri::AppHandle) -> String {
    if env_data_dir().is_some() {
        let data = env_data_dir().unwrap_or_default();
        let root = data
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        format!(
            "mihomo not found in portable (launcher) mode (root: {}).\n\
             Expected App/ClashEdge/sidecar/mihomo-win64.exe (or clash-edge-core.exe) next to\n\
             the inner ClashEdge.exe, but none was found.\n\
             This usually means the package was not extracted completely, or an anti-virus\n\
             quarantined the core binary.\n\
             Re-extract the whole package (ClashEdge.exe + App/ + Data/ + Other/) into the\n\
             same folder and try again.",
            root
        )
    } else if is_portable_mode() {
        let root = portable_root()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        format!(
            "mihomo not found in portable mode (root: {}).\n\
             Expected App/clash-edge-core.exe next to ClashEdge.exe, but it is missing.\n\
             This usually means the package was not extracted completely, or an anti-virus\n\
             quarantined the core binary.\n\
             Re-extract the whole package (ClashEdge.exe + App/ + Data/ + Other/)\n\
             into the same folder and try again.",
            root
        )
    } else {
        let sidecar_dir = get_sidecar_dir(app_handle)
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let root = portable_root()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let app_missing_hint = {
            let app_dir = std::path::Path::new(&root).join("App");
            if !app_dir.exists() {
                format!(
                    "\n\nNote: no App/ folder found next to ClashEdge.exe ({}).\n\
                     This looks like only the exe was copied. Copy the whole portable package\n\
                     (ClashEdge.exe + App/ + Data/ + Other/) into the same folder.",
                    root
                )
            } else {
                String::new()
            }
        };
        format!(
            "mihomo not found in installation mode.\n\
             Expected Tauri sidecar clash-edge-core.exe (or mihomo-win64.exe) in {},\n\
             but it is missing. Verify the build includes sidecar resources.{}",
            sidecar_dir, app_missing_hint
        )
    }
}

pub fn portable_mode_diagnostic() -> String {
    if let Some(data) = env_data_dir() {
        let root = data
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        format!(
            "portable (launcher) mode; CLASH_EDGE_DATA_DIR = {}, root = {}",
            data.display(),
            root
        )
    } else if is_portable_mode() {
        let root = portable_root()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        format!("portable mode; root exe dir = {}", root)
    } else {
        format!(
            "INSTALLATION mode (no CLASH_EDGE_DATA_DIR, and no portable marker App/portable.dat \
             or App/clash-edge-core.exe next to this exe at {:?})",
            std::env::current_exe().ok()
        )
    }
}

fn mihomo_missing_error(app_handle: &tauri::AppHandle) -> Error {
    Error::NotFound(mihomo_missing_hint(app_handle))
}

pub fn get_profiles_dir(app_handle: &tauri::AppHandle) -> Result<PathBuf> {
    let data_dir = get_app_data_dir(app_handle)?;
    let profiles_dir = data_dir.join("profiles");
    std::fs::create_dir_all(&profiles_dir)?;
    Ok(profiles_dir)
}

pub fn get_logs_dir(app_handle: &tauri::AppHandle) -> Result<PathBuf> {
    let data_dir = get_app_data_dir(app_handle)?;
    let logs_dir = data_dir.join("logs");
    std::fs::create_dir_all(&logs_dir)?;
    Ok(logs_dir)
}

pub fn get_geoip_path(app_handle: &tauri::AppHandle) -> Result<PathBuf> {
    Ok(get_app_data_dir(app_handle)?.join("GeoIP.dat"))
}

pub fn get_geosite_path(app_handle: &tauri::AppHandle) -> Result<PathBuf> {
    Ok(get_app_data_dir(app_handle)?.join("GeoSite.dat"))
}

pub fn open_in_explorer<P: AsRef<Path>>(path: P) -> Result<()> {
    let path = path.as_ref();
    if path.exists() {
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("explorer").arg(path).spawn()?;
        }
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open").arg(path).spawn()?;
        }
        #[cfg(target_os = "linux")]
        {
            std::process::Command::new("xdg-open").arg(path).spawn()?;
        }
    }
    Ok(())
}

/// 路径构造都必须先过此校验（防路径穿越）。
pub fn sanitize_profile_name(name: &str) -> Result<String> {
    clashedge_core::profile_name::sanitize_profile_name(name)
        .map_err(|error| crate::util::error::Error::InvalidArgument(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 必须用 tag 区分避免互相踩踏）。
    fn temp_root(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "clash-edge-portable-test-{}-{}",
            std::process::id(),
            tag
        ))
    }

    #[test]
    fn portable_indicators_marker_only() {
        let root = temp_root("marker");
        let app = root.join("App");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("portable.dat"), b"").unwrap();

        let (is_portable, app_dir, marker_existed) = portable_indicators(Some(&root));
        assert!(is_portable);
        assert_eq!(app_dir, Some(app));
        assert!(marker_existed);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn portable_indicators_self_heal_without_marker() {
        let root = temp_root("self-heal");
        let app = root.join("App");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("clash-edge-core.exe"), b"not-real").unwrap();

        let (is_portable, app_dir, marker_existed) = portable_indicators(Some(&root));
        assert!(is_portable);
        assert_eq!(app_dir, Some(app));
        assert!(!marker_existed);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn portable_indicators_false_when_no_evidence() {
        let root = temp_root("no-evidence");
        std::fs::create_dir_all(&root).unwrap();

        let (is_portable, app_dir, marker_existed) = portable_indicators(Some(&root));
        assert!(!is_portable);
        assert_eq!(app_dir, None);
        assert!(!marker_existed);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn portable_indicators_false_when_exe_dir_unknown() {
        let (is_portable, app_dir, marker_existed) = portable_indicators(None);
        assert!(!is_portable);
        assert_eq!(app_dir, None);
        assert!(!marker_existed);
    }

    #[test]
    fn portable_indicators_app_dir_present_counts_as_portable() {
        // 避免误判安装版报 sidecar 困惑文案；缺内核由便携分支给明确提示。
        let root = temp_root("app-no-core");
        let app = root.join("App");
        std::fs::create_dir_all(&app).unwrap();

        let (is_portable, app_dir, _marker) = portable_indicators(Some(&root));
        assert!(is_portable);
        assert_eq!(app_dir, Some(app));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn env_data_dir_parses_launcher_layout() {
        let data = temp_root("env-data").join("Data");
        unsafe {
            std::env::set_var("CLASH_EDGE_DATA_DIR", &data);
        }
        assert_eq!(env_data_dir(), Some(data.clone()));
        assert_eq!(portable_root(), Some(data.parent().unwrap().to_path_buf()));
        assert!(is_portable_mode());
        unsafe {
            std::env::remove_var("CLASH_EDGE_DATA_DIR");
        }
        let _ = std::fs::remove_dir_all(data.parent().unwrap());
    }

    /// 尾点在 Windows 上会被剥离（"foo." 与 "foo" 同文件），必须拒绝；
    #[test]
    fn sanitize_profile_name_rejects_trailing_dot() {
        assert!(sanitize_profile_name("foo.").is_err());
        assert!(sanitize_profile_name("foo..").is_err());
        assert!(sanitize_profile_name("foo .").is_err());
        assert!(sanitize_profile_name("foo").is_ok());
        assert!(sanitize_profile_name("foo.bar").is_ok());
        assert!(sanitize_profile_name("foo ").is_ok());
    }

    #[test]
    fn redact_path_for_log_strips_home_prefix() {
        let home =
            PathBuf::from(std::env::var_os("USERPROFILE").expect("USERPROFILE set on Windows"));
        let under = home.join("AppData").join("Local").join("ClashEdge");
        let redacted = redact_path_for_log(&under);
        assert!(
            redacted.starts_with(r"~\AppData") || redacted.starts_with("~/AppData"),
            "expected '~/AppData...', got '{}'",
            redacted
        );
        assert!(
            redacted == r"~\AppData\Local\ClashEdge" || redacted == "~/AppData/Local/ClashEdge",
            "unexpected form: {}",
            redacted
        );
        let root_redacted = redact_path_for_log(&home);
        assert_eq!(root_redacted, "~");
        let external = PathBuf::from(r"D:\Program Files\ClashEdge\Data");
        assert_eq!(redact_path_for_log(&external), external.to_string_lossy());
    }
}
