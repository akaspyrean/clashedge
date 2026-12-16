// src-tauri/src/config/persistence.rs
//! 配置文件读写与 ConfigManager
//! 负责：读取 Data/config.yaml、原子写入、旧版配置迁移、对外命令的数据源
//!
//! 单一数据源：`ConfigManager` 持有一个 `Arc<RwLock<Config>>`，
//! `CoreManager`（mihomo 运行时）共享同一个 Arc。所有读取/修改都走同一把锁，
//! 任何修改必须同时完成"内存修改 + 原子落盘"（见 `set_config` 等）。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use parking_lot::RwLock;
use tracing::{error, info, warn};

use crate::config::model::Config;
use crate::util::atomic::atomic_write;
use crate::util::error::{Error, Result};

pub struct ConfigManager {
    data_dir: PathBuf,
    config: Arc<RwLock<Config>>,
    degraded: AtomicBool,
}

impl ConfigManager {
    pub fn new() -> Self {
        Self {
            data_dir: PathBuf::new(),
            config: Arc::new(RwLock::new(Config::default())),
            degraded: AtomicBool::new(false),
        }
    }

    pub fn init(&mut self, data_dir: &Path) -> Result<()> {
        self.data_dir = data_dir.to_path_buf();
        match read_config(&self.config_path()) {
            Ok(loaded) => {
                self.degraded.store(false, Ordering::SeqCst);
                let mut validated = crate::core::config::merge_rules(loaded);
                let rotated = self.ensure_secure_secret(&mut validated);
                // C7: external-controller 必须是回环地址，防止导入/手动编辑把控制器指向远程
                crate::config::model::validate_external_controller(
                    &validated.proxy.external_controller,
                )?;
                if rotated {
                    info!("Rotating controller secret to a random value");
                    // 轮换必须落盘，否则下次启动又回到占位值、也无法认证重启后的核心。
                    self.set_config(validated)?;
                } else {
                    *self.config.write() = validated;
                }
            }
            Err(e) => {
                error!(
                    "Config load failed; entering degraded mode with defaults \
                     (original file preserved on disk): {}",
                    e
                );
                self.degraded.store(true, Ordering::SeqCst);
                let mut validated = crate::core::config::merge_rules(Config::default());
                self.ensure_secure_secret(&mut validated);
                *self.config.write() = validated;
            }
        }
        info!(
            "ConfigManager initialized at {}",
            crate::util::paths::redact_path_for_log(data_dir)
        );
        Ok(())
    }

    pub fn is_degraded(&self) -> bool {
        self.degraded.load(Ordering::SeqCst)
    }

    fn ensure_secure_secret(&self, config: &mut Config) -> bool {
        if crate::config::model::needs_secret_rotation(&config.proxy.secret) {
            config.proxy.secret = crate::config::model::generate_random_secret();
            true
        } else {
            false
        }
    }

    pub fn get_config(&self) -> Config {
        self.config.read().clone()
    }

    pub fn mixed_port(&self) -> u16 {
        self.config.read().general.mixed_port
    }

    pub fn config_handle(&self) -> Arc<RwLock<Config>> {
        self.config.clone()
    }

    pub fn set_config(&mut self, config: Config) -> Result<()> {
        let mut config = config;
        self.ensure_secure_secret(&mut config);
        write_config(&self.config_path(), &config)?;
        *self.config.write() = config;
        self.degraded.store(false, Ordering::SeqCst);
        Ok(())
    }

    pub fn set_config_unless_degraded(&mut self, config: Config) -> Result<bool> {
        if self.is_degraded() {
            *self.config.write() = config;
            return Ok(false);
        }
        self.set_config(config).map(|_| true)
    }

    pub fn confirm_overwrite_degraded(&mut self) -> Result<bool> {
        if !self.is_degraded() {
            return Ok(false);
        }
        let cfg = self.get_config();
        self.set_config(cfg)?;
        Ok(true)
    }

    pub fn update_config_with<F>(&mut self, f: F) -> Result<()>
    where
        F: FnOnce(&mut Config),
    {
        let mut config = self.get_config();
        f(&mut config);
        self.set_config(config)
    }

    pub fn prepare_update(&self, value: serde_json::Value) -> Result<Config> {
        let mut config: Config = serde_json::from_value(value)?;
        crate::config::model::validate_external_controller(&config.proxy.external_controller)?;
        if config.proxy.secret == crate::config::model::SECRET_REDACTED
            || config.proxy.secret.is_empty()
        {
            config.proxy.secret = self.get_config().proxy.secret;
        }
        Ok(config)
    }

    pub fn prepare_import(&self, yaml: String) -> Result<Config> {
        let config: Config = serde_norway::from_str(&yaml)
            .map_err(|e| Error::ConfigParse(format!("Invalid config YAML: {}", e)))?;
        crate::config::model::validate_external_controller(&config.proxy.external_controller)?;
        // SSRF 防护：rule-providers 中的 URL 必须通过同源/私网/IP 校验（复用订阅下载守卫）
        for (name, provider) in &config.rule_providers {
            if let Some(url) = provider.get("url").and_then(|v| v.as_str()) {
                crate::util::fetch::validate_url_sync(url).map_err(|e| {
                    Error::ConfigParse(format!("rule-provider '{}' URL invalid: {}", name, e))
                })?;
            }
        }
        Ok(config)
    }

    pub fn update_config(&mut self, value: serde_json::Value) -> Result<()> {
        let config = self.prepare_update(value)?;
        self.set_config(config)
    }

    pub fn reset_config(&mut self) -> Result<()> {
        self.set_config(Config::default())
    }

    pub fn export_config(&self) -> Result<String> {
        let yaml = serde_norway::to_string(&*self.config.read())?;
        Ok(yaml)
    }

    pub fn import_config(&mut self, yaml: String) -> Result<()> {
        let config = self.prepare_import(yaml)?;
        self.set_config(config)
    }

    pub fn config_path(&self) -> PathBuf {
        self.data_dir.join("config.yaml")
    }
}

impl Default for ConfigManager {
    fn default() -> Self {
        Self::new()
    }
}

/// 去除 UTF-8 BOM。Windows 记事本及部分编辑器保存 UTF-8 时会写 BOM
/// （0xEFBBBF），serde_norway 不认 BOM 开头，会解析失败进而触发迁移、
/// 最终导致启动 panic（退出码 101）。读取时统一剥离。
pub fn strip_utf8_bom(content: &str) -> &str {
    content.trim_start_matches('\u{feff}')
}

pub fn read_config(config_path: &Path) -> Result<Config> {
    if !config_path.exists() {
        info!("Config file not found, returning default config");
        return Ok(Config::default());
    }

    let content = std::fs::read_to_string(config_path)?;
    let content = strip_utf8_bom(&content);

    match serde_norway::from_str::<Config>(content) {
        Ok(config) => Ok(config),
        Err(parse_err) => {
            warn!(
                "Config parse failed ({}); backing up original before migration",
                parse_err
            );
            backup_corrupt_config(config_path);
            match crate::config::migration::migrate_content(content) {
                Ok(config) => {
                    info!("Config migrated in memory; new format persists on next save");
                    Ok(config)
                }
                Err(e) => Err(Error::ConfigParse(format!(
                    "config.yaml is invalid and could not be migrated: {} \
                     (original file preserved, see *.corrupt-*.bak)",
                    e
                ))),
            }
        }
    }
}

fn backup_corrupt_config(config_path: &Path) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let file_name = config_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "config.yaml".to_string());
    let prefix = format!("{}.corrupt-", file_name);
    let dir = config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let current = std::fs::read(config_path).ok();
    let mut existing: Vec<PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".bak"))
        })
        .collect();
    existing.sort();
    if let Some(cur) = &current {
        if existing
            .iter()
            .any(|p| std::fs::read(p).ok().as_ref() == Some(cur))
        {
            return;
        }
    }
    let excess = existing.len().saturating_sub(4);
    for old in existing.into_iter().take(excess) {
        let _ = std::fs::remove_file(old);
    }
    let backup = config_path.with_file_name(format!("{}.corrupt-{}.bak", file_name, stamp));
    match std::fs::copy(config_path, &backup) {
        Ok(_) => info!(
            "Original config backed up to {}",
            crate::util::paths::redact_path_for_log(&backup)
        ),
        Err(e) => error!(
            "Failed to back up corrupt config to {}: {}",
            crate::util::paths::redact_path_for_log(&backup),
            e
        ),
    }
}

pub fn find_corrupt_backup(config_path: &Path) -> Option<String> {
    let dir = config_path.parent()?;
    let file_name = config_path.file_name()?.to_string_lossy().to_string();
    let prefix = format!("{}.corrupt-", file_name);
    let mut backups: Vec<PathBuf> = dir
        .read_dir()
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().starts_with(&prefix))
                .unwrap_or(false)
        })
        .collect();
    backups.sort();
    backups.last().map(|p| p.to_string_lossy().to_string())
}

/// 原子写入配置文件：先写临时文件再重命名
///
/// 注意：`config.yaml` 是**应用配置**（AppConfig），完整保留应用级字段
/// （`profile` 激活名、`locale`、`geodata-mode`、`mixin-enabled` 等）。
/// mihomo 实际加载的是由 `core::config::build_runtime_config` 生成的
/// 独立运行时配置（runtime-config.yaml），应用配置不再直接喂给 mihomo，
/// 因此这里不再剔除任何字段——剔除应用级字段属于运行时配置生成阶段。
pub fn write_config(config_path: &Path, config: &Config) -> Result<()> {
    let yaml = serde_norway::to_string(config)?;
    atomic_write(config_path, yaml.as_bytes())?;

    info!("Config written to: {:?}", config_path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    /// config.yaml 是完整应用配置（AppConfig）：应用级字段
    /// geodata-mode / profile 必须原样落盘（真实激活依赖 profile 持久化），
    /// 同时保留 external-controller / secret / tun / dns 默认值，且能读回。
    #[test]
    fn write_config_keeps_full_app_config() {
        let mut config = Config::default();
        config.general.geodata_mode = serde_norway::Value::String("metax".to_string());
        config.general.profile = "DIRECT".to_string();
        config.proxy.external_controller = "127.0.0.1:50715".to_string();
        config.proxy.secret = "b1616fdd-63a8-44e9-b196-c63b68307a9b".to_string();

        let dir = std::env::temp_dir().join(format!(
            "clash-edge-persist-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");

        write_config(&path, &config).unwrap();
        let content = std::fs::read_to_string(&path).unwrap();

        // 应用级字段必须保留（写盘不再剔除）
        assert!(
            content.contains("geodata-mode: metax"),
            "geodata-mode should persist:\n{}",
            content
        );
        let has_top_level_profile = content.lines().any(|l| l.starts_with("profile:"));
        assert!(
            has_top_level_profile,
            "top-level profile must persist for activation:\n{}",
            content
        );
        assert!(
            content.contains("external-controller: 127.0.0.1:50715"),
            "missing controller:\n{}",
            content
        );
        assert!(
            content.contains("secret: b1616fdd-63a8-44e9-b196-c63b68307a9b"),
            "missing secret:\n{}",
            content
        );
        // 默认值必须有效：tun.stack=mixed（含 dns-hijack 默认）、dns nameserver 非空
        assert!(
            content.contains("stack: mixed"),
            "tun.stack should default to mixed:\n{}",
            content
        );
        assert!(
            content.contains("dns-hijack:") && content.contains("any:53"),
            "tun.dns-hijack should default to any:53 + tcp://any:53:\n{}",
            content
        );
        assert!(
            content.contains("listen: 127.0.0.1:9053"),
            "dns.listen should have a default:\n{}",
            content
        );
        assert!(
            content.contains("223.5.5.5"),
            "dns default-nameserver should be populated:\n{}",
            content
        );

        let loaded = read_config(&path).unwrap();
        assert_eq!(
            loaded.general.geodata_mode,
            serde_norway::Value::String("metax".to_string())
        );
        assert_eq!(loaded.general.profile, "DIRECT");
        assert_eq!(loaded.proxy.external_controller, "127.0.0.1:50715");
        assert_eq!(loaded.proxy.secret, "b1616fdd-63a8-44e9-b196-c63b68307a9b");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn init_rotates_fixed_default_secret() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-secret-rot-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();
        let cfg = mgr.get_config();
        assert_ne!(
            cfg.proxy.secret,
            crate::config::model::default_secret_placeholder()
        );
        assert_eq!(
            cfg.proxy.secret.len(),
            32,
            "random secret should be 32 hex chars"
        );
        let written = std::fs::read_to_string(mgr.config_path()).unwrap();
        assert!(
            written.contains(&cfg.proxy.secret),
            "rotated secret must persist:\n{}",
            written
        );

        let mut mgr2 = ConfigManager::new();
        mgr2.init(&dir).unwrap();
        let cfg2 = mgr2.get_config();
        assert_eq!(cfg2.proxy.secret, cfg.proxy.secret);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn init_rotates_legacy_hardcoded_secret() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-secret-legacy-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        let mut cfg = Config::default();
        cfg.proxy.secret = crate::config::model::default_secret_placeholder().to_string();
        write_config(&path, &cfg).unwrap();

        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();
        let loaded = mgr.get_config();
        assert_ne!(
            loaded.proxy.secret,
            crate::config::model::default_secret_placeholder()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// UTF-8 BOM 会令 serde_norway 解析失败并触发迁移（迁移重读仍带 BOM，
    /// 再解析失败）导致启动 panic 退出码 101。read_config 必须剥离 BOM。
    #[test]
    fn read_config_handles_utf8_bom() {
        let mut config = Config::default();
        config.general.mixed_port = 7897;
        let mut buf = Vec::new();
        buf.extend_from_slice(&[0xEF, 0xBB, 0xBF]); // UTF-8 BOM
        buf.extend_from_slice(serde_norway::to_string(&config).unwrap().as_bytes());

        let dir = std::env::temp_dir().join(format!(
            "clash-edge-bom-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        std::fs::write(&path, &buf).unwrap();

        let loaded = read_config(&path).unwrap();
        assert_eq!(
            loaded.general.mixed_port, 7897,
            "BOM should be stripped on read"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// H1：reset_config 走 set_config 统一兜底——重置后的占位密钥必须被轮换
    /// 为随机密钥（否则重置后控制器仍可被默认密钥接管）。
    #[test]
    fn reset_config_rotates_placeholder_secret() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-reset-secret-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();

        mgr.reset_config().unwrap();
        let cfg = mgr.get_config();
        assert_ne!(
            cfg.proxy.secret,
            crate::config::model::default_secret_placeholder(),
            "reset_config must not leave placeholder secret"
        );
        assert_eq!(
            cfg.proxy.secret.len(),
            32,
            "reset_config secret should be random 32 hex"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// H1：import_config 导入缺 secret 的 YAML——缺失键回落到占位值，
    /// 落盘前必须被兜底轮换为非占位随机密钥。
    #[test]
    fn import_config_without_secret_rotates() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-import-secret-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();

        mgr.import_config("mixed-port: 7890\nmode: rule\n".to_string())
            .unwrap();
        let cfg = mgr.get_config();
        assert_ne!(
            cfg.proxy.secret,
            crate::config::model::default_secret_placeholder(),
            "import without secret must rotate"
        );
        assert_eq!(cfg.proxy.secret.len(), 32);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// H1：update_config 传入占位 / 空 secret——必须被兜底轮换为非占位随机密钥。
    #[test]
    fn update_config_with_weak_secret_rotates() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-update-secret-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();

        mgr.update_config(serde_json::json!({
            "mixed-port": 7890,
            "secret": crate::config::model::default_secret_placeholder(),
        }))
        .unwrap();
        let cfg = mgr.get_config();
        assert_ne!(
            cfg.proxy.secret,
            crate::config::model::default_secret_placeholder(),
            "placeholder secret must be rotated"
        );
        assert_eq!(cfg.proxy.secret.len(), 32);

        mgr.update_config(serde_json::json!({
            "mixed-port": 7890,
            "secret": "",
        }))
        .unwrap();
        let cfg = mgr.get_config();
        assert_ne!(cfg.proxy.secret, "", "empty secret must be rotated");
        assert_eq!(cfg.proxy.secret.len(), 32);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_config_errors_and_backs_up() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-corrupt-bak-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        let garbage = "app: [unclosed\n  broken";
        std::fs::write(&path, garbage).unwrap();

        assert!(read_config(&path).is_err(), "corrupt config must error");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            garbage,
            "original file must stay untouched"
        );
        let has_backup = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains(".corrupt-"));
        assert!(has_backup, "a .corrupt-*.bak backup must exist");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_corrupt_backup_locates_latest_backup() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-findbak-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        std::fs::write(&path, "app: [unclosed\n  broken").unwrap();
        assert!(read_config(&path).is_err());

        let backup = find_corrupt_backup(&path);
        assert!(
            backup.is_some(),
            "a .corrupt-*.bak backup must be discoverable"
        );
        let backup_path = std::path::PathBuf::from(backup.unwrap());
        assert!(
            backup_path.exists() && backup_path.is_file(),
            "reported backup must actually exist"
        );
        assert!(
            backup_path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("config.yaml.corrupt-"),
            "backup name must follow the .corrupt-<ts>.bak pattern"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn degraded_internal_writes_never_touch_disk_until_confirmed() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-degraded-guard-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        let garbage = "app: [unclosed";
        std::fs::write(&path, garbage).unwrap();

        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();
        assert!(mgr.is_degraded());

        let mut cfg = mgr.get_config();
        cfg.general.system_proxy = true;
        assert!(!mgr.set_config_unless_degraded(cfg).unwrap());
        assert!(mgr.get_config().general.system_proxy, "memory updated");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), garbage);
        assert!(mgr.is_degraded());

        assert!(mgr.confirm_overwrite_degraded().unwrap());
        assert!(!mgr.is_degraded());
        assert_ne!(std::fs::read_to_string(&path).unwrap(), garbage);
        assert!(!mgr.confirm_overwrite_degraded().unwrap());
        let cfg = mgr.get_config();
        assert!(mgr.set_config_unless_degraded(cfg).unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn init_enters_degraded_mode_on_corrupt_config() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-degraded-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        let garbage = "app: [unclosed";
        std::fs::write(&path, garbage).unwrap();

        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();
        assert!(mgr.is_degraded(), "must be in degraded mode");
        assert_eq!(mgr.get_config().general.mixed_port, 7890);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            garbage,
            "degraded mode must not overwrite the original file"
        );

        let mut replacement = mgr.get_config();
        replacement.general.mixed_port = 7891;
        mgr.set_config(replacement).unwrap();
        assert!(
            !mgr.is_degraded(),
            "explicit successful save exits degraded mode"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn init_migrates_legacy_flat_config() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-legacy-mig-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        let legacy = "mixed-port: 7897\nallow-lan: true\nexternal-controller: 127.0.0.1:9091\n";
        std::fs::write(&path, legacy).unwrap();

        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();
        assert!(!mgr.is_degraded());
        let cfg = mgr.get_config();
        assert_eq!(cfg.general.mixed_port, 7897);
        assert!(cfg.general.allow_lan);
        assert_eq!(cfg.proxy.external_controller, "127.0.0.1:9091");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// disk-first：set_config 落盘失败时内存必须保持旧值。
    /// 通过把 config.yaml 替换成目录来制造写入失败（rename 到目录路径必然失败）。
    #[test]
    fn set_config_disk_failure_keeps_memory_consistent() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-diskfirst-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();

        std::fs::remove_file(mgr.config_path()).unwrap();
        std::fs::create_dir_all(mgr.config_path()).unwrap();

        let mut new_cfg = mgr.get_config();
        new_cfg.general.mixed_port = 8080;
        assert!(
            mgr.set_config(new_cfg).is_err(),
            "write to a directory path must fail"
        );
        assert_eq!(
            mgr.get_config().general.mixed_port,
            7890,
            "memory must keep the old value when the disk write fails"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
