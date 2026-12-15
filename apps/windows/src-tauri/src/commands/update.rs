use crate::update::{self, UpdateStatus, VerifiedUpdate};
use crate::util::error::{Error, Result};
use std::time::{Duration, Instant};
use tauri::{command, Manager};

const VERIFIED_UPDATE_TTL: Duration = Duration::from_secs(30 * 60);

pub async fn check_and_cache(app: &tauri::AppHandle) -> Result<UpdateStatus> {
    let outcome = update::check_for_update(app).await?;
    if let UpdateStatus::Available { manifest, .. } = &outcome.status {
        let state = app.state::<crate::AppState>();
        *state.verified_update.lock().unwrap() = Some(VerifiedUpdate {
            manifest: manifest.clone(),
            raw: outcome.raw.clone(),
            signature: outcome.signature.clone(),
            at: Instant::now(),
        });
    }
    Ok(outcome.status)
}

#[command]
pub async fn check_update(app: tauri::AppHandle) -> Result<serde_json::Value> {
    let status = check_and_cache(&app).await?;
    serde_json::to_value(status).map_err(|e| Error::Other(e.to_string()))
}

#[command]
pub fn update_chain_ready() -> bool {
    !crate::update::UPDATE_PUBLIC_KEY.trim().is_empty()
}

#[command]
pub async fn download_update(app: tauri::AppHandle) -> Result<crate::update::PendingUpdate> {
    let verified = {
        let state = app.state::<crate::AppState>();
        let cached = state.verified_update.lock().unwrap().clone();
        match cached {
            Some(v) if v.at.elapsed() <= VERIFIED_UPDATE_TTL => v,
            Some(_) => {
                return Err(Error::Other(
                    "已验签的更新清单已过期（距检查超过 30 分钟），请重新检查更新".to_string(),
                ))
            }
            None => {
                return Err(Error::Other(
                    "请先检查更新（下载只能使用已验签的更新清单）".to_string(),
                ))
            }
        }
    };
    crate::util::fetch::validate_url_app(&app, &verified.manifest.url).await?;
    update::download_and_stage(&app, &verified).await
}

#[command]
pub async fn get_staged_update(app: tauri::AppHandle) -> Result<Option<update::PendingUpdate>> {
    Ok(update::read_pending(&app))
}

#[command]
pub async fn discard_staged_update(app: tauri::AppHandle) -> Result<()> {
    {
        let state = app.state::<crate::AppState>();
        *state.verified_update.lock().unwrap() = None;
    }
    update::clear_staging(&app);
    Ok(())
}

#[command]
pub async fn restart_and_apply_update(app: tauri::AppHandle) -> Result<()> {
    if update::read_pending(&app).is_none() {
        return Err(Error::Other("没有已暂存的更新".to_string()));
    }
    let launcher = crate::util::paths::portable_root()
        .map(|r| r.join("ClashEdge.exe"))
        .filter(|p| p.exists())
        .ok_or_else(|| {
            Error::Other("找不到根启动器 ClashEdge.exe，无法自动安装更新".to_string())
        })?;
    let me = std::env::current_exe().ok();
    if me
        .as_deref()
        .is_some_and(|m| crate::util::process::same_path(m, &launcher))
    {
        return Err(Error::Other(
            "当前不是启动器布局，无法自动安装更新".to_string(),
        ));
    }
    let mut cmd = std::process::Command::new(&launcher);
    cmd.arg("--wait-pid").arg(std::process::id().to_string());
    if let Some(dir) = launcher.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0000_0008 | 0x0800_0000); // DETACHED_PROCESS | CREATE_NO_WINDOW
    }
    cmd.spawn()
        .map_err(|e| Error::Other(format!("无法启动更新安装程序：{}", e)))?;
    app.exit(0);
    Ok(())
}
