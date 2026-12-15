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
use crate::util::job::assign_child_to_job;
use crate::util::paths::sanitize_profile_name;
use crate::util::process::{owns_pid, port_owner, terminate_owned};
use clashedge_core::config::build_runtime_config_with_proxies as app_build_runtime_config_with_proxies;

/// 单个 mihomo 日志文件的轮转阈值
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

pub fn runtime_config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("runtime-config.yaml")
}

pub fn stdout_log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("logs").join("mihomo-stdout.log")
}

// ---------------------------------------------------------------------------
// runtime-config
// ---------------------------------------------------------------------------

/// 读取指定 Profile 的原始内容（名称经净化，防路径穿越）。
pub fn read_profile(data_dir: &Path, name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let safe = sanitize_profile_name(name).ok()?;
    std::fs::read_to_string(data_dir.join("profiles").join(format!("{}.yaml", safe))).ok()
}

/// 合并全部已启用订阅 → 统一节点池（跨订阅去重）→ 运行时 YAML。
/// 返回 `(yaml, 内容 sha256 前 16 位)`；单个订阅损坏只跳过该订阅。
pub fn runtime_config_yaml(data_dir: &Path, config: &Config) -> Result<(String, String)> {
    let enabled = crate::config::profile_state::enabled_profiles(data_dir, &config.general.profile);
    // Read every enabled body first so byte-identical subscriptions are
    // decoded once (parse_payloads) instead of once per profile.
    let mut contents: Vec<(String, String)> = Vec::new();
    for name in &enabled {
        match read_profile(data_dir, name) {
            Some(content) => contents.push((name.clone(), content)),
            None => warn!("Enabled subscription '{}' is missing; skipped", name),
        }
    }
    let parsed = clashedge_core::subscription_payload::parse_payloads(
        contents.iter().map(|(_, content)| content.as_str()),
    );
    // Traffic-aware source order: when several subscriptions are enabled, the
    // one with the most remaining quota owns duplicate display names and leads
    // the pool. Expired/exhausted subscriptions go last instead of silently
    // keeping priority. (Live per-connection rebalancing still needs the
    // controller's traffic counters.)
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
        match &parsed[index] {
            Ok(normalized) => {
                for warning in &normalized.warnings {
                    debug!("Subscription '{}': {}", name, warning);
                }
                inputs.push((name.clone(), normalized.proxies.clone()));
            }
            Err(error) => warn!(
                "Enabled subscription '{}' could not be parsed and was skipped: {}",
                name, error
            ),
        }
    }
    let pool = clashedge_core::node_pool::build_node_pool(&inputs);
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
        Some(pool.proxies())
    };
    // A host whose network has no IPv6 route cannot use IPv6 nameservers or
    // AAAA answers (routers often advertise IPv6 RA without working upstream).
    // Adapt the runtime copy only: the persisted user settings are untouched.
    let mut effective_config = config.clone();
    if clashedge_core::config::adapt_ipv6(
        &mut effective_config,
        clashedge_core::config::Ipv6Support {
            available: crate::util::route_watch::ipv6_available(),
        },
    ) {
        debug!("No IPv6 route on this host; IPv6 disabled in the runtime config");
    }
    // Windows uses a named pipe for the controller; other platforms use the
    // loopback TCP `external-controller` from AppConfig and must not carry one.
    #[cfg(windows)]
    let pipe = controller_pipe_name(&effective_config.proxy.secret);
    #[cfg(not(windows))]
    let pipe = String::new();
    let runtime = app_build_runtime_config_with_proxies(&effective_config, proxies, &pipe)
        .map_err(|e| Error::Other(format!("build runtime config: {}", e)))?;
    let yaml = serde_norway::to_string(&runtime)?;
    let digest = Sha256::digest(yaml.as_bytes());
    let hash: String = digest
        .iter()
        .take(8)
        .map(|b| format!("{:02x}", b))
        .collect();
    Ok((yaml, hash))
}

/// 生成并原子写入运行时配置，返回 `(路径, 内容 sha256 前 16 位)`。
/// 哈希用于"配置无实质变化则跳过热重载"（审计 B8）。
/// T12C 优化：内容哈希未变化时跳过磁盘写入（避免重复 I/O）。
pub fn write_runtime_config(data_dir: &Path, config: &Config) -> Result<(PathBuf, String)> {
    let (yaml, hash) = runtime_config_yaml(data_dir, config)?;
    let path = runtime_config_path(data_dir);
    // T12C 优化：内容哈希未变化时跳过磁盘写入（避免重复 I/O）。
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let existing_digest = Sha256::digest(existing.as_bytes());
        let existing_hash: String = existing_digest
            .iter()
            .take(8)
            .map(|b| format!("{:02x}", b))
            .collect();
        if existing_hash == hash {
            debug!(
                "Runtime config unchanged (hash {}); skipping disk write",
                hash
            );
            return Ok((path, hash));
        }
    }
    crate::util::atomic::atomic_write(&path, yaml.as_bytes())?;
    info!(
        "Runtime config written to {} (hash {})",
        crate::util::paths::redact_path_for_log(&path),
        hash
    );
    Ok((path, hash))
}

// ---------------------------------------------------------------------------
// 内置规则集文件兜底
// ---------------------------------------------------------------------------

/// 内置 rule-provider 是本地 `type: file`：文件缺失会让 mihomo 拒绝启动。
/// 启动前补齐缺失的内置规则文件——优先从随包的 `App/DefaultData/rules` 复制，
/// 否则写入一个只含占位规则的最小文件（保证内核能起来，签名更新器稍后补全）。
pub fn ensure_rule_files(data_dir: &Path) {
    let rules_dir = data_dir.join("rules");
    // 防御历史打包脚本 bug：若误写成普通文件，删掉后恢复为目录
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
    // 候选 2：开发构建——从 exe 目录逐级向上找仓库 build/assets/staging/rules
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

// ---------------------------------------------------------------------------
// geodata兜底（GeoIP.dat / GeoSite.dat / Country.mmdb）
// ---------------------------------------------------------------------------

/// geodata 缺失时 mihomo 会现场联网下载 GeoSite.dat，网络慢 / 不通会拖过启动
/// 超时，核心起不来（开发构建的全新数据目录实测踩中）。
/// 启动前补齐缺失文件：便携包 `App/DefaultData`（与规则集同源布局）→ 开发构建
/// 从 exe 目录向上找仓库 `build/assets/staging/geodata`。已存在的文件绝不覆盖
/// （可能比随包副本新，例如已通过「地理数据」更新过）。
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

    // 候选 1：便携包 App/DefaultData。
    let portable = crate::util::paths::portable_root().map(|r| r.join("App").join("DefaultData"));
    // 候选 2：开发构建——从 exe 目录逐级向上找仓库里的 staging geodata。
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

// ---------------------------------------------------------------------------
// core-session.json（孤儿回收凭据）
// ---------------------------------------------------------------------------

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

/// 子进程确认退出后清除会话记录。
pub fn clear_session(data_dir: &Path) {
    let _ = std::fs::remove_file(session_path(data_dir));
}

/// 回收上次会话遗留的孤儿 mihomo（应用被强杀/崩溃后内核仍在运行）。
/// 只终止"PID 仍存在且映像路径确认为本应用 mihomo"的进程；其余情况只清记录。
/// 返回是否终止了一个孤儿。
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
            // 进程已消失（竞态）或未在期限内退出——清记录；端口预检会兜底判断。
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

/// 运行中的内核持续追加写日志（`rotate_if_large` 只在启动时生效）。长时间运行 / debug 级别下
/// 日志会无限增长，这里在不打断子进程的前提下裁剪：把当前内容备份为 `.old.log` 后原地截断。
/// 子进程以追加模式持有句柄，截断后继续写到新的文件末尾。可能丢失复制与截断之间的几行。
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

/// 追加方式打开日志并写一行会话分隔，返回 `(文件, 打开前长度)`。
/// 追加而非 `File::create`：崩溃循环里不会覆盖第一次崩溃的现场。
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

/// spawn 结果：子进程 + 本次会话在 stdout 日志中的起始偏移
/// （端口冲突检测只读本会话新增的内容，避免历史会话的 bind 错误造成误报）。
pub struct Spawned {
    pub child: Child,
    pub stdout_offset: u64,
}

/// 启动 mihomo：`-d <data_dir> -f <runtime_config>`，stdout/stderr 追加到日志文件。
pub fn spawn_mihomo(mihomo_path: &Path, data_dir: &Path, runtime_config: &Path) -> Result<Spawned> {
    // Central guard covers both initial start and supervisor-driven restarts.
    crate::core::integrity::verify_core_binary(mihomo_path, data_dir)?;
    let logs_dir = data_dir.join("logs");
    let _ = std::fs::create_dir_all(&logs_dir);
    let (stdout_file, stdout_offset) =
        open_log_append(&logs_dir.join("mihomo-stdout.log"), "mihomo stdout")?;
    let (stderr_file, _) = open_log_append(&logs_dir.join("mihomo-stderr.log"), "mihomo stderr")?;

    let mut cmd = Command::new(mihomo_path);
    cmd.arg("-d").arg(data_dir).arg("-f").arg(runtime_config);
    cmd.current_dir(data_dir);
    cmd.stdout(std::process::Stdio::from(stdout_file))
        .stderr(std::process::Stdio::from(stderr_file));
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(Error::from)?;
    if let Some(pid) = child.id() {
        record_session(data_dir, pid, mihomo_path);
    }
    assign_child_to_job(&mut child).map_err(|e| {
        let _ = child.start_kill();
        Error::Other(format!(
            "failed to bind mihomo to kill-on-close job object: {e}"
        ))
    })?;
    Ok(Spawned {
        child,
        stdout_offset,
    })
}

/// 读取 stdout 日志中 `offset` 之后新增的内容。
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

// ---------------------------------------------------------------------------
// preflight：端口预检
// ---------------------------------------------------------------------------

/// 预检结果
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Preflight {
    /// TCP controller 端口被占用时改选的空闲地址（仅内存生效，见 lifecycle）。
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

/// 确保 `host:port` 可绑定。被本应用遗留的 mihomo 占用时回收它后重试；
/// 被其他进程占用时返回带进程名与 PID 的错误。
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
            // 本应用遗留的内核却无法终止：几乎总是权限问题——上次以管理员身份（TUN）运行，
            // 本次以普通权限启动，无权结束它。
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
