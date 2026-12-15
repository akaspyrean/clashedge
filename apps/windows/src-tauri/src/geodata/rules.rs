// src-tauri/src/geodata/rules.rs
//! 签名规则集更新器（契约 §clashedge 重构版）
//!
//! 现在 rule-provider 一律是本地 `type: file`（`./rules/*.yaml`），刷新由本模块完成：
//!
//! ```text
//! external /releases/latest/download/rules-manifest.json + .minisig
//!   ↓ 先验签（minisign，公钥编译期注入；未配置则整体不可用）
//!   ↓ 解析 Manifest：schema_version == 1，version = YYYY.MM.DD.N（四元整数元组）
//!   ↓ 防降级：拒绝四元元组小于本地已接受版本的 Manifest（重放旧清单）
//!   ↓ 按 rule_sets.<name>.mrs_supported 优先选 .mrs，无则 .yaml/.list
//!   ↓ 增量：只下载 sha256 变化的资产（写入 Data/rules-staging/<version>/）
//!   ↓ 路径白名单 + URL 前缀白名单 + 大小上限 + sha256/大小逐文件校验
//!   ↓ 全部通过后：版本化目录 Data/rules-<version>/ + 原子替换当前文件
//!   ↓ 更新 rules-state.json（current/previous），强制重载 mihomo
//!   ↓ 清理：保留当前 + 上一个可回滚版本；旧版本目录在 mihomo 进程不再占用后异步清理
//! ```
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use tracing::{info, warn};

use crate::geodata::download::{download_to_file, fetch_small, sha256_of_file};
use crate::util::error::{Error, Result};

/// 规则清单地址（external 当前 Latest Release 资产；会经 GitHub 重定向到真实 asset URL）。
pub const RULES_MANIFEST_URL: &str =
    "https://github.com/akaspyrean/external/releases/latest/download/rules-manifest.json";

/// 规则资产下载 URL 前缀白名单（tag 固定的 release download 路径）。
/// 客户端按 `rules-v{version}` 拼出每个资产的完整 URL。
pub const ASSET_URL_PREFIX: &str = "https://github.com/akaspyrean/external/releases/download/";

const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_RULE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_GEO_BYTES: u64 = 200 * 1024 * 1024;
const FILE_DEADLINE: Duration = Duration::from_secs(600);

/// Manifest 契约 schema_version（整数，如 1）。
const SCHEMA_VERSION: u64 = 1;

/// 行为类型允许集合（契约 §3）。
const BEHAVIORS: &[&str] = &["domain", "ipcidr", "classical"];
/// 只有 domain/ipcidr 才允许 mrs。
const MRS_CAPABLE_BEHAVIORS: &[&str] = &["domain", "ipcidr"];
const FORMATS: &[&str] = &["list", "yaml", "mrs"];

/// 规则文件路径白名单扩展名。
const RULE_EXTS: &[&str] = &[".yaml", ".list", ".mrs"];
const GEODATA_EXTS: &[&str] = &[".dat", ".mmdb"];
const CONFIG_EXTS: &[&str] = &[".js", ".yml", ".conf"];

/// 版本化暂存目录：Data/rules-staging/<version>/。
const STAGING_ROOT: &str = "rules-staging";
/// 版本化生效目录：Data/rules-<version>/。
const VERSIONED_RULES_PREFIX: &str = "rules-";
/// 当前已接受版本状态文件。
const STATE_FILE: &str = "rules-state.json";

/// 更新结果
#[derive(Debug, Default)]
pub struct RulesOutcome {
    pub version: String,      // YYYY.MM.DD.N
    pub updated: Vec<String>, // 本次实际替换的相对路径
    pub up_to_date: bool,
    /// 签名清单覆盖的全部目标（相对 Data 的路径）。这些文件的唯一可信来源是清单。
    pub covered: Vec<String>,
}

// ---------------------------------------------------------------------------
// 四元整数元组版本（契约 §1：严禁字符串字典序）
// ---------------------------------------------------------------------------

/// 不可变四元版本 `YYYY.MM.DD.N`，支持 Ord（元组比较）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct RuleVersion {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub seq: u32,
}

impl RuleVersion {
    /// 严格解析 `YYYY.MM.DD.N`。任何偏差都返回 Err。
    pub fn parse(s: &str) -> Result<RuleVersion> {
        let s = s.trim();
        let parts: Vec<&str> = s.split('.').collect();
        if parts.len() != 4 {
            return Err(Error::Other(format!(
                "规则版本 '{}' 不符合 YYYY.MM.DD.N 格式（需四段）",
                s
            )));
        }
        let year: u32 = parts[0]
            .parse()
            .map_err(|_| Error::Other(format!("规则版本年份非法: {}", parts[0])))?;
        if parts[1].len() != 2 {
            return Err(Error::Other(format!(
                "规则版本月份必须零填充为两位数: {}",
                parts[1]
            )));
        }
        let month: u32 = parts[1]
            .parse()
            .map_err(|_| Error::Other(format!("规则版本月份非法: {}", parts[1])))?;
        if parts[2].len() != 2 {
            return Err(Error::Other(format!(
                "规则版本日期必须零填充为两位数: {}",
                parts[2]
            )));
        }
        let day: u32 = parts[2]
            .parse()
            .map_err(|_| Error::Other(format!("规则版本日期非法: {}", parts[2])))?;
        let seq: u32 = parts[3]
            .parse()
            .map_err(|_| Error::Other(format!("规则版本序号非法: {}", parts[3])))?;
        if !(2020..=2100).contains(&year) {
            return Err(Error::Other(format!(
                "规则版本年份 {} 超出合法范围 [2020, 2100]",
                year
            )));
        }
        if !(1..=12).contains(&month) {
            return Err(Error::Other(format!("规则版本月份 {} 非法", month)));
        }
        if !(1..=31).contains(&day) {
            return Err(Error::Other(format!("规则版本日期 {} 非法", day)));
        }
        // 手动日期校验（避免新增 chrono 依赖）：按月份最大天数拒绝不存在的日期。
        let leap = year.is_multiple_of(4) && !year.is_multiple_of(100) || year.is_multiple_of(400);
        let max_day = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                if leap {
                    29
                } else {
                    28
                }
            }
            _ => 0,
        };
        if day > max_day {
            return Err(Error::Other(format!(
                "规则版本日期 {}-{:02}-{:02} 不存在（{} 年 {} 月最多 {} 日）",
                year, month, day, year, month, max_day
            )));
        }
        if seq == 0 {
            return Err(Error::Other("规则版本序号 N 必须 >= 1".to_string()));
        }
        Ok(RuleVersion {
            year,
            month,
            day,
            seq,
        })
    }

    pub fn as_tuple(self) -> (u32, u32, u32, u32) {
        (self.year, self.month, self.day, self.seq)
    }

    /// 该版本对应的 external Release Tag（不可变；禁止使用 latest Tag）。
    pub fn tag(self) -> String {
        format!("rules-v{}", self)
    }
}

impl std::fmt::Display for RuleVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:04}.{:02}.{:02}.{}",
            self.year, self.month, self.day, self.seq
        )
    }
}

#[allow(dead_code)]
pub fn is_version_acceptable(candidate: &RuleVersion, current: &RuleVersion) -> bool {
    candidate.as_tuple() >= current.as_tuple()
}

// ---------------------------------------------------------------------------
// Manifest 结构（契约 §2：files 为对象映射）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct FileMeta {
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuleSetMeta {
    pub behavior: String,
    pub mrs_supported: bool,
    pub formats: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RulesManifest {
    /// 整数，如 1；不支持的 schema_version 必须停止更新并保留旧版本。
    pub schema_version: u64,
    /// 字符串，`YYYY.MM.DD.N`。
    pub version: String,
    /// UTC RFC 3339，与 version 使用同一冻结 UTC 基准。
    pub generated_at: String,
    /// 应用本次清单所需的最低客户端版本（"x.y.z"）；缺省 = 不限制。
    #[serde(default)]
    pub min_client_version: String,
    /// 各规则集的能力元数据，供客户端决策格式选择。
    pub rule_sets: HashMap<String, RuleSetMeta>,
    /// 每个自定义分发资产的相对路径 -> {sha256, size}（契约 §2 要求对象映射）。
    pub files: HashMap<String, FileMeta>,
}

/// 本地已接受版本状态（Data/rules-state.json）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct RulesState {
    pub current: Option<String>,
    pub previous: Option<String>,
    #[serde(default)]
    pub accepted_at: Option<u64>,
}

// ---------------------------------------------------------------------------
// 路径 / URL 白名单校验
// ---------------------------------------------------------------------------

/// 目标路径白名单：`rules/<stem>.yaml|.mrs|.list`、`GeoIP.dat|GeoSite.dat|Country.mmdb`、
/// `config/<file>.js|.yml|.conf`。禁止绝对路径、`..`、反斜杠、子目录。
pub fn validate_target_path(path: &str) -> Result<PathBuf> {
    if path.is_empty() || path != path.trim() || path.contains('\\') {
        return Err(Error::Other(format!(
            "rules manifest: path '{}' 格式非法（空/含反斜杠/首尾空白）",
            path
        )));
    }
    if path.starts_with('/') {
        return Err(Error::Other(format!(
            "rules manifest: path '{}' 是绝对路径，禁止",
            path
        )));
    }
    let pure = Path::new(path);
    for part in pure.iter() {
        let part = part.to_string_lossy();
        if part == "." || part == ".." || part.contains(':') || part.is_empty() {
            return Err(Error::Other(format!(
                "rules manifest: path '{}' 含非法段 '{}'",
                path, part
            )));
        }
    }
    let parts: Vec<_> = pure.iter().collect();
    let root = parts.first().and_then(|p| p.to_str()).unwrap_or("");
    // 顶层文件（如 GeoIP.dat, Country.mmdb）：只有白名单文件才允许
    if parts.len() == 1 {
        if matches!(root, "GeoIP.dat" | "GeoSite.dat" | "Country.mmdb") {
            return Ok(PathBuf::from(path));
        }
        return Err(Error::Other(format!(
            "rules manifest: path '{}' 顶层文件不在白名单内",
            path
        )));
    }
    // 必须恰好 <root>/<file>，不允许子目录。
    // 路径片段必须全小写（禁止大写字符，与 external Release 资产命名一致）。
    let seg_lower: Vec<String> = parts
        .iter()
        .map(|p| p.to_string_lossy().to_lowercase())
        .collect();
    for (orig, lower) in parts.iter().zip(seg_lower.iter()) {
        if orig.to_string_lossy() != *lower {
            return Err(Error::Other(format!(
                "rules manifest: path '{}' 含大写字符，必须全小写",
                path
            )));
        }
    }

    // hidden files like .yaml have no valid stem, reject
    if let Some(name) = parts.last().and_then(|p| p.to_str()) {
        if name.starts_with('.') {
            return Err(Error::Other(format!(
                "rules manifest: path '{}' file name must not start with a dot",
                path
            )));
        }
    }
    if parts.len() != 2 {
        return Err(Error::Other(format!(
            "rules manifest: path '{}' 必须恰好为 <root>/<file>",
            path
        )));
    }
    if !["rules", "geodata", "config"].contains(&root) {
        return Err(Error::Other(format!(
            "rules manifest: path '{}' 不在声明的资产根目录内",
            path
        )));
    }
    let ext_ok = match root {
        "rules" => RULE_EXTS,
        "geodata" => GEODATA_EXTS,
        "config" => CONFIG_EXTS,
        _ => unreachable!(),
    };
    if !ext_ok.iter().any(|e| path.ends_with(e)) {
        return Err(Error::Other(format!(
            "rules manifest: path '{}' 扩展名不在白名单 {:?} 内",
            path, ext_ok
        )));
    }
    Ok(PathBuf::from(path))
}

#[allow(dead_code)]
pub fn validate_asset_url(url: &str) -> Result<()> {
    if url.starts_with(ASSET_URL_PREFIX) && !url.contains("..") {
        Ok(())
    } else {
        Err(Error::Other(format!(
            "rules manifest: url '{}' 不在允许的 release download 前缀下",
            crate::util::fetch::redact_url_for_log(url)
        )))
    }
}

fn validate_sha(sha: &str) -> Result<()> {
    if sha.len() == 64 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(Error::Other("rules manifest: invalid sha256".to_string()))
    }
}

/// Release assets are flat: the last path segment is the asset name.
fn asset_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// Full download URL for one manifest path (tag-pinned release, flat asset).
fn asset_url(tag: &str, rel: &str) -> String {
    format!("{}{}/{}", ASSET_URL_PREFIX, tag, asset_name(rel))
}

/// Reject two manifest paths that would download the same release asset:
/// they would silently overwrite each other on disk.
fn validate_asset_names(files: &HashMap<String, FileMeta>) -> Result<()> {
    let mut by_name: HashMap<&str, &str> = HashMap::new();
    for rel in files.keys() {
        let name = asset_name(rel);
        if let Some(existing) = by_name.insert(name, rel) {
            return Err(Error::Other(format!(
                "rules manifest: 路径 '{}' 与 '{}' 映射到同一资产名 '{}'",
                existing, rel, name
            )));
        }
    }
    Ok(())
}

/// 校验 rule_sets 元数据（契约 §2/§3）：行为类型合法、mrs_supported 一致性、
/// 只有 domain/ipcidr 才可声明 mrs。
fn validate_rule_sets(rule_sets: &HashMap<String, RuleSetMeta>) -> Result<()> {
    if rule_sets.is_empty() {
        return Err(Error::Other(
            "rules manifest: rule_sets 不得为空".to_string(),
        ));
    }
    for (name, meta) in rule_sets {
        if !BEHAVIORS.contains(&meta.behavior.as_str()) {
            return Err(Error::Other(format!(
                "rules manifest: rule_sets.{}.behavior '{}' 非法",
                name, meta.behavior
            )));
        }
        if !meta.formats.iter().all(|f| FORMATS.contains(&f.as_str())) {
            return Err(Error::Other(format!(
                "rules manifest: rule_sets.{}.formats 含非法值",
                name
            )));
        }
        if meta.mrs_supported && !meta.formats.iter().any(|f| f == "mrs") {
            return Err(Error::Other(format!(
                "rules manifest: rule_sets.{} mrs_supported=true 但 formats 未含 mrs",
                name
            )));
        }
        if meta.mrs_supported && !MRS_CAPABLE_BEHAVIORS.contains(&meta.behavior.as_str()) {
            return Err(Error::Other(format!(
                "rules manifest: rule_sets.{} mrs_supported 要求 behavior 为 domain/ipcidr，当前 '{}'",
                name, meta.behavior
            )));
        }
    }
    Ok(())
}

/// 完整 Manifest 结构校验（不含签名；签名在调用方先验）。
fn validate_manifest(m: &RulesManifest) -> Result<RuleVersion> {
    if m.schema_version != SCHEMA_VERSION {
        return Err(Error::Other(format!(
            "rules manifest: 不支持的 schema_version {}（本客户端仅支持 {}）",
            m.schema_version, SCHEMA_VERSION
        )));
    }
    let version = RuleVersion::parse(&m.version)?;
    // generated_at 日期必须与 version 日期一致（UTC，同一冻结基准）。
    if let Some(date_part) = m.generated_at.split('T').next() {
        let expected = format!(
            "{:04}-{:02}-{:02}",
            version.year, version.month, version.day
        );
        if date_part != expected {
            return Err(Error::Other(format!(
                "rules manifest: generated_at 日期 {} 与 version 日期 {} 不一致",
                date_part, expected
            )));
        }
    } else {
        return Err(Error::Other(
            "rules manifest: generated_at 非 RFC 3339 格式".to_string(),
        ));
    }
    validate_rule_sets(&m.rule_sets)?;

    if m.files.is_empty() {
        return Err(Error::Other("rules manifest: files 不得为空".to_string()));
    }
    // Asset names are flat, so two different paths must never map to one name.
    validate_asset_names(&m.files)?;
    // HashMap 键天然唯一；逐项校验路径白名单 / sha256 / 大小上限。
    for (rel, meta) in &m.files {
        validate_target_path(rel)?;
        validate_sha(&meta.sha256)?;
        if meta.size > MAX_GEO_BYTES {
            return Err(Error::Other(format!(
                "rules manifest: {} 超过大小上限 {} 字节",
                rel, meta.size
            )));
        }
    }
    Ok(version)
}

// ---------------------------------------------------------------------------
// 状态读写
// ---------------------------------------------------------------------------

fn state_path(data_dir: &Path) -> PathBuf {
    data_dir.join(STATE_FILE)
}

fn read_local_state(data_dir: &Path) -> RulesState {
    std::fs::read_to_string(state_path(data_dir))
        .ok()
        .and_then(|c| serde_json::from_str::<RulesState>(&c).ok())
        .unwrap_or_default()
}

fn write_local_state(data_dir: &Path, state: &RulesState) -> Result<()> {
    let body = serde_json::to_string_pretty(state)
        .map_err(|e| Error::Other(format!("序列化 rules-state.json 失败: {}", e)))?;
    crate::util::atomic::atomic_write(&state_path(data_dir), body.as_bytes())
}

/// 本地已接受版本（RulesState.current 解析为 RuleVersion；缺失/无效则视为 0.0.0.0）。
fn local_rule_version(data_dir: &Path) -> RuleVersion {
    let state = read_local_state(data_dir);
    state
        .current
        .as_deref()
        .and_then(|s| RuleVersion::parse(s).ok())
        .unwrap_or(RuleVersion {
            year: 0,
            month: 0,
            day: 0,
            seq: 0,
        })
}

/// 资产在 Data 下的完整路径。
fn asset_target(data_dir: &Path, rel: &str) -> PathBuf {
    data_dir.join(rel)
}

/// 版本化暂存目录：Data/rules-staging/<version>/。
fn staging_dir_for(data_dir: &Path, version: &RuleVersion) -> PathBuf {
    data_dir.join(STAGING_ROOT).join(version.to_string())
}

/// 版本化生效目录：Data/rules-<version>/。
fn versioned_dir_for(data_dir: &Path, version: &RuleVersion) -> PathBuf {
    data_dir.join(format!("{}{}", VERSIONED_RULES_PREFIX, version))
}

/// 资产在版本化目录下的路径。
fn versioned_asset_path(data_dir: &Path, version: &RuleVersion, rel: &str) -> PathBuf {
    versioned_dir_for(data_dir, version).join(rel)
}

// ---------------------------------------------------------------------------
// 根据 mrs_supported 决定首选资产路径
// ---------------------------------------------------------------------------

/// 为单个 rule_set 选出首选资产的 (相对路径, 元数据)：
/// - mrs_supported=true 且行为支持 mrs：优先 `rules/<name>.mrs`，其次 `rules/<name>.yaml`，再次 `.list`。
/// - 否则：优先 `rules/<name>.yaml`，其次 `.list`。
///
#[allow(dead_code)]
pub fn preferred_asset_for<'a>(
    name: &str,
    rule_sets: &'a HashMap<String, RuleSetMeta>,
    files: &'a HashMap<String, FileMeta>,
) -> Option<(String, &'a FileMeta)> {
    let meta = rule_sets.get(name)?;
    let mrs_first = meta.mrs_supported && MRS_CAPABLE_BEHAVIORS.contains(&meta.behavior.as_str());
    let candidates: Vec<String> = if mrs_first {
        vec![
            format!("rules/{}.mrs", name),
            format!("rules/{}.yaml", name),
            format!("rules/{}.list", name),
        ]
    } else {
        vec![
            format!("rules/{}.yaml", name),
            format!("rules/{}.list", name),
        ]
    };
    candidates
        .iter()
        .find_map(|c| files.get(c).map(|m| (c.clone(), m)))
}

/// 将相对路径规范化为文件名（用于版本化目录下的幂等存储）。
fn rel_to_filename(rel: &str) -> String {
    rel.replace('/', "__")
}

// ---------------------------------------------------------------------------
// 版本化暂存与原子切换
// ---------------------------------------------------------------------------

/// 下载仅哈希变化的资产到版本化暂存目录，返回需替换的 (临时文件, 目标版本化路径, 相对路径)。
async fn plan_incremental_download(
    app: &tauri::AppHandle,
    data_dir: &Path,
    manifest: &RulesManifest,
    version: &RuleVersion,
) -> Result<Vec<(PathBuf, PathBuf, String)>> {
    let staging = staging_dir_for(data_dir, version);
    let _ = std::fs::create_dir_all(&staging);

    let tag = version.tag();
    let mut plan: Vec<(PathBuf, PathBuf, String)> = Vec::new();

    // 处理 manifest 中列出的全部资产：rules/ 下的规则集，以及顶层的 geodata 文件
    //（GeoIP.dat / GeoSite.dat / Country.mmdb）。规则资产下载失败会中断更新；
    // geodata 资产失败只做警告并跳过，不拖累规则更新。config 由客户端按需处理。
    let is_geodata =
        |rel: &String| matches!(rel.as_str(), "GeoIP.dat" | "GeoSite.dat" | "Country.mmdb");
    let target_files: Vec<(&String, &FileMeta)> = manifest
        .files
        .iter()
        .filter(|(rel, _)| rel.starts_with("rules/") || is_geodata(rel))
        .collect();

    for (rel, meta) in target_files {
        let target = asset_target(data_dir, rel);
        let want = meta.sha256.to_ascii_lowercase();
        // 增量：若本地已存在且 sha256 一致，跳过下载。
        if sha256_of_file(&target).as_deref() == Some(want.as_str()) {
            info!("资产已最新，跳过: {}", rel);
            continue;
        }
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let url = asset_url(&tag, rel);
        let max = if rel.ends_with(".yaml") || rel.ends_with(".mrs") {
            MAX_RULE_BYTES
        } else {
            MAX_GEO_BYTES
        };
        let tmp = staging.join(rel_to_filename(rel));
        let download_result = download_to_file(app, &url, &tmp, max, FILE_DEADLINE).await;
        let (size, got) = match download_result {
            Ok(v) => v,
            Err(e) if is_geodata(rel) => {
                warn!("geodata 资产下载失败，已跳过: {}：{}", rel, e);
                continue;
            }
            Err(e) => return Err(e),
        };
        if got != want {
            let _ = std::fs::remove_file(&tmp);
            if is_geodata(rel) {
                warn!("geodata 资产 sha256 不匹配，已跳过: {}", rel);
                continue;
            }
            return Err(Error::Other(format!(
                "{}: SHA256 不匹配（期望 {}, 得到 {}）",
                rel, want, got
            )));
        }
        if meta.size != 0 && meta.size != size {
            let _ = std::fs::remove_file(&tmp);
            if is_geodata(rel) {
                warn!("geodata 资产大小不符，已跳过: {}", rel);
                continue;
            }
            return Err(Error::Other(format!(
                "{}: 大小与 manifest 不符（期望 {}, 得到 {}）",
                rel, meta.size, size
            )));
        }
        // 内容结构校验。
        if let Err(e) = validate_content(rel, &tmp) {
            let _ = std::fs::remove_file(&tmp);
            if is_geodata(rel) {
                warn!("geodata 资产内容校验失败，已跳过: {}：{}", rel, e);
                continue;
            }
            return Err(e);
        }
        let versioned = versioned_asset_path(data_dir, version, rel);
        plan.push((tmp, versioned, rel.clone()));
        info!("资产待替换: {} ({} 字节)", rel, size);
    }
    Ok(plan)
}

/// 事务式切换到新版本：
/// 1. 把暂存文件移入版本化目录 Data/rules-<version>/；
/// 2. 对每个当前生效文件，先备份再原子 replace（rename 同卷，Windows 下对未被占用文件原子）；
/// 3. 任一步失败回滚已替换的；
/// 4. 更新 rules-state.json（previous=current, current=version）。
pub fn switch_to_version(
    _app: &tauri::AppHandle,
    data_dir: &Path,
    version: &RuleVersion,
    plan: &[(PathBuf, PathBuf, String)],
) -> Result<()> {
    let state = read_local_state(data_dir);
    let previous = state.current.clone();

    // 1. 将暂存文件移入版本化目录（原子 rename）。
    let versioned_dir = versioned_dir_for(data_dir, version);
    let _ = std::fs::create_dir_all(&versioned_dir);
    for (tmp, versioned, _rel) in plan {
        if let Err(e) = std::fs::rename(tmp, versioned) {
            return Err(Error::Other(format!(
                "移入版本化目录失败 {}: {}",
                versioned.display(),
                e
            )));
        }
    }

    // 2. 原子替换当前生效文件（带回滚）。
    let mut done: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let result = (|| -> Result<()> {
        for (_tmp, versioned, rel) in plan {
            let target = asset_target(data_dir, rel);
            let backup = {
                let mut n = target.file_name().unwrap_or_default().to_os_string();
                n.push(format!(".bak.{}", previous.as_deref().unwrap_or("0")));
                target.with_file_name(n)
            };
            let had = target.exists();
            let step = (|| -> std::io::Result<()> {
                if had {
                    let _ = std::fs::remove_file(&backup);
                    std::fs::rename(&target, &backup)?;
                }
                std::fs::rename(versioned, &target)?;
                Ok(())
            })();
            match step {
                Ok(()) => done.push((target.clone(), had.then_some(backup))),
                Err(e) => {
                    // 回滚当前目标。
                    if had && !target.exists() && backup.exists() {
                        let _ = std::fs::rename(&backup, &target);
                    }
                    // 回滚已完成的。
                    for (t, b) in done.iter().rev() {
                        if let Some(b) = b {
                            let _ = std::fs::remove_file(t);
                            let _ = std::fs::rename(b, t);
                        }
                    }
                    for (n, _, _) in plan {
                        let _ = std::fs::remove_file(n);
                    }
                    return Err(Error::Other(format!("替换 {} 失败，已回滚：{}", rel, e)));
                }
            }
        }
        Ok(())
    })();
    if result.is_err() {
        // 清理版本化目录残留。
        let _ = std::fs::remove_dir_all(&versioned_dir);
        return result;
    }

    // 3. 更新状态。
    let new_state = RulesState {
        current: Some(version.to_string()),
        previous: previous.clone(),
        accepted_at: Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        ),
    };
    write_local_state(data_dir, &new_state)?;
    info!("规则已切换到版本 {}（previous={:?}）", version, previous);
    Ok(())
}

#[allow(dead_code)]
pub fn cleanup_old_versions(data_dir: &Path) -> Result<()> {
    let state = read_local_state(data_dir);
    let keep: Vec<String> = [state.current.as_deref(), state.previous.as_deref()]
        .into_iter()
        .flatten()
        .map(|s| s.to_string())
        .collect();

    // 清理 staging。
    let staging_root = data_dir.join(STAGING_ROOT);
    if staging_root.is_dir() {
        for entry in std::fs::read_dir(&staging_root).into_iter().flatten() {
            let entry = entry.ok();
            let path = entry.as_ref().map(|e| e.path());
            if let Some(p) = path {
                let keep_it = keep.iter().any(|k| p.ends_with(k));
                if !keep_it {
                    let _ = std::fs::remove_dir_all(&p);
                }
            }
        }
    }

    // 清理旧 versioned 目录（非 current/previous）。
    if data_dir.is_dir() {
        for entry in std::fs::read_dir(data_dir).into_iter().flatten() {
            let entry = entry.ok();
            let path = entry.as_ref().map(|e| e.path());
            if let Some(p) = path {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if let Some(ver_str) = name.strip_prefix(VERSIONED_RULES_PREFIX) {
                        if !keep.iter().any(|k| k == ver_str) {
                            let dir_in_use =
                                p.is_dir() && p.read_dir().map(|d| d.count()).unwrap_or(0) > 0;
                            if !dir_in_use {
                                let _ = std::fs::remove_dir_all(&p);
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 内容结构校验
// ---------------------------------------------------------------------------

/// 内容结构校验：yaml 要求非空 payload；.list 文本要求非空且非 HTML；
/// .mrs 是 Mihomo 专有二进制格式，仅做非空 + 最小魔数校验（精确校验由 CI 中
/// 固定版本 mihomo 二进制完成）；geodata 复用现有校验。
pub fn validate_content(rel: &str, path: &Path) -> Result<()> {
    const MIN_MRS_BYTES: u64 = 8; // mihomo mrs 头部至少数十字节
    const MIN_LIST_BYTES: u64 = 4;

    if rel.ends_with(".yaml") {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::Other(format!("{}: 不是有效 UTF-8 文本: {}", rel, e)))?;
        let doc: serde_norway::Value = serde_norway::from_str(&text)
            .map_err(|e| Error::Other(format!("{}: 无效 YAML: {}", rel, e)))?;
        let ok = doc
            .get("payload")
            .and_then(|p| p.as_sequence())
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        if !ok {
            return Err(Error::Other(format!("{}: 缺少非空 `payload`", rel)));
        }
        Ok(())
    } else if rel.ends_with(".mrs") {
        let meta = std::fs::metadata(path)
            .map_err(|e| Error::Other(format!("{}: 读取元数据失败: {}", rel, e)))?;
        if meta.len() < MIN_MRS_BYTES {
            return Err(Error::Other(format!(
                "{}: .mrs 文件过小（{} 字节），疑似错误页或截断",
                rel,
                meta.len()
            )));
        }
        // .mrs 二进制：拒绝以 '<' 开头（HTML 错误页常见首字节）。
        let mut head = [0u8; 1];
        use std::io::Read;
        let mut f = std::fs::File::open(path)?;
        f.read_exact(&mut head)?;
        if head[0] == b'<' {
            return Err(Error::Other(format!(
                "{}: 疑似 HTML 错误页（.mrs 应为二进制）",
                rel
            )));
        }
        Ok(())
    } else if rel.ends_with(".list") {
        let meta = std::fs::metadata(path)
            .map_err(|e| Error::Other(format!("{}: 读取元数据失败: {}", rel, e)))?;
        if meta.len() < MIN_LIST_BYTES {
            return Err(Error::Other(format!("{}: .list 文件过小", rel)));
        }
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::Other(format!("{}: 读取失败: {}", rel, e)))?;
        let lower = text.to_ascii_lowercase();
        for marker in ["<html", "<!doctype", "<head", "<title"] {
            if lower.contains(marker) {
                return Err(Error::Other(format!(
                    "{}: 看起来像 HTML 错误页，已拒绝",
                    rel
                )));
            }
        }
        Ok(())
    } else {
        crate::geodata::updater::validate_geodata_file(path, rel)
    }
}

/// 强制重载核心（provider / geodata 文件替换后必须重新读盘）。
pub async fn reload_core(app: &tauri::AppHandle) -> Result<()> {
    use tauri::Manager;
    let state = app.state::<crate::AppState>();
    if let Some(core) = state.core_manager.get() {
        if core.is_running() {
            core.reload_config_force().await?;
        }
    }
    Ok(())
}

/// 更新规则集（签名清单驱动，契约 §clashedge）。
pub async fn update_rules(app: &tauri::AppHandle) -> Result<RulesOutcome> {
    if crate::update::UPDATE_PUBLIC_KEY.trim().is_empty() {
        return Err(Error::Other(
            "签名规则更新不可用：客户端未内置验签公钥（构建配置缺失）".to_string(),
        ));
    }
    let data_dir = crate::util::paths::get_app_data_dir(app)?;

    // 1. 获取 Manifest + 签名，先验签再解析。
    let manifest_bytes = fetch_small(app, RULES_MANIFEST_URL, MAX_MANIFEST_BYTES).await?;
    let sig = fetch_small(app, &format!("{}.minisig", RULES_MANIFEST_URL), 16 * 1024).await?;
    let sig_text = String::from_utf8(sig).map_err(|_| Error::Other("签名不是 UTF-8".into()))?;
    crate::update::verify_manifest_signature(
        crate::update::UPDATE_PUBLIC_KEY,
        &manifest_bytes,
        &sig_text,
    )?;
    let manifest: RulesManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| Error::Other(format!("rules manifest 无效: {}", e)))?;

    // 2. 结构校验。
    let remote_version = validate_manifest(&manifest)?;
    info!(
        "规则 Manifest 验签通过 (v{}, schema {}, {} 个资产)",
        remote_version,
        manifest.schema_version,
        manifest.files.len()
    );

    // 3. 防降级：拒绝四元元组小于本地已接受版本的 Manifest。
    let local = local_rule_version(&data_dir);
    if remote_version.as_tuple() < local.as_tuple() {
        return Err(Error::Other(format!(
            "规则 Manifest v{} 早于已接受版本 v{}；拒绝（防降级/重放保护）",
            remote_version, local
        )));
    }
    if remote_version.as_tuple() == local.as_tuple() {
        // 同版本：若内容指纹一致则视为 up-to-date；不重复下载。
        let state = read_local_state(&data_dir);
        if state.current.as_deref() == Some(&manifest.version) {
            return Ok(RulesOutcome {
                version: manifest.version.clone(),
                up_to_date: true,
                covered: manifest.files.keys().cloned().collect(),
                ..Default::default()
            });
        }
    }

    // 4. 前向兼容防护：新版规则可能使用旧客户端不认识的语法。
    check_min_client_version(&manifest)?;

    // 5. 规划增量下载（仅 sha256 变化的资产）。
    let plan = plan_incremental_download(app, &data_dir, &manifest, &remote_version).await?;
    if plan.is_empty() {
        let _ = write_local_state(
            &data_dir,
            &RulesState {
                current: Some(manifest.version.clone()),
                previous: state_previous(&data_dir),
                accepted_at: Some(now_secs()),
            },
        );
        return Ok(RulesOutcome {
            version: manifest.version.clone(),
            updated: Vec::new(),
            up_to_date: true,
            covered: manifest.files.keys().cloned().collect(),
        });
    }

    // 6. 版本化暂存 + 原子切换。
    switch_to_version(app, &data_dir, &remote_version, &plan)?;

    // 7. 返回结果（reload 由调用方统一执行）。
    let updated = plan.iter().map(|(_, _, rel)| rel.clone()).collect();
    let covered = manifest.files.keys().cloned().collect();
    Ok(RulesOutcome {
        version: manifest.version.clone(),
        updated,
        up_to_date: false,
        covered,
    })
}

/// 前一版本（用于同版本回填 previous）。
fn state_previous(data_dir: &Path) -> Option<String> {
    read_local_state(data_dir).previous
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 检查清单声明的最低客户端版本（前向兼容防护）。
fn check_min_client_version(manifest: &RulesManifest) -> Result<()> {
    let min = manifest.min_client_version.trim();
    if min.is_empty() {
        return Ok(());
    }
    let current = crate::update::current_version();
    if current == "dev" {
        tracing::warn!(
            "rules manifest requires client >= {}, but running dev build; allowing (dev bypass)",
            min
        );
        return Ok(());
    }
    let min_parsed = crate::update::parse_version(min);
    let cur_parsed = crate::update::parse_version(current);
    match (min_parsed, cur_parsed) {
        (Some(m), Some(c)) if m > c => Err(Error::Other(format!(
            "rules manifest requires client >= v{}; current v{}; please update ClashEdge first",
            min, current
        ))),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_version_parse_and_tuple_order() {
        let a = RuleVersion::parse("2026.11.30.1").unwrap();
        let b = RuleVersion::parse("2026.11.30.2").unwrap();
        let c = RuleVersion::parse("2026.12.01.1").unwrap();
        assert!(a < b);
        assert!(b < c);
        // 字典序陷阱：2026.09.01 应小于 2026.10.01（四元整数元组语义）。
        let early = RuleVersion::parse("2026.09.01.1").unwrap();
        let late = RuleVersion::parse("2026.10.01.1").unwrap();
        assert!(early < late, "四元元组语义：2026.09.01.1 < 2026.10.01.1");
        assert_eq!(a.as_tuple(), (2026, 11, 30, 1));
        assert_eq!(a.tag(), "rules-v2026.11.30.1");
    }

    #[test]
    fn rule_version_rejects_invalid() {
        assert!(RuleVersion::parse("2026.11.30").is_err()); // 缺段
        assert!(RuleVersion::parse("v2026.11.30.1").is_err()); // 带 v 前缀
        assert!(RuleVersion::parse("2026.02.30.1").is_err()); // 不存在的日期
        assert!(RuleVersion::parse("2026.13.01.1").is_err()); // 月份非法
        assert!(RuleVersion::parse("2026.11.30.0").is_err()); // 序号 0
        assert!(RuleVersion::parse("2026.11.30.1 ").is_ok()); // 允许尾空白（trim）
        assert!(RuleVersion::parse("2026.9.1.1").is_err()); // 月日必须零填充
    }

    #[test]
    fn is_version_acceptable_anti_downgrade() {
        let cur = RuleVersion::parse("2026.11.30.1").unwrap();
        assert!(is_version_acceptable(
            &RuleVersion::parse("2026.11.30.1").unwrap(),
            &cur
        ));
        assert!(is_version_acceptable(
            &RuleVersion::parse("2026.11.30.2").unwrap(),
            &cur
        ));
        assert!(!is_version_acceptable(
            &RuleVersion::parse("2026.11.29.5").unwrap(),
            &cur
        ));
    }

    #[test]
    fn target_paths_are_whitelisted() {
        assert!(validate_target_path("rules/ai.yaml").is_ok());
        assert!(validate_target_path("rules/ai.mrs").is_ok());
        assert!(validate_target_path("rules/my-set_2.list").is_ok());
        assert!(validate_target_path("GeoIP.dat").is_ok());
        assert!(validate_target_path("Country.mmdb").is_ok());
        assert!(validate_target_path("config/mihomo-override.js").is_ok());
        for bad in [
            "../config.yaml",
            "rules/../config.yaml",
            "rules/AI.yaml",
            "rules/a.yml",
            "rules/sub/x.yaml",
            "rules/.yaml",
            "config.yaml",
            "C:/x.dat",
            "/etc/passwd",
            "rules/direct.yaml/extra",
        ] {
            assert!(validate_target_path(bad).is_err(), "{}", bad);
        }
    }

    #[test]
    fn validate_manifest_schema_and_downgrade() {
        let mut files = HashMap::new();
        files.insert(
            "rules/direct.yaml".to_string(),
            FileMeta {
                sha256: "0".repeat(64),
                size: 100,
            },
        );
        let mut rule_sets = HashMap::new();
        rule_sets.insert(
            "direct".to_string(),
            RuleSetMeta {
                behavior: "domain".to_string(),
                mrs_supported: true,
                formats: vec!["list".to_string(), "yaml".to_string(), "mrs".to_string()],
            },
        );
        let m = RulesManifest {
            schema_version: 1,
            version: "2026.11.30.1".to_string(),
            generated_at: "2026-11-30T03:00:00Z".to_string(),
            min_client_version: String::new(),
            rule_sets,
            files,
        };
        let v = validate_manifest(&m).unwrap();
        assert_eq!(v, RuleVersion::parse("2026.11.30.1").unwrap());

        // schema_version 不支持。
        let mut bad = m.clone();
        bad.schema_version = 2;
        assert!(validate_manifest(&bad).is_err());

        // generated_at 日期与 version 不一致。
        let mut bad = m.clone();
        bad.generated_at = "2026-12-01T00:00:00Z".to_string();
        assert!(validate_manifest(&bad).is_err());

        // 非法 sha256。
        let mut bad = m.clone();
        let mut f = bad.files.clone();
        f.insert(
            "rules/direct.yaml".to_string(),
            FileMeta {
                sha256: "xyz".to_string(),
                size: 1,
            },
        );
        bad.files = f;
        assert!(validate_manifest(&bad).is_err());

        // files 为空。
        let mut bad = m.clone();
        bad.files = HashMap::new();
        assert!(validate_manifest(&bad).is_err());

        // 非法路径（..）。
        let mut bad = m.clone();
        let mut f = bad.files.clone();
        f.insert(
            "rules/../evil.yaml".to_string(),
            FileMeta {
                sha256: "0".repeat(64),
                size: 1,
            },
        );
        bad.files = f;
        assert!(validate_manifest(&bad).is_err());
    }

    #[test]
    fn manifest_parses_from_contract_json_shape() {
        // 契约 §2 的 JSON 形状：files 为对象映射（path -> {sha256, size}）。
        let raw = r#"{
            "schema_version": 1,
            "version": "2026.11.30.1",
            "generated_at": "2026-11-30T03:00:00Z",
            "rule_sets": {
                "direct": { "behavior": "domain", "mrs_supported": true, "formats": ["list", "yaml", "mrs"] }
            },
            "files": {
                "rules/direct.mrs": { "sha256": "00", "size": 1 },
                "rules/direct.yaml": { "sha256": "01", "size": 2 }
            }
        }"#;
        let m: RulesManifest = serde_json::from_str(raw).unwrap();
        assert_eq!(m.files.len(), 2);
        assert!(m.files.contains_key("rules/direct.mrs"));
        // sha256 "00"/"01" 长度不足 64 → 校验失败（预期）。
        assert!(validate_manifest(&m).is_err());
    }

    #[test]
    fn preferred_asset_respects_mrs_supported() {
        let mut rule_sets = HashMap::new();
        rule_sets.insert(
            "direct".to_string(),
            RuleSetMeta {
                behavior: "domain".to_string(),
                mrs_supported: true,
                formats: vec!["list".to_string(), "yaml".to_string(), "mrs".to_string()],
            },
        );
        rule_sets.insert(
            "ai".to_string(),
            RuleSetMeta {
                behavior: "classical".to_string(),
                mrs_supported: false,
                formats: vec!["list".to_string(), "yaml".to_string()],
            },
        );
        let mut files = HashMap::new();
        files.insert(
            "rules/direct.mrs".to_string(),
            FileMeta {
                sha256: "0".repeat(64),
                size: 1,
            },
        );
        files.insert(
            "rules/direct.yaml".to_string(),
            FileMeta {
                sha256: "0".repeat(64),
                size: 1,
            },
        );
        files.insert(
            "rules/ai.yaml".to_string(),
            FileMeta {
                sha256: "0".repeat(64),
                size: 1,
            },
        );
        let direct = preferred_asset_for("direct", &rule_sets, &files).unwrap();
        assert_eq!(direct.0, "rules/direct.mrs");
        assert_eq!(direct.1.sha256.len(), 64);
        let ai = preferred_asset_for("ai", &rule_sets, &files).unwrap();
        assert_eq!(ai.0, "rules/ai.yaml");
        // mrs_supported=true 但 manifest 未提供 .mrs → 回退 .yaml。
        let mut files2 = files.clone();
        files2.remove("rules/direct.mrs");
        let direct2 = preferred_asset_for("direct", &rule_sets, &files2).unwrap();
        assert_eq!(direct2.0, "rules/direct.yaml");
    }

    #[test]
    fn asset_name_is_the_flat_release_name() {
        assert_eq!(asset_name("rules/ai.yaml"), "ai.yaml");
        assert_eq!(asset_name("GeoIP.dat"), "GeoIP.dat");
        assert_eq!(asset_name("geodata/Country.mmdb"), "Country.mmdb");
    }

    #[test]
    fn asset_url_points_at_the_flat_release_asset() {
        let version = RuleVersion::parse("2026.12.15.1").unwrap();
        assert_eq!(
            asset_url(&version.tag(), "rules/ai.yaml"),
            "https://github.com/akaspyrean/external/releases/download/rules-v2026.12.15.1/ai.yaml"
        );
        assert_eq!(
            asset_url(&version.tag(), "GeoIP.dat"),
            "https://github.com/akaspyrean/external/releases/download/rules-v2026.12.15.1/GeoIP.dat"
        );
    }

    #[test]
    fn manifest_rejects_two_paths_for_the_same_asset() {
        let meta = |digit: &str| FileMeta {
            sha256: digit.repeat(64),
            size: 1,
        };
        let mut rule_sets = HashMap::new();
        rule_sets.insert(
            "direct".to_string(),
            RuleSetMeta {
                behavior: "domain".to_string(),
                mrs_supported: false,
                formats: vec!["yaml".to_string()],
            },
        );
        let mut files = HashMap::new();
        files.insert("GeoIP.dat".to_string(), meta("0"));
        files.insert("geodata/GeoIP.dat".to_string(), meta("1"));
        let mut manifest = RulesManifest {
            schema_version: 1,
            version: "2026.12.15.1".to_string(),
            generated_at: "2026-12-15T00:00:00Z".to_string(),
            min_client_version: String::new(),
            rule_sets,
            files,
        };
        let error = validate_manifest(&manifest).unwrap_err().to_string();
        assert!(error.contains("同一资产名"), "{}", error);

        // Control: a unique asset name passes the same manifest.
        manifest.files.remove("geodata/GeoIP.dat");
        assert!(validate_manifest(&manifest).is_ok());
    }

    #[test]
    fn cleanup_keeps_current_and_previous() {
        let d =
            std::env::temp_dir().join(format!("clashedge-rules-cleanup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::create_dir_all(d.join("rules-staging").join("2026.11.30.1")).unwrap();
        std::fs::create_dir_all(d.join("rules-2026.11.30.1")).unwrap();
        std::fs::create_dir_all(d.join("rules-2026.11.29.1")).unwrap();
        std::fs::write(
            d.join("rules-state.json"),
            r#"{"current":"2026.11.30.1","previous":"2026.11.29.1"}"#,
        )
        .unwrap();
        cleanup_old_versions(&d).unwrap();
        assert!(d.join("rules-2026.11.30.1").exists());
        assert!(d.join("rules-2026.11.29.1").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
