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
                let mut validated = clashedge_core::config::merge_rules(loaded);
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
                let mut validated = clashedge_core::config::merge_rules(Config::default());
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
        self.set_config_with_durability(config, false)
    }

    pub fn set_config_durable(&mut self, config: Config) -> Result<()> {
        self.set_config_with_durability(config, true)
    }

    fn set_config_with_durability(&mut self, config: Config, durable: bool) -> Result<()> {
        let mut config = config;
        self.ensure_secure_secret(&mut config);
        if durable {
            write_config_durable(&self.config_path(), &config)?;
        } else {
            write_config(&self.config_path(), &config)?;
        }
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

    pub fn prepare_update(&self, value: serde_json::Value) -> Result<Config> {
        let config: Config = serde_json::from_value(value)?;
        crate::config::model::validate_external_controller(&config.proxy.external_controller)?;
        self.validate_update_proxies(&config)?;
        Ok(config)
    }

    pub fn preserve_secret_from(current: &Config, incoming: &mut Config) {
        if incoming.proxy.secret == crate::config::model::SECRET_REDACTED
            || incoming.proxy.secret.is_empty()
        {
            incoming.proxy.secret = current.proxy.secret.clone();
        }
    }

    pub fn validate_update_proxies(&self, config: &Config) -> Result<()> {
        config
            .dns
            .validate_nameserver_policy()
            .map_err(|e| Error::InvalidArgument(format!("dns.nameserver-policy 无效：{}", e)))?;
        // Repeated by the controller while holding its transaction lock: a
        // stale prepared snapshot must not restore a legacy node after removal.
        let current = self.get_config();
        let incoming_proxies = config.extra.get("proxies");
        if incoming_proxies != current.extra.get("proxies") {
            if let Some(proxies) = incoming_proxies.and_then(|v| v.as_sequence()) {
                clashedge_core::validate::validate_proxies_nodes(proxies).map_err(|error| {
                    Error::InvalidArgument(format!("extra.proxies 未通过节点校验：{}", error))
                })?;
            }
        }
        Ok(())
    }

    pub fn prepare_import(&self, yaml: String) -> Result<Config> {
        let config: Config = serde_norway::from_str(&yaml)
            .map_err(|e| Error::ConfigParse(format!("Invalid config YAML: {}", e)))?;
        config
            .dns
            .validate_nameserver_policy()
            .map_err(|e| Error::ConfigParse(format!("Invalid dns.nameserver-policy: {}", e)))?;
        crate::config::model::validate_external_controller(&config.proxy.external_controller)?;
        if let Some(proxies) = config.extra.get("proxies").and_then(|v| v.as_sequence()) {
            clashedge_core::validate::validate_proxies_nodes(proxies).map_err(|error| {
                Error::InvalidArgument(format!("extra.proxies 未通过节点校验：{}", error))
            })?;
        }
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

    pub fn config_path(&self) -> PathBuf {
        self.data_dir.join("config.yaml")
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }
}

impl Default for ConfigManager {
    fn default() -> Self {
        Self::new()
    }
}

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
        Ok(config) => {
            config.dns.validate_nameserver_policy().map_err(|e| {
                Error::ConfigParse(format!(
                    "config.yaml dns.nameserver-policy is invalid: {}",
                    e
                ))
            })?;
            Ok(config)
        }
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

/// 注意：`config.yaml` 是**应用配置**（AppConfig），完整保留应用级字段
pub fn write_config(config_path: &Path, config: &Config) -> Result<()> {
    let yaml = serde_norway::to_string(config)?;
    atomic_write(config_path, yaml.as_bytes())?;

    info!("Config written to: {:?}", config_path);
    Ok(())
}

pub fn write_config_durable(config_path: &Path, config: &Config) -> Result<()> {
    let yaml = serde_norway::to_string(config)?;
    crate::util::atomic::atomic_write_durable(config_path, yaml.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    /// extra.proxies 会在无激活 profile 时成为生效节点，任何更新入口注入
    /// 内网/本机 server 节点都必须被拒。
    #[test]
    fn prepare_update_rejects_unsafe_extra_proxies() {
        let manager = ConfigManager::default();
        let mut value = serde_json::to_value(Config::default()).unwrap();
        let obj = value.as_object_mut().unwrap();
        obj.insert(
            "proxies".to_string(),
            serde_json::json!([
                { "name": "n", "type": "ss", "server": "127.0.0.1", "port": 8388,
                  "cipher": "aes-128-gcm", "password": "x" }
            ]),
        );
        let error = manager.prepare_update(value).unwrap_err();
        assert!(error.to_string().contains("extra.proxies"), "got: {error}");

        let mut value = serde_json::to_value(Config::default()).unwrap();
        let obj = value.as_object_mut().unwrap();
        obj.insert(
            "proxies".to_string(),
            serde_json::json!([
                { "name": "n", "type": "ss", "server": "1.1.1.1", "port": 8388,
                  "cipher": "aes-128-gcm", "password": "x" }
            ]),
        );
        manager.prepare_update(value).unwrap();
    }

    #[test]
    fn prepare_update_allows_unrelated_edits_to_legacy_unsafe_proxies() {
        let manager = ConfigManager::default();
        let mut current = Config::default();
        current.extra.insert(
            serde_norway::Value::String("proxies".to_string()),
            serde_norway::from_str(
                "[{name: n, type: ss, server: 127.0.0.1, port: 8388, cipher: aes-128-gcm, password: x}]",
            )
            .unwrap(),
        );
        *manager.config.write() = current;

        let mut value = serde_json::to_value(manager.get_config()).unwrap();
        value.as_object_mut().unwrap().insert(
            "locale".to_string(),
            serde_json::Value::String("en-US".to_string()),
        );
        manager.prepare_update(value).unwrap();
    }

    #[test]
    fn redacted_secret_is_preserved_from_latest_locked_config() {
        let manager = ConfigManager::default();
        let mut value = serde_json::to_value(Config::default()).unwrap();
        value.as_object_mut().unwrap().insert(
            "secret".to_string(),
            serde_json::Value::String(crate::config::model::SECRET_REDACTED.to_string()),
        );
        let mut prepared = manager.prepare_update(value).unwrap();
        assert_eq!(prepared.proxy.secret, crate::config::model::SECRET_REDACTED);

        let mut latest = Config::default();
        latest.proxy.secret = "latest-secret".to_string();
        ConfigManager::preserve_secret_from(&latest, &mut prepared);

        assert_eq!(prepared.proxy.secret, "latest-secret");
    }

    #[test]
    fn locked_revalidation_rejects_stale_legacy_proxy_restore() {
        let manager = ConfigManager::default();
        let mut legacy = Config::default();
        legacy.extra.insert(
            serde_norway::Value::String("proxies".to_string()),
            serde_norway::from_str(
                "[{name: n, type: ss, server: 127.0.0.1, port: 8388, cipher: aes-128-gcm, password: x}]",
            )
            .unwrap(),
        );
        *manager.config.write() = legacy.clone();
        manager.validate_update_proxies(&legacy).unwrap();

        let mut removed = legacy.clone();
        removed
            .extra
            .remove(serde_norway::Value::String("proxies".to_string()));
        *manager.config.write() = removed;
        assert!(manager.validate_update_proxies(&legacy).is_err());

        let controller_path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/core/app_controller.rs");
        let controller = std::fs::read_to_string(controller_path).unwrap();
        let commit = controller
            .split("async fn commit_config_locked")
            .nth(1)
            .unwrap();
        assert!(commit.contains(".validate_update_proxies(&new_config)?;"));
        let restore = controller
            .split("pub async fn restore_backup")
            .nth(1)
            .unwrap()
            .split("pub async fn update_config_fields")
            .next()
            .unwrap();
        assert!(restore.contains("let _tx = self.tx.lock().await;"));
        assert!(restore.contains(".validate_update_proxies(config)"));
    }

    /// geodata-mode / profile 必须原样落盘（真实激活依赖 profile 持久化），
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

    /// read_config 必须剥离 BOM：否则 BOM 会被当作 YAML 内容，解析失败后以退出码 101 启动 panic。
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

    /// H1：重置走 set_config 统一兜底——占位密钥必须被轮换为随机密钥
    #[test]
    fn reset_rotates_placeholder_secret() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-reset-secret-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();

        mgr.set_config(Config::default()).unwrap();
        let cfg = mgr.get_config();
        assert_ne!(
            cfg.proxy.secret,
            crate::config::model::default_secret_placeholder(),
            "reset must not leave placeholder secret"
        );
        assert_eq!(
            cfg.proxy.secret.len(),
            32,
            "reset secret should be random 32 hex"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 落盘前必须被兜底轮换为非占位随机密钥。
    #[test]
    fn import_without_secret_rotates() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-import-secret-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();

        let imported = mgr
            .prepare_import("mixed-port: 7890\nmode: rule\n".to_string())
            .unwrap();
        mgr.set_config(imported).unwrap();
        let cfg = mgr.get_config();
        assert_ne!(
            cfg.proxy.secret,
            crate::config::model::default_secret_placeholder(),
            "import without secret must rotate"
        );
        assert_eq!(cfg.proxy.secret.len(), 32);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// H1：保存占位 / 空 secret 时必须被兜底轮换为非占位随机密钥。
    #[test]
    fn update_with_weak_secret_rotates() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-update-secret-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();

        let updated = mgr
            .prepare_update(serde_json::json!({
                "mixed-port": 7890,
                "secret": crate::config::model::default_secret_placeholder(),
            }))
            .unwrap();
        mgr.set_config(updated).unwrap();
        let cfg = mgr.get_config();
        assert_ne!(
            cfg.proxy.secret,
            crate::config::model::default_secret_placeholder(),
            "placeholder secret must be rotated"
        );
        assert_eq!(cfg.proxy.secret.len(), 32);

        let updated = mgr
            .prepare_update(serde_json::json!({
                "mixed-port": 7890,
                "secret": "",
            }))
            .unwrap();
        mgr.set_config(updated).unwrap();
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

    #[test]
    fn init_migrates_legacy_dns_to_split_policy() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-dns-mig-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        let legacy = "mixed-port: 7897\ndns:\n  nameserver:\n    - https://dns.alidns.com/dns-query\n    - https://doh.pub/dns-query\n";
        std::fs::write(&path, legacy).unwrap();

        let mut mgr = ConfigManager::new();
        mgr.init(&dir).unwrap();
        let cfg = mgr.get_config();
        assert_eq!(
            cfg.dns.nameserver,
            vec![
                "https://1.1.1.1/dns-query".to_string(),
                "https://8.8.8.8/dns-query".to_string()
            ]
        );
        assert!(cfg.dns.nameserver_policy.contains_key("geosite:cn,private"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// disk-first：set_config 落盘失败时内存必须保持旧值。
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
