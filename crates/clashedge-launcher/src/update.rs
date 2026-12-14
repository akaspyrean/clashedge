//! Portable updater transaction: journal, crash recovery, safe apply and
//! launcher self-update.
//!
//! The state machine is shared with the historical launcher and must stay
//! compatible with journals written by older versions:
//!
//! ```text
//! pending      staging has pending.json, not verified yet
//! verified     ZIP hash + signature re-verified, structure validated
//! swapping     new App copied to App.new-<txid>, journal durable
//! committed    swap done, backup deleted
//! launcher-stage      new launcher copied to ClashEdge.exe.new-<txid>
//! launcher-swap-old   journal records launcher_old/launcher_new
//! launcher-replace    atomic ReplaceFile in progress
//! launcher-commit     new launcher in place, only cleanup left
//! ```
//!
//! Hard invariants: the journal is persisted before every destructive step,
//! once `swapping` is entered an error must finish the new version or restore
//! the old one, and `Data/` is never replaced by an update.

use crate::data::copy_missing;
use crate::hash::{sha256_file, sha256_locked};
use crate::platform::{
    flush_directory, is_inner_app_running, move_file, open_read_locked, replace_file,
};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_ZIP_ENTRIES: usize = 10_000;
const MAX_ZIP_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
const MAX_ZIP_ENTRY: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct Journal {
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub time: String,
    #[serde(default)]
    pub launcher_old: Option<String>,
    #[serde(default)]
    pub launcher_new: Option<String>,
    #[serde(default)]
    pub launcher_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Pending {
    #[serde(default)]
    zip_path: String,
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    version: String,
}

pub(crate) fn journal_path(root: &Path) -> PathBuf {
    root.join("Data").join("update-journal.json")
}

pub(crate) fn read_journal(root: &Path) -> Journal {
    fs::read_to_string(journal_path(root))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub(crate) fn journal_state(root: &Path) -> String {
    read_journal(root).state
}

/// Durable journal write: content is flushed to disk first, then atomically
/// replaced, then the directory entry is flushed. Any failure is fatal for the
/// caller - once a destructive step is entered this file is the only recovery
/// source.
pub(crate) fn write_journal(root: &Path, journal: &Journal) -> Result<()> {
    let path = journal_path(root);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut journal = journal.clone();
    journal.time = timestamp();
    let text = serde_json::to_string_pretty(&journal)? + "\n";
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    replace_file(&tmp, &path, None)?;
    if let Some(parent) = path.parent() {
        flush_directory(parent);
    }
    Ok(())
}

pub(crate) fn write_journal_state(root: &Path, state: &str) -> Result<()> {
    write_journal(
        root,
        &Journal {
            state: state.to_string(),
            ..Default::default()
        },
    )
}

pub(crate) fn clear_journal(root: &Path) {
    let _ = fs::remove_file(journal_path(root));
}

/// `yyyy-MM-dd HH:mm:ss` in UTC for the informational journal/log timestamp.
pub(crate) fn timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's days -> civil date.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Windows FILETIME ticks (100 ns since 1601) used as a sortable transaction id.
/// Keeping the historical unit means an older launcher can still order
/// `App.old-*` / `App.new-*` directories created by this one.
pub(crate) fn transaction_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    (nanos / 100 + 116_444_736_000_000_000).to_string()
}

fn newest_dir_with_prefix(root: &Path, prefix: &str) -> Option<PathBuf> {
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in fs::read_dir(root).ok()?.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some(suffix) = name.strip_prefix(prefix) else {
            continue;
        };
        let Ok(value) = suffix.parse::<u64>() else {
            continue;
        };
        if best.as_ref().is_none_or(|(v, _)| value > *v) {
            best = Some((value, entry.path()));
        }
    }
    best.map(|(_, path)| path)
}

pub(crate) fn app_dir_valid(root: &Path) -> bool {
    root.join("App")
        .join("ClashEdge")
        .join("ClashEdge.exe")
        .is_file()
}

fn cleanup_glob(root: &Path, prefix: &str) {
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(prefix) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

pub(crate) fn log_launcher_error(root: &Path, message: &str) {
    let path = root.join("Data").join("launcher-error.log");
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "[{}] {}", timestamp(), message);
    }
}

fn notify(silent: bool, text: &str, caption: &str, warning: bool) {
    if !silent {
        crate::platform::message_box(text, caption, warning);
    }
}

/// Launcher self-update recovery. Must run before any global cleanup: the root
/// executable may already be renamed away, and `ClashEdge.exe.old-*` is the only
/// way back.
pub(crate) fn recover_launcher_update(root: &Path, journal: &Journal, silent: bool) -> Result<()> {
    let root_exe = root.join("ClashEdge.exe");
    let old_path = journal.launcher_old.as_deref().map(PathBuf::from);
    let new_path = journal.launcher_new.as_deref().map(PathBuf::from);

    match journal.state.as_str() {
        "launcher-stage" => {
            // Root executable untouched; only the staged copy needs cleanup.
        }
        "launcher-swap-old" | "launcher-replace" => {
            if !root_exe.exists() {
                let mut promote: Option<PathBuf> = None;
                if let Some(new) = &new_path {
                    if new.is_file() {
                        let sha_ok = match journal.launcher_sha.as_deref() {
                            Some(expected) if !expected.is_empty() => sha256_file(new)
                                .map(|actual| actual.eq_ignore_ascii_case(expected))
                                .unwrap_or(false),
                            _ => true,
                        };
                        if sha_ok {
                            promote = Some(new.clone());
                        }
                    }
                }
                if promote.is_none() {
                    if let Some(old) = &old_path {
                        if old.is_file() {
                            promote = Some(old.clone());
                        }
                    }
                }
                let Some(promote) = promote else {
                    bail!("launcher 恢复失败：根 exe 缺失且无可用备份");
                };
                move_file(&promote, &root_exe, false)?;
                notify(
                    silent,
                    "检测到上次更新未完成，已自动恢复启动器。",
                    "更新恢复",
                    false,
                );
            }
        }
        "launcher-commit" => {
            // New launcher already in place; only the old backup remains.
        }
        _ => {}
    }

    if let Some(old) = &old_path {
        let _ = fs::remove_file(old);
    }
    if let Some(new) = &new_path {
        let _ = fs::remove_file(new);
    }
    cleanup_glob(root, "ClashEdge.exe.old-");
    cleanup_glob(root, "ClashEdge.exe.new-");
    Ok(())
}

/// Startup self-healing: restore a consistent runnable state before touching
/// anything else. Keeps the journal when recovery itself fails so the next
/// start can retry.
pub(crate) fn recover_interrupted_update(root: &Path, silent: bool) {
    let journal = read_journal(root);
    if journal.state.is_empty() {
        return;
    }
    let state = journal.state.clone();
    let app_root = root.join("App");
    let staging = root.join("Data").join("update-staging");
    let backup = newest_dir_with_prefix(root, "App.old-");
    let temp_app = newest_dir_with_prefix(root, "App.new-");

    let result = (|| -> Result<()> {
        if state.starts_with("launcher-") {
            recover_launcher_update(root, &journal, silent)?;
        } else if state == "swapping" {
            if app_dir_valid(root) {
                if let Some(backup) = &backup {
                    let _ = fs::remove_dir_all(backup);
                }
                if let Some(temp) = &temp_app {
                    let _ = fs::remove_dir_all(temp);
                }
            } else if let Some(backup) = &backup {
                let _ = fs::remove_dir_all(&app_root);
                fs::rename(backup, &app_root).context("restore App/ from backup")?;
                if let Some(temp) = &temp_app {
                    let _ = fs::remove_dir_all(temp);
                }
                notify(
                    silent,
                    "检测到上次更新未完成，已自动恢复到更新前的版本。",
                    "更新恢复",
                    false,
                );
            }
        }
        let _ = fs::remove_dir_all(&staging);
        cleanup_glob(root, "ClashEdge.exe.old-");
        cleanup_glob(root, "ClashEdge.exe.new-");
        Ok(())
    })();

    match result {
        Ok(()) => clear_journal(root),
        Err(error) => log_launcher_error(
            root,
            &format!("update recovery failed (state={state}): {error:#}"),
        ),
    }
}

fn verify_staged_with_inner_app(root: &Path, staging: &Path) -> Result<()> {
    let inner = root.join("App").join("ClashEdge").join("ClashEdge.exe");
    if !inner.is_file() {
        bail!("找不到内层应用，无法复验更新。");
    }
    let mut command = Command::new(&inner);
    command
        .arg("--verify-staged")
        .arg(staging)
        .current_dir(inner.parent().unwrap_or(root))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command
        .spawn()
        .context("start inner app for signature verification")?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            let detail = fs::read_to_string(staging.join("verify-error.txt")).unwrap_or_default();
            let detail = detail.trim();
            bail!(
                "更新包未通过签名复验，已拒绝安装。{}",
                if detail.is_empty() {
                    String::new()
                } else {
                    format!("\n{detail}")
                }
            );
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("更新签名复验超时。");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn extract_archive(archive: &mut zip::ZipArchive<File>, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest)?;
    let dest_root = std::path::absolute(dest)?;
    if archive.len() > MAX_ZIP_ENTRIES {
        bail!("ZIP entry count exceeds limit ({MAX_ZIP_ENTRIES})");
    }
    let mut total: u64 = 0;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let entry_name = entry
            .name()
            .map(|name| name.into_owned())
            .unwrap_or_else(|_| format!("<entry {index}>"));
        let size = entry.size();
        if size > MAX_ZIP_ENTRY {
            bail!("ZIP entry '{entry_name}' exceeds single-entry size limit");
        }
        total = total.saturating_add(size);
        if total > MAX_ZIP_TOTAL {
            bail!("ZIP uncompressed total size exceeds limit");
        }
        let Some(relative) = entry.enclosed_name() else {
            bail!("ZIP entry '{entry_name}' escapes destination directory");
        };
        let out_path = dest_root.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
            continue;
        }
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}

/// Finds the package root inside the extracted update: either the archive
/// itself carries `App/ClashEdge/ClashEdge.exe`, or it has one wrapper folder.
fn locate_app_root(extracted: &Path) -> Option<PathBuf> {
    if extracted
        .join("App")
        .join("ClashEdge")
        .join("ClashEdge.exe")
        .is_file()
    {
        return Some(extracted.to_path_buf());
    }
    for entry in fs::read_dir(extracted).ok()?.flatten() {
        let path = entry.path();
        if path
            .join("App")
            .join("ClashEdge")
            .join("ClashEdge.exe")
            .is_file()
        {
            return Some(path);
        }
    }
    None
}

enum Outcome {
    Done,
    Deferred(String),
}

/// Applies a staged update if `pending.json` exists. User-visible failures are
/// reported and swallowed: the launcher must still start the current version.
pub(crate) fn apply_pending_update(root: &Path, silent: bool) {
    let staging = root.join("Data").join("update-staging");
    if !staging.join("pending.json").is_file() {
        return;
    }
    match apply_inner(root, &staging, silent) {
        Ok(Outcome::Done) => {}
        Ok(Outcome::Deferred(message)) => notify(silent, &message, "更新推迟", false),
        Err(error) => {
            let state = journal_state(root);
            if state != "swapping" && !state.starts_with("launcher-") {
                let _ = fs::remove_dir_all(&staging);
                clear_journal(root);
            }
            notify(
                silent,
                &format!("更新应用失败，已保留当前版本。\n\n{error:#}"),
                "更新失败",
                true,
            );
        }
    }
}

fn apply_inner(root: &Path, staging: &Path, silent: bool) -> Result<Outcome> {
    write_journal_state(root, "pending")?;
    let text = fs::read_to_string(staging.join("pending.json"))?;
    let pending: Pending = serde_json::from_str(&text).unwrap_or_default();
    let zip_path = PathBuf::from(&pending.zip_path);
    if pending.zip_path.is_empty() || pending.sha256.is_empty() || !zip_path.is_file() {
        let _ = fs::remove_dir_all(staging);
        clear_journal(root);
        return Ok(Outcome::Done);
    }
    let version = if pending.version.is_empty() {
        "?".to_string()
    } else {
        pending.version.clone()
    };

    let mut locked = open_read_locked(&zip_path)?;
    let hash_before = sha256_locked(&mut locked)?;
    if !hash_before.eq_ignore_ascii_case(&pending.sha256) {
        bail!("SHA256 mismatch on staged update");
    }

    // pending.json is locally writable: the installed inner app must re-verify
    // the signed manifest with its embedded public key before anything is used.
    verify_staged_with_inner_app(root, staging)?;
    let hash_after_verify = sha256_locked(&mut locked)?;
    if !hash_before.eq_ignore_ascii_case(&hash_after_verify) {
        bail!("Staged update ZIP changed during signature verification");
    }

    let extracted = staging.join("extracted");
    if extracted.exists() {
        fs::remove_dir_all(&extracted)?;
    }
    let mut archive = zip::ZipArchive::new(locked)?;
    extract_archive(&mut archive, &extracted)?;
    drop(archive);

    let hash_after_extract = sha256_file(&zip_path)?;
    if !hash_before.eq_ignore_ascii_case(&hash_after_extract) {
        bail!("Staged update ZIP changed during extraction");
    }

    let Some(app_root) = locate_app_root(&extracted) else {
        bail!("Staged update does not contain App/ClashEdge/ClashEdge.exe");
    };
    write_journal_state(root, "verified")?;

    let txid = transaction_id();
    let temp_app = root.join(format!("App.new-{txid}"));
    let backup = root.join(format!("App.old-{txid}"));
    let root_app = root.join("App");

    copy_missing(&app_root.join("App"), &temp_app)?;
    if !temp_app.join("ClashEdge").join("ClashEdge.exe").is_file() {
        let _ = fs::remove_dir_all(&temp_app);
        bail!("New App/ failed pre-swap validation");
    }

    // The durable journal must exist before the destructive swap.
    if let Err(error) = write_journal_state(root, "swapping") {
        let _ = fs::remove_dir_all(&temp_app);
        bail!("Cannot persist update journal; aborting before swap: {error:#}");
    }

    if let Err(error) = fs::rename(&root_app, &backup) {
        // App/ is untouched (file in use, e.g. the app or mihomo still runs):
        // keep the verified staging area and retry on the next start.
        let _ = fs::remove_dir_all(&temp_app);
        clear_journal(root);
        return Ok(Outcome::Deferred(format!(
            "App 目录被占用，更新已推迟到下次启动。\n\n{error}"
        )));
    }
    if let Err(error) = fs::rename(&temp_app, &root_app) {
        let _ = fs::remove_dir_all(&root_app);
        let _ = fs::rename(&backup, &root_app);
        clear_journal(root);
        return Err(error.into());
    }
    if !app_dir_valid(root) {
        let _ = fs::remove_dir_all(&root_app);
        let _ = fs::rename(&backup, &root_app);
        clear_journal(root);
        bail!("New App/ failed post-swap validation");
    }

    write_journal_state(root, "committed")?;
    let _ = fs::remove_dir_all(&backup);

    // Launcher self-update last: App/ is already committed, so an interruption
    // never mixes versions. Recovery guarantees a startable launcher.
    if let Err(error) = apply_launcher_self_update(root, &app_root, &txid) {
        let journal = read_journal(root);
        if journal.state.starts_with("launcher-") {
            recover_launcher_update(root, &journal, true)?;
        } else {
            return Err(error);
        }
    }

    let _ = fs::remove_dir_all(staging);
    clear_journal(root);
    notify(
        silent,
        &format!("ClashEdge 已更新到 {version}。"),
        "更新完成",
        false,
    );
    Ok(Outcome::Done)
}

fn apply_launcher_self_update(root: &Path, app_root: &Path, txid: &str) -> Result<()> {
    let new_launcher = app_root.join("ClashEdge.exe");
    let self_exe = std::env::current_exe()?;
    if !new_launcher.is_file() {
        return Ok(());
    }
    if sha256_file(&new_launcher)?.eq_ignore_ascii_case(&sha256_file(&self_exe)?) {
        return Ok(());
    }

    let staged_new = root.join(format!("ClashEdge.exe.new-{txid}"));
    let staged_old = PathBuf::from(format!("{}.old-{txid}", self_exe.display()));

    // Stage first: a copy failure leaves every existing file untouched.
    if fs::copy(&new_launcher, &staged_new).is_err() {
        let _ = fs::remove_file(&staged_new);
        return Ok(());
    }
    let new_sha = sha256_file(&staged_new)?;
    if write_journal(
        root,
        &Journal {
            state: "launcher-stage".into(),
            launcher_new: Some(staged_new.to_string_lossy().into_owned()),
            launcher_sha: Some(new_sha.clone()),
            ..Default::default()
        },
    )
    .is_err()
    {
        let _ = fs::remove_file(&staged_new);
        return Ok(());
    }

    write_journal(
        root,
        &Journal {
            state: "launcher-replace".into(),
            launcher_old: Some(staged_old.to_string_lossy().into_owned()),
            launcher_new: Some(staged_new.to_string_lossy().into_owned()),
            launcher_sha: Some(new_sha),
            ..Default::default()
        },
    )?;
    replace_file(&staged_new, &self_exe, Some(&staged_old))?;
    write_journal(
        root,
        &Journal {
            state: "launcher-commit".into(),
            launcher_old: Some(staged_old.to_string_lossy().into_owned()),
            ..Default::default()
        },
    )?;
    let _ = fs::remove_file(&staged_old);
    clear_journal(root);
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn inner_app_running(root: &Path) -> bool {
    is_inner_app_running(&root.join("App").join("ClashEdge").join("ClashEdge.exe"))
}
