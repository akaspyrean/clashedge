// src-tauri/src/core/spawn.rs
//! mihomo 进程的"准备 + 启动"共用实现（审计 A1 / B4 / B5）。
//!
//! 首次启动（`lifecycle::start_locked`）与崩溃自动重启（`supervisor` watcher）
//! 以前各自手写了一份"读 profile → 写 runtime → 建日志 → spawn"，两处行为已漂移
//! （自动重启不轮换日志、不检测端口冲突、`File::create` 截断了崩溃现场日志）。
//! 现在统一走本模块：
//! - [`write_runtime_config`]：生成并原子写入 runtime-config.yaml，返回内容哈希；
//! - [`spawn_mihomo`]：日志**追加**写入（启动时按大小轮转）+ `CREATE_NO_WINDOW` +
//!   落盘 `core-session.json`（pid + 映像路径），供下次启动回收孤儿进程；
//! - [`preflight`]：spawn 前预检 mixed-port / DNS / TCP controller 端口，必要时回收
//!   本应用遗留的孤儿 mihomo，并给出"谁占用了端口"的可操作错误。

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::process::{Child, Command};
use tracing::{debug, info, warn};

use crate::config::model::Config;
#[cfg(windows)]
use crate::core::controller::controller_pipe_name;
use crate::util::error::{Error, Result};
use crate::util::job::{assign_child_to_job, prepare_core_job};
use crate::util::paths::sanitize_profile_name;
use crate::util::process::{owns_pid, port_owner, terminate_owned};

/// 单个 mihomo 日志文件的轮转阈值
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

/// Go GC target for the managed desktop core: grow the heap by 50 % over the
/// live heap instead of the default 100 %. Scales with the live set, so no
/// subscription size can push the GC goal below it.
///
/// Measured with mihomo v1.19.33 and the real built-in rule chain: with the
/// classical YAML providers (live heap ~46 MB) the high-water goal drops from
/// ~112 MB to ~87 MB. Never applied to the mobile embedded core, which shares
/// the app process.
const CORE_GOGC: &str = "50";

/// Soft Go memory limit used only while every MRS-capable built-in rule set is
/// served from MRS (live heap ~29 MB instead of ~46 MB).
///
/// `GOMEMLIMIT` is a soft GC goal, not a hard allocation cap. With MRS active,
/// 48 MiB keeps the core near 61 MB working set / 93 MB private bytes with
/// ~0.4-0.6 s startup CPU (vs ~95-130 MB working set and ~0.3-2.5 s CPU
/// without it or before MRS). It is deliberately NOT set for classical YAML
/// rules: a 64 MiB limit there thrashes (20 s CPU vs 3 s) because the live
/// heap alone is 46 MB. Never applied to the mobile embedded core.
const CORE_GOMEMLIMIT_MRS: &str = "48MiB";

fn short_hash(bytes: &[u8]) -> String {
    crate::util::hash::hex_encode(&Sha256::digest(bytes)[..8])
}

pub fn runtime_config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("runtime-config.yaml")
}

pub fn stdout_log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("logs").join("mihomo-stdout.log")
}

pub fn read_profile(data_dir: &Path, name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let safe = sanitize_profile_name(name).ok()?;
    std::fs::read_to_string(data_dir.join("profiles").join(format!("{}.yaml", safe))).ok()
}

pub struct RuntimeConfigPlan {
    pub yaml: String,
    pub hash: String,
    /// Every MRS-capable built-in rule set resolves to an MRS provider.
    pub all_mrs: bool,
}

#[cfg(test)]
pub fn runtime_config_yaml(data_dir: &Path, config: &Config) -> Result<(String, String)> {
    let plan = runtime_config_plan(data_dir, config)?;
    Ok((plan.yaml, plan.hash))
}

pub fn runtime_config_plan(data_dir: &Path, config: &Config) -> Result<RuntimeConfigPlan> {
    let enabled = crate::config::profile_state::enabled_profiles(data_dir, &config.general.profile);
    let mut contents: Vec<(String, String)> = Vec::new();
    for name in &enabled {
        match read_profile(data_dir, name) {
            Some(content) => contents.push((name.clone(), content)),
            None => warn!("Enabled subscription '{}' is missing; skipped", name),
        }
    }
    let mut parsed: Vec<Option<_>> = clashedge_core::subscription_payload::parse_payloads(
        contents.iter().map(|(_, content)| content.as_str()),
    )
    .into_iter()
    .map(Some)
    .collect();
    let quotas: Vec<Option<clashedge_core::quota::TrafficQuota>> = contents
        .iter()
        .map(|(_, content)| {
            clashedge_core::subscription::extract_subscription_userinfo(content)
                .and_then(|value| clashedge_core::quota::parse_userinfo(&value))
        })
        .collect();
    let now_secs = clashedge_core::now_ms() / 1000;
    let weights = clashedge_core::quota::allocation_weights(&quotas, now_secs);
    let retained = clashedge_core::quota::usable_sources(&quotas, now_secs);
    for (index, (name, _)) in contents.iter().enumerate() {
        if !retained.contains(&index) {
            info!(
                "Subscription '{}' is exhausted or expired; excluded from the node pool",
                name
            );
        }
    }
    let mut order = retained;
    order.sort_by(|a, b| {
        weights[*b]
            .partial_cmp(&weights[*a])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.cmp(b))
    });
    let mut inputs: Vec<(String, Vec<serde_norway::Value>)> = Vec::new();
    for index in order {
        let (name, _) = &contents[index];
        let Some(payload) = parsed[index].take() else {
            continue;
        };
        match payload {
            Ok(shared) => {
                for warning in &shared.warnings {
                    debug!("Subscription '{}': {}", name, warning);
                }
                // Identical subscription bodies share one Arc; only a body
                // used twice needs a copy, a single source moves its nodes.
                let proxies = std::sync::Arc::try_unwrap(shared)
                    .map(|normalized| normalized.proxies)
                    .unwrap_or_else(|shared| shared.proxies.clone());
                inputs.push((name.clone(), proxies));
            }
            Err(error) => warn!(
                "Enabled subscription '{}' could not be parsed and was skipped: {}",
                name, error
            ),
        }
    }
    drop(contents);
    let pool = clashedge_core::node_pool::build_node_pool(inputs);
    if pool.merged > 0 {
        debug!(
            "Unified node pool: {} nodes ({} duplicate entries merged)",
            pool.nodes.len(),
            pool.merged
        );
    }
    let proxies = if pool.nodes.is_empty() {
        None
    } else {
        Some(pool.into_proxies())
    };
    // A host whose network has no IPv6 route cannot use IPv6 nameservers or
    // AAAA answers (routers often advertise IPv6 RA without working upstream).
    // Adapt the runtime copy only: the persisted user settings are untouched.
    // IPv6-capable hosts (the common case) reuse the config without cloning it.
    let adapted_config = if crate::util::route_watch::ipv6_available() {
        None
    } else {
        let mut cfg = config.clone();
        if clashedge_core::config::adapt_ipv6(
            &mut cfg,
            clashedge_core::config::Ipv6Support { available: false },
        ) {
            debug!("No IPv6 route on this host; IPv6 disabled in the runtime config");
            Some(cfg)
        } else {
            None
        }
    };
    let effective_config = adapted_config.as_ref().unwrap_or(config);
    // Windows uses a named pipe for the controller; other platforms use the
    // loopback TCP `external-controller` from AppConfig and must not carry one.
    #[cfg(windows)]
    let pipe = controller_pipe_name(&effective_config.proxy.secret);
    #[cfg(not(windows))]
    let pipe = String::new();
    let rule_providers = crate::core::rule_sets::resolve(data_dir);
    let runtime = clashedge_core::config::build_runtime_config_with_providers(
        effective_config,
        proxies,
        &pipe,
        &rule_providers.overrides,
    )
    .map_err(|e| Error::Other(format!("build runtime config: {}", e)))?;
    let yaml = serde_norway::to_string(&runtime)?;
    let hash = short_hash(yaml.as_bytes());
    Ok(RuntimeConfigPlan {
        yaml,
        hash,
        all_mrs: rule_providers.all_mrs,
    })
}

pub fn write_runtime_config(data_dir: &Path, config: &Config) -> Result<(PathBuf, String, bool)> {
    let plan = runtime_config_plan(data_dir, config)?;
    let path = runtime_config_path(data_dir);
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let existing_hash = short_hash(existing.as_bytes());
        if existing_hash == plan.hash {
            debug!(
                "Runtime config unchanged (hash {}); skipping disk write",
                plan.hash
            );
            return Ok((path, plan.hash, plan.all_mrs));
        }
    }
    crate::util::atomic::atomic_write(&path, plan.yaml.as_bytes())?;
    info!(
        "Runtime config written to {} (hash {})",
        crate::util::paths::redact_path_for_log(&path),
        plan.hash
    );
    Ok((path, plan.hash, plan.all_mrs))
}

// ---------------------------------------------------------------------------
// 内置规则集文件兜底
// ---------------------------------------------------------------------------

/// 内置 rule-provider 是本地 `type: file`：文件缺失会让 mihomo 拒绝启动。
/// 启动前补齐缺失的内置规则文件——优先从随包的 `App/DefaultData/rules` 复制，
/// 否则写入一个只含占位规则的最小文件（保证内核能起来，签名更新器稍后补全）。
pub fn ensure_rule_files(data_dir: &Path) {
    let rules_dir = data_dir.join("rules");
    if rules_dir.is_file() {
        warn!("Data/rules is a file instead of a directory; removing to recreate directory");
        let _ = std::fs::remove_file(&rules_dir);
    }
    if std::fs::create_dir_all(&rules_dir).is_err() {
        return;
    }
    // 候选 1：便携包 App/DefaultData/rules（必须是目录）
    let portable = crate::util::paths::portable_root()
        .map(|r| r.join("App").join("DefaultData").join("rules"))
        .filter(|p| p.is_dir());
    let dev = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.to_path_buf()))
        .and_then(|start| {
            let mut dir = start;
            for _ in 0..8 {
                let cand = dir
                    .join("build")
                    .join("assets")
                    .join("staging")
                    .join("rules");
                if cand.is_dir() {
                    return Some(cand);
                }
                match dir.parent() {
                    Some(p) => dir = p.to_path_buf(),
                    None => break,
                }
            }
            None
        });

    for name in crate::config::model::BUILTIN_RULE_SETS {
        let file = rules_dir.join(format!("{}.yaml", name));
        if file.exists() {
            continue;
        }
        let copied = [portable.as_ref(), dev.as_ref()]
            .into_iter()
            .flatten()
            .map(|d| d.join(format!("{}.yaml", name)))
            .find(|src| src.exists())
            .map(|src| std::fs::copy(src, &file).is_ok())
            .unwrap_or(false);
        if !copied {
            warn!(
                "Builtin rule set '{}' missing; writing a minimal placeholder",
                name
            );
            let _ = std::fs::write(
                &file,
                "payload:
  - DOMAIN,clashedge-placeholder.invalid
",
            );
        }
    }
}

pub fn ensure_geodata(data_dir: &Path) {
    const FILES: &[&str] = &["GeoIP.dat", "GeoSite.dat", "Country.mmdb"];
    let missing: Vec<&str> = FILES
        .iter()
        .copied()
        .filter(|f| !data_dir.join(f).exists())
        .collect();
    if missing.is_empty() {
        return;
    }

    let portable = crate::util::paths::portable_root().map(|r| r.join("App").join("DefaultData"));
    let dev = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.to_path_buf()))
        .and_then(|start| {
            let mut dir = start;
            for _ in 0..8 {
                let cand = dir
                    .join("build")
                    .join("assets")
                    .join("staging")
                    .join("geodata");
                if cand.is_dir() {
                    return Some(cand);
                }
                match dir.parent() {
                    Some(p) => dir = p.to_path_buf(),
                    None => break,
                }
            }
            None
        });

    for name in missing {
        let src = [portable.as_ref(), dev.as_ref()]
            .into_iter()
            .flatten()
            .map(|d| d.join(name))
            .find(|s| s.exists());
        let Some(src) = src else {
            warn!(
                "Geodata '{}' missing and no seed source found; mihomo will try to download it",
                name
            );
            continue;
        };
        match std::fs::copy(&src, data_dir.join(name)) {
            Ok(_) => info!("Seeded geodata {} from {:?}", name, src),
            Err(e) => warn!("Failed to seed geodata {} from {:?}: {}", name, src, e),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct CoreSession {
    pid: u32,
    image_path: String,
    started_at: u64,
}

fn session_path(data_dir: &Path) -> PathBuf {
    data_dir.join("core-session.json")
}

fn record_session(data_dir: &Path, pid: u32, image: &Path) {
    let s = CoreSession {
        pid,
        image_path: image.to_string_lossy().to_string(),
        started_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    };
    match serde_json::to_vec_pretty(&s) {
        Ok(bytes) => {
            if let Err(e) = crate::util::atomic::atomic_write(&session_path(data_dir), &bytes) {
                warn!("Failed to record core session: {}", e);
            }
        }
        Err(e) => warn!("Failed to serialize core session: {}", e),
    }
}

pub fn clear_session(data_dir: &Path) {
    let _ = std::fs::remove_file(session_path(data_dir));
}

pub fn reclaim_orphan(data_dir: &Path, mihomo_path: &Path) -> Result<bool> {
    let path = session_path(data_dir);
    let Ok(content) = std::fs::read_to_string(&path) else {
        return Ok(false);
    };
    let Ok(session) = serde_json::from_str::<CoreSession>(&content) else {
        let _ = std::fs::remove_file(&path);
        return Ok(false);
    };
    let recorded = PathBuf::from(&session.image_path);
    // 记录的映像路径、当前期望的 mihomo 路径都必须与进程实际映像一致。
    let ours = owns_pid(session.pid, Some(&recorded)) && owns_pid(session.pid, Some(mihomo_path));
    if !ours {
        let _ = std::fs::remove_file(&path);
        return Ok(false);
    }
    warn!(
        "Found orphaned mihomo from a previous session (PID {}); terminating",
        session.pid
    );
    match terminate_owned(session.pid, mihomo_path, 3000) {
        Ok(true) => {
            let _ = std::fs::remove_file(&path);
            Ok(true)
        }
        Ok(false) => {
            let _ = std::fs::remove_file(&path);
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

// ---------------------------------------------------------------------------
// 日志
// ---------------------------------------------------------------------------

/// 超过阈值则轮转为 `.old.log`（只保留一份上一会话）。
fn rotate_if_large(path: &Path) {
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() > MAX_LOG_BYTES {
            let _ = std::fs::remove_file(path.with_extension("old.log"));
            let _ = std::fs::rename(path, path.with_extension("old.log"));
        }
    }
}

pub fn trim_running_logs(data_dir: &Path, max_bytes: u64) {
    for name in ["mihomo-stdout.log", "mihomo-stderr.log"] {
        let path = data_dir.join("logs").join(name);
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.len() <= max_bytes {
            continue;
        }
        let old = path.with_extension("old.log");
        if std::fs::copy(&path, &old).is_err() {
            continue;
        }
        if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&path) {
            let _ = f.set_len(0);
        }
    }
}

fn open_log_append(path: &Path, label: &str) -> Result<(std::fs::File, u64)> {
    use std::io::Write;
    rotate_if_large(path);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| {
            Error::Io(std::io::Error::other(format!(
                "open {}: {}",
                crate::util::paths::redact_path_for_log(path),
                e
            )))
        })?;
    let offset = file.metadata().map(|m| m.len()).unwrap_or(0);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let _ = writeln!(
        file,
        "# ===== {} session start (unix {}) =====",
        label, stamp
    );
    let offset_after_marker = file.metadata().map(|m| m.len()).unwrap_or(offset);
    Ok((file, offset_after_marker))
}

pub struct Spawned {
    pub child: Child,
    pub stdout_offset: u64,
}

pub fn spawn_mihomo(
    mihomo_path: &Path,
    data_dir: &Path,
    runtime_config: &Path,
    mrs_full: bool,
) -> Result<Spawned> {
    crate::core::integrity::verify_core_binary(mihomo_path)?;
    let logs_dir = data_dir.join("logs");
    let _ = std::fs::create_dir_all(&logs_dir);
    let (stdout_file, stdout_offset) =
        open_log_append(&logs_dir.join("mihomo-stdout.log"), "mihomo stdout")?;
    let (stderr_file, _) = open_log_append(&logs_dir.join("mihomo-stderr.log"), "mihomo stderr")?;

    let mut cmd = Command::new(mihomo_path);
    cmd.arg("-d").arg(data_dir).arg("-f").arg(runtime_config);
    cmd.current_dir(data_dir);
    // Child-only environment: the user's global environment is untouched.
    cmd.env("GOGC", CORE_GOGC);
    if mrs_full {
        cmd.env("GOMEMLIMIT", CORE_GOMEMLIMIT_MRS);
    }
    cmd.stdout(std::process::Stdio::from(stdout_file))
        .stderr(std::process::Stdio::from(stderr_file));
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(unix)]
    {
        // Own process group: signals (and cleanup) can target the core and
        // anything it might have started without touching the app itself.
        cmd.process_group(0);
        #[cfg(target_os = "linux")]
        {
            // The kernel kills the core when ClashEdge dies without running
            // exit handlers (crash, SIGKILL). Event driven, no watchdog.
            // If the parent died between fork and prctl, the signal never
            // fires, so verify the parent PID right after arming it.
            let parent_pid = std::process::id() as libc::pid_t;
            unsafe {
                cmd.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() != parent_pid {
                        libc::_exit(1);
                    }
                    Ok(())
                });
            }
        }
    }
    // Create the job before the process exists so assignment happens as early
    // as possible (a sandbox refusing the job still falls back gracefully).
    prepare_core_job();
    let mut child = cmd.spawn().map_err(Error::from)?;
    // Bind to the job before anything else: from here on an app crash kills
    // the core without relying on the next launch's orphan reclaim.
    assign_child_to_job(&mut child)?;
    if let Some(pid) = child.id() {
        record_session(data_dir, pid, mihomo_path);
    }
    Ok(Spawned {
        child,
        stdout_offset,
    })
}

/// Run the short-lived `mihomo -v` probe under the same ownership as the
/// managed core (Windows Job Object, Unix process group) so even transient
/// Mihomo processes belong to ClashEdge and cannot outlive it.
pub async fn probe_mihomo_version(mihomo_path: &Path) -> Result<std::process::Output> {
    let mut cmd = Command::new(mihomo_path);
    cmd.arg("-v");
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    prepare_core_job();
    let mut child = cmd.spawn().map_err(Error::from)?;
    assign_child_to_job(&mut child)?;
    Ok(child.wait_with_output().await?)
}

pub fn read_log_since(data_dir: &Path, offset: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(stdout_log_path(data_dir)) else {
        return String::new();
    };
    if f.seek(SeekFrom::Start(offset)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).to_string()
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Preflight {
    pub controller_override: Option<String>,
}

fn port_of(addr: &str) -> Option<u16> {
    addr.trim().rsplit(':').next()?.parse().ok()
}

fn free_local_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()?
        .port())
}

fn try_bind_tcp(host: &str, port: u16) -> std::io::Result<()> {
    std::net::TcpListener::bind((host, port)).map(|_| ())
}

fn check_port_available(host: &str, port: u16) -> std::io::Result<()> {
    try_bind_tcp(host, port)?;
    std::net::UdpSocket::bind((host, port)).map(|_| ())
}

fn try_bind(host: &str, port: u16) -> std::io::Result<()> {
    try_bind_tcp(host, port)
}

fn ensure_bindable(
    label: &str,
    host: &str,
    port: u16,
    mihomo_path: &Path,
    check: fn(&str, u16) -> std::io::Result<()>,
) -> Result<()> {
    if check(host, port).is_ok() {
        return Ok(());
    }
    if let Some((pid, name)) = port_owner(port) {
        let mut ours = false;
        if owns_pid(pid, Some(mihomo_path)) {
            ours = true;
            warn!(
                "{} port {} is held by a leftover ClashEdge mihomo (PID {}); reclaiming",
                label, port, pid
            );
            terminate_owned(pid, mihomo_path, 3000)?;
            for _ in 0..10 {
                if check(host, port).is_ok() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        let hint = if ours {
            "该进程是本应用遗留的内核，但当前权限无法结束它（上次可能以管理员身份运行）。请以管理员身份运行一次 ClashEdge，或在任务管理器中结束它。"
        } else {
            "请关闭该程序，或在设置中更换端口后重试。"
        };
        return Err(Error::Other(format!(
            "端口 {}（{}）已被进程 {}（PID {}）占用。{}",
            port, label, name, pid, hint
        )));
    }
    Err(Error::Other(format!(
        "端口 {}（{}）无法绑定，且未找到占用进程。该端口可能位于 Windows 保留端口范围\
         （netsh int ipv4 show excludedportrange protocol=tcp），请更换端口后重试。",
        port, label
    )))
}

/// spawn 前预检（同步，调用方应放在 `spawn_blocking` 中）：
/// - mixed-port：必须可绑定，否则报错；
/// - DNS listen（启用时）：必须可绑定，否则报错；
/// - TCP controller 端口供 `/logs` 流使用：被占用时自动改选空闲端口。
pub fn preflight(mihomo_path: &Path, cfg: &Config) -> Result<Preflight> {
    let mut out = Preflight::default();

    let mixed_host = if cfg.general.allow_lan {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    };
    ensure_bindable(
        "mixed-port",
        mixed_host,
        cfg.general.mixed_port,
        mihomo_path,
        try_bind,
    )?;

    if cfg.dns.enable {
        let listen = crate::core::health::normalize_dns_listen(&cfg.dns.listen);
        if let Some(port) = port_of(&listen) {
            let host = listen
                .rsplit_once(':')
                .map(|(h, _)| h)
                .unwrap_or("127.0.0.1");
            let host = host.trim_matches(|c| c == '[' || c == ']');
            let host = if host.is_empty() { "127.0.0.1" } else { host };
            ensure_bindable("dns.listen", host, port, mihomo_path, check_port_available)?;
        }
    }

    if let Some(port) = port_of(&cfg.proxy.external_controller) {
        if ensure_bindable(
            "external-controller",
            "127.0.0.1",
            port,
            mihomo_path,
            try_bind,
        )
        .is_err()
        {
            let free = free_local_port()
                .map_err(|e| Error::Other(format!("no free port for controller: {}", e)))?;
            let addr = format!("127.0.0.1:{}", free);
            warn!(
                "external-controller port {} is occupied; using {} for this session",
                port, addr
            );
            out.controller_override = Some(addr);
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("clashedge-spawn-{}-{}", tag, std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn runtime_config_uses_mrs_providers_and_falls_back_per_set() {
        let d = scratch("mrs-providers");
        std::fs::create_dir_all(d.join("rules")).unwrap();
        let mixed = "payload:\n  - \"DOMAIN-SUFFIX,example.com\"\n  - \"IP-CIDR,1.1.1.0/24\"\n";
        for name in ["direct", "proxy", "ad"] {
            std::fs::write(d.join("rules").join(format!("{name}.mrs")), b"mrs-bytes").unwrap();
            std::fs::write(d.join("rules").join(format!("{name}.yaml")), mixed).unwrap();
        }

        let plan = runtime_config_plan(&d, &Config::default()).unwrap();
        assert!(plan.all_mrs);
        let value: serde_norway::Value = serde_norway::from_str(&plan.yaml).unwrap();
        let providers = value
            .get("rule-providers")
            .and_then(|v| v.as_mapping())
            .unwrap();
        let direct = providers
            .get("direct")
            .and_then(|v| v.as_mapping())
            .unwrap();
        assert_eq!(
            direct.get("behavior").and_then(|v| v.as_str()),
            Some("domain")
        );
        assert_eq!(direct.get("format").and_then(|v| v.as_str()), Some("mrs"));
        assert_eq!(
            direct.get("path").and_then(|v| v.as_str()),
            Some("./rules/direct.mrs")
        );
        let extra = providers
            .get("direct-extra")
            .and_then(|v| v.as_mapping())
            .unwrap();
        assert_eq!(
            extra.get("path").and_then(|v| v.as_str()),
            Some("./rules/direct-extra.yaml")
        );
        let rules: Vec<&str> = value
            .get("rules")
            .and_then(|v| v.as_sequence())
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        let pos = rules
            .iter()
            .position(|r| *r == "RULE-SET,direct,DIRECT")
            .unwrap();
        assert_eq!(rules[pos + 1], "RULE-SET,direct-extra,DIRECT");
        assert!(rules.contains(&"RULE-SET,proxy-extra,扶梯出行"));

        // Removing one MRS file drops complete coverage and keeps that set on
        // the classical YAML provider without an extra provider.
        std::fs::remove_file(d.join("rules").join("proxy.mrs")).unwrap();
        let plan = runtime_config_plan(&d, &Config::default()).unwrap();
        assert!(!plan.all_mrs);
        let value: serde_norway::Value = serde_norway::from_str(&plan.yaml).unwrap();
        let proxy = value
            .get("rule-providers")
            .and_then(|v| v.get("proxy"))
            .and_then(|v| v.as_mapping())
            .unwrap();
        assert_eq!(
            proxy.get("behavior").and_then(|v| v.as_str()),
            Some("classical")
        );
        assert_eq!(
            proxy.get("path").and_then(|v| v.as_str()),
            Some("./rules/proxy.yaml")
        );
        let rules: Vec<&str> = value
            .get("rules")
            .and_then(|v| v.as_sequence())
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(!rules.iter().any(|r| r.starts_with("RULE-SET,proxy-extra,")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn runtime_config_reuses_identical_subscription_content() {
        let d = scratch("dedup");
        std::fs::create_dir_all(d.join("profiles")).unwrap();
        let body = "proxies:\n  - { name: Shared, type: ss, server: 1.1.1.1, port: 8388, cipher: aes-128-gcm, password: p }\n";
        std::fs::write(d.join("profiles").join("a.yaml"), body).unwrap();
        std::fs::write(d.join("profiles").join("b.yaml"), body).unwrap();
        std::fs::write(
            d.join("subscriptions.json"),
            br#"{"version":1,"enabled":["a","b"]}"#,
        )
        .unwrap();

        let (yaml, hash) = runtime_config_yaml(&d, &Config::default()).unwrap();
        assert_eq!(hash.len(), 16);
        let value: serde_norway::Value = serde_norway::from_str(&yaml).unwrap();
        let proxies = value
            .get("proxies")
            .and_then(|value| value.as_sequence())
            .expect("proxies section");
        // Both profiles contribute the same node; the pool keeps it once.
        assert_eq!(proxies.len(), 1);
        assert_eq!(
            proxies[0].get("name").and_then(|name| name.as_str()),
            Some("Shared")
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn runtime_config_prefers_the_subscription_with_more_remaining_traffic() {
        let d = scratch("quota-order");
        std::fs::create_dir_all(d.join("profiles")).unwrap();
        let node = "  - { name: %NAME%, type: ss, server: 1.1.1.1, port: 8388, cipher: aes-128-gcm, password: p }\n";
        std::fs::write(
            d.join("profiles").join("a.yaml"),
            format!(
                "# subscription-userinfo: upload=0; download=100; total=100\nproxies:\n{}",
                node.replace("%NAME%", "Exhausted")
            ),
        )
        .unwrap();
        std::fs::write(
            d.join("profiles").join("b.yaml"),
            format!(
                "# subscription-userinfo: upload=0; download=10; total=100\nproxies:\n{}",
                node.replace("%NAME%", "Healthy")
            ),
        )
        .unwrap();
        std::fs::write(
            d.join("subscriptions.json"),
            br#"{"version":1,"enabled":["a","b"]}"#,
        )
        .unwrap();

        let (yaml, _) = runtime_config_yaml(&d, &Config::default()).unwrap();
        let value: serde_norway::Value = serde_norway::from_str(&yaml).unwrap();
        let proxies = value
            .get("proxies")
            .and_then(|value| value.as_sequence())
            .expect("proxies section");
        // Same connection parameters -> one node; the 90%-remaining source
        // owns the display name instead of the exhausted one.
        assert_eq!(proxies.len(), 1);
        assert_eq!(
            proxies[0].get("name").and_then(|name| name.as_str()),
            Some("Healthy")
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn runtime_config_excludes_exhausted_subscriptions() {
        let d = scratch("quota-exclude");
        std::fs::create_dir_all(d.join("profiles")).unwrap();
        std::fs::write(
            d.join("profiles").join("a.yaml"),
            "# subscription-userinfo: upload=0; download=100; total=100\nproxies:\n  - { name: Exhausted, type: ss, server: 1.1.1.1, port: 1111, cipher: aes-128-gcm, password: p }\n",
        )
        .unwrap();
        std::fs::write(
            d.join("profiles").join("b.yaml"),
            "# subscription-userinfo: upload=0; download=10; total=100\nproxies:\n  - { name: Healthy, type: ss, server: 2.2.2.2, port: 2222, cipher: aes-128-gcm, password: p }\n",
        )
        .unwrap();
        std::fs::write(
            d.join("subscriptions.json"),
            br#"{"version":1,"enabled":["a","b"]}"#,
        )
        .unwrap();

        let (yaml, _) = runtime_config_yaml(&d, &Config::default()).unwrap();
        let value: serde_norway::Value = serde_norway::from_str(&yaml).unwrap();
        let names: Vec<&str> = value
            .get("proxies")
            .and_then(|value| value.as_sequence())
            .unwrap()
            .iter()
            .filter_map(|proxy| proxy.get("name").and_then(|name| name.as_str()))
            .collect();
        assert_eq!(names, vec!["Healthy"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn runtime_config_skips_a_corrupt_subscription() {
        let d = scratch("corrupt-sub");
        std::fs::create_dir_all(d.join("profiles")).unwrap();
        std::fs::write(d.join("profiles").join("bad.yaml"), "not a subscription").unwrap();
        std::fs::write(
            d.join("profiles").join("good.yaml"),
            "proxies:\n  - { name: Good, type: ss, server: 1.1.1.1, port: 8388, cipher: aes-128-gcm, password: p }\n",
        )
        .unwrap();
        std::fs::write(
            d.join("subscriptions.json"),
            br#"{"version":1,"enabled":["bad","good"]}"#,
        )
        .unwrap();

        let (yaml, _) = runtime_config_yaml(&d, &Config::default()).unwrap();
        let value: serde_norway::Value = serde_norway::from_str(&yaml).unwrap();
        let names: Vec<&str> = value
            .get("proxies")
            .and_then(|value| value.as_sequence())
            .unwrap()
            .iter()
            .filter_map(|proxy| proxy.get("name").and_then(|name| name.as_str()))
            .collect();
        assert_eq!(names, vec!["Good"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ensure_rule_files_creates_missing_placeholders_without_overwriting() {
        let d = scratch("rules");
        std::fs::create_dir_all(d.join("rules")).unwrap();
        std::fs::write(
            d.join("rules").join("ai.yaml"),
            "payload:
  - DOMAIN,keep.me
",
        )
        .unwrap();
        ensure_rule_files(&d);
        assert!(std::fs::read_to_string(d.join("rules").join("ai.yaml"))
            .unwrap()
            .contains("keep.me"));
        for n in crate::config::model::BUILTIN_RULE_SETS {
            assert!(
                d.join("rules").join(format!("{}.yaml", n)).exists(),
                "{}",
                n
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ensure_geodata_never_overwrites_existing_files() {
        let d = scratch("geodata");
        for n in ["GeoIP.dat", "GeoSite.dat", "Country.mmdb"] {
            std::fs::write(d.join(n), "keep").unwrap();
        }
        ensure_geodata(&d);
        for n in ["GeoIP.dat", "GeoSite.dat", "Country.mmdb"] {
            assert_eq!(std::fs::read_to_string(d.join(n)).unwrap(), "keep", "{}", n);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn port_of_parses_host_port() {
        assert_eq!(port_of("127.0.0.1:9090"), Some(9090));
        assert_eq!(port_of("[::1]:9090"), Some(9090));
        assert_eq!(port_of("nonsense"), None);
    }

    #[test]
    fn dns_port_preflight_checks_udp_occupancy() {
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = udp.local_addr().unwrap().port();
        assert!(check_port_available("127.0.0.1", port).is_err());
    }

    #[test]
    fn log_is_appended_not_truncated_and_offset_skips_history() {
        let d = scratch("log");
        let p = d.join("mihomo-stdout.log");
        std::fs::write(&p, "level=error msg=\"old bind failure\"\n").unwrap();
        let (_f, offset) = open_log_append(&p, "test").unwrap();
        let content = std::fs::read_to_string(&p).unwrap();
        assert!(content.contains("old bind failure"), "history preserved");
        assert!(offset > 0);
        // 偏移之后没有历史内容
        let tail = &content.as_bytes()[offset as usize..];
        assert!(tail.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn trim_running_logs_truncates_in_place_and_keeps_a_copy() {
        let d = scratch("trim");
        std::fs::create_dir_all(d.join("logs")).unwrap();
        let p = d.join("logs").join("mihomo-stdout.log");
        std::fs::write(&p, vec![b'x'; 2048]).unwrap();
        trim_running_logs(&d, 1024);
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 0);
        assert_eq!(
            std::fs::metadata(d.join("logs").join("mihomo-stdout.old.log"))
                .unwrap()
                .len(),
            2048
        );
        // 未超限不动
        std::fs::write(&p, b"small").unwrap();
        trim_running_logs(&d, 1024);
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 5);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rotation_moves_large_log_aside() {
        let d = scratch("rot");
        let p = d.join("mihomo-stdout.log");
        std::fs::write(&p, vec![b'a'; (MAX_LOG_BYTES + 1) as usize]).unwrap();
        rotate_if_large(&p);
        assert!(!p.exists());
        assert!(d.join("mihomo-stdout.old.log").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn reclaim_orphan_never_kills_unrelated_process() {
        let d = scratch("orphan");
        // 记录指向当前测试进程，但声称映像是别的文件 → 不是 mihomo，不得终止。
        let s = CoreSession {
            pid: std::process::id(),
            image_path: r"C:\fake\clash-edge-core.exe".into(),
            started_at: 0,
        };
        std::fs::write(session_path(&d), serde_json::to_vec(&s).unwrap()).unwrap();
        let r = reclaim_orphan(&d, Path::new(r"C:\fake\clash-edge-core.exe")).unwrap();
        assert!(!r);
        assert!(!session_path(&d).exists(), "stale record is cleared");
        // 损坏记录 / 缺失记录均安全
        std::fs::write(session_path(&d), b"{not json").unwrap();
        assert!(!reclaim_orphan(&d, Path::new(r"C:\x.exe")).unwrap());
        assert!(!reclaim_orphan(&d, Path::new(r"C:\x.exe")).unwrap());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn preflight_reports_owner_of_occupied_mixed_port() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let mut cfg = Config::default();
        cfg.general.mixed_port = port;
        let err = preflight(Path::new(r"C:\not\mihomo.exe"), &cfg).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains(&port.to_string()), "{}", msg);
        assert!(msg.contains(&std::process::id().to_string()), "{}", msg);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn preflight_picks_new_controller_port_when_occupied() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let busy = l.local_addr().unwrap().port();
        let mut cfg = Config::default();
        // mixed / dns 选两个空闲端口，避免与本机服务冲突
        cfg.general.mixed_port = free_local_port().unwrap();
        cfg.dns.enable = false;
        cfg.proxy.external_controller = format!("127.0.0.1:{}", busy);
        let pre = preflight(Path::new(r"C:\not\mihomo.exe"), &cfg).unwrap();
        let ov = pre.controller_override.expect("must override");
        assert_ne!(port_of(&ov), Some(busy));
    }
}
