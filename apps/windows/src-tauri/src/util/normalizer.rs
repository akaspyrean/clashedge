use clashedge_core::normalize::{append_prefixed, MAX_NODE_COUNT};
use serde_norway::Value;
use tauri::AppHandle;

use crate::util::error::{Error, Result};

pub use clashedge_core::normalize::NormalizedSubscription;

const MAX_PROVIDER_BYTES: u64 = 10 * 1024 * 1024;
const MAX_TOTAL_PROVIDER_BYTES: u64 = 20 * 1024 * 1024;
const TOTAL_NORMALIZE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

pub async fn normalize_subscription(app: &AppHandle, body: &str) -> Result<NormalizedSubscription> {
    tokio::time::timeout(TOTAL_NORMALIZE_TIMEOUT, normalize_inner(app, body))
        .await
        .map_err(|_| Error::Subscription("Subscription normalization timed out".to_string()))?
}

/// 应用内置分组名 / mihomo 保留策略名：节点不得与之同名，否则 mihomo 启动时
/// 报重名或内置组引用错乱。
/// 组名来自 shared/product.json（build.rs 生成），与 config::model 同源（D4-4）。
pub const RESERVED_NODE_NAMES: &[&str] = &[
    "DIRECT",
    "REJECT",
    "REJECT-DROP",
    "PASS",
    "COMPATIBLE",
    "GLOBAL",
    crate::config::model::product_data::GROUP_LADDER,
    crate::config::model::product_data::GROUP_AI,
    crate::config::model::product_data::GROUP_MEDIA,
    crate::config::model::product_data::GROUP_MANUAL,
    crate::config::model::product_data::GROUP_AUTO,
    "美国优选",
];

fn finalize(proxies: Vec<Value>, warnings: Vec<String>) -> Result<NormalizedSubscription> {
    clashedge_core::normalize::finalize(proxies, warnings, RESERVED_NODE_NAMES, MAX_NODE_COUNT)
        .map_err(|e| Error::Subscription(e.to_string()))
}

fn try_uri_list(body: &str) -> Option<Result<NormalizedSubscription>> {
    if !crate::util::uri_list::looks_like_uri_list(body) {
        return None;
    }
    let parsed = crate::util::uri_list::parse(body);
    if parsed.proxies.is_empty() {
        return Some(Err(Error::Subscription(format!(
            "订阅是分享链接列表，但没有可用节点：{}",
            parsed.warnings.join("；")
        ))));
    }
    Some(finalize(parsed.proxies, parsed.warnings))
}

async fn normalize_inner(app: &AppHandle, body: &str) -> Result<NormalizedSubscription> {
    let value: Value = match serde_norway::from_str(body) {
        Ok(v) => v,
        Err(e) => {
            if let Some(r) = try_uri_list(body) {
                return r;
            }
            return Err(Error::Subscription(format!(
                "Invalid subscription YAML: {}",
                e
            )));
        }
    };
    let Some(map) = value.as_mapping() else {
        if let Some(r) = try_uri_list(body) {
            return r;
        }
        return Err(Error::Subscription(
            "Subscription root must be a YAML mapping, or a Base64 / share-link (ss:// vmess:// vless:// trojan:// hysteria2:// tuic://) list"
                .to_string(),
        ));
    };

    let mut warnings: Vec<String> = Vec::new();
    let mut proxies: Vec<Value> = Vec::new();

    if let Some(seq) = map.get("proxies").and_then(|v| v.as_sequence()) {
        proxies.extend(seq.iter().cloned());
    }

    if let Some(providers) = map.get("proxy-providers").and_then(|v| v.as_mapping()) {
        validate_provider_count(providers.len())?;
        let mut total_bytes: u64 = 0;
        for (name_val, prov_val) in providers {
            let name = name_val.as_str().unwrap_or("").to_string();
            let Some(prov_map) = prov_val.as_mapping() else {
                warnings.push(format!("provider '{}' is not a mapping; skipped", name));
                continue;
            };
            let ptype = prov_map
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("compatible")
                .to_ascii_lowercase();
            match ptype.as_str() {
                "http" | "compatible" => {
                    match expand_http_provider(app, &name, prov_map, &mut total_bytes).await {
                        Ok(nodes) => append_prefixed(&mut proxies, &name, nodes),
                        Err(e) => warnings.push(format!(
                            "http provider '{}' could not be expanded: {}",
                            name, e
                        )),
                    }
                }
                "inline" => {
                    let nodes = prov_map
                        .get("proxies")
                        .and_then(|v| v.as_sequence())
                        .cloned()
                        .unwrap_or_default();
                    append_prefixed(&mut proxies, &name, nodes);
                }
                "file" => match expand_file_provider(app, &name, prov_map) {
                    Ok(nodes) => append_prefixed(&mut proxies, &name, nodes),
                    Err(e) => warnings.push(format!(
                        "file provider '{}' could not be expanded: {}",
                        name, e
                    )),
                },
                other => warnings.push(format!(
                    "provider '{}' has unsupported type '{}'; skipped",
                    name, other
                )),
            }
        }
    }

    if proxies.is_empty() && map.contains_key("proxy-providers") && !warnings.is_empty() {
        return Err(Error::Subscription(format!(
            "订阅声明了 proxy-providers，但未能展开任何节点：{}",
            warnings.join("；")
        )));
    }

    finalize(proxies, warnings)
}

fn validate_provider_count(count: usize) -> Result<()> {
    clashedge_core::normalize::validate_provider_count(count)
        .map_err(|e| Error::Subscription(e.to_string()))
}

async fn expand_http_provider(
    app: &AppHandle,
    name: &str,
    prov_map: &serde_norway::Mapping,
    total_bytes: &mut u64,
) -> Result<Vec<Value>> {
    let url = prov_map
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Subscription(format!("http provider '{}' has no url", name)))?;

    crate::util::fetch::validate_url_app(app, url).await?;

    let mut resp = crate::util::fetch::get_direct_first(app, url).await?;
    if !resp.status().is_success() {
        return Err(Error::Subscription(format!("HTTP {}", resp.status())));
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_PROVIDER_BYTES {
            return Err(Error::Subscription(format!(
                "provider response exceeds {} bytes",
                MAX_PROVIDER_BYTES
            )));
        }
    }
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > MAX_PROVIDER_BYTES {
            return Err(Error::Subscription(format!(
                "provider response exceeds {} bytes",
                MAX_PROVIDER_BYTES
            )));
        }
        *total_bytes += chunk.len() as u64;
        if *total_bytes > MAX_TOTAL_PROVIDER_BYTES {
            return Err(Error::Subscription(format!(
                "total provider bytes {} exceed limit of {}",
                *total_bytes, MAX_TOTAL_PROVIDER_BYTES
            )));
        }
    }
    let text = String::from_utf8(bytes)
        .map_err(|e| Error::Subscription(format!("provider response not UTF-8: {}", e)))?;

    let doc: Value = serde_norway::from_str(&text)
        .map_err(|e| Error::Subscription(format!("provider YAML invalid: {}", e)))?;
    Ok(doc
        .as_mapping()
        .and_then(|m| m.get("proxies"))
        .and_then(|v| v.as_sequence())
        .cloned()
        .unwrap_or_default())
}

fn expand_file_provider(
    app: &AppHandle,
    name: &str,
    prov_map: &serde_norway::Mapping,
) -> Result<Vec<Value>> {
    let path = prov_map
        .get("path")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::Subscription(format!("file provider '{}' has no path", name)))?;

    let p = std::path::Path::new(path);
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(Error::Subscription(format!(
            "file provider '{}' path is not a safe relative path",
            name
        )));
    }
    let ext_ok = p.extension().and_then(|e| e.to_str()).map(|e| {
        let e = e.to_ascii_lowercase();
        e == "yaml" || e == "yml"
    }) == Some(true);
    if !ext_ok {
        return Err(Error::Subscription(format!(
            "file provider '{}' path must be a .yaml/.yml file",
            name
        )));
    }

    let base = crate::util::paths::get_app_data_dir(app)
        .map_err(|e| Error::Subscription(format!("cannot resolve data dir: {}", e)))?;
    let base_canon = base
        .canonicalize()
        .map_err(|e| Error::Subscription(format!("cannot canonicalize data dir: {}", e)))?;
    let full = base.join(p);
    let full_canon = full.canonicalize().map_err(|e| {
        Error::Subscription(format!(
            "file provider '{}' unreadable (cannot canonicalize): {}",
            name, e
        ))
    })?;
    if !full_canon.starts_with(&base_canon) {
        return Err(Error::Subscription(format!(
            "file provider '{}' escapes data dir",
            name
        )));
    }
    let text = std::fs::read_to_string(&full_canon)
        .map_err(|e| Error::Subscription(format!("file provider '{}' unreadable: {}", name, e)))?;
    let doc: Value = serde_norway::from_str(&text)
        .map_err(|e| Error::Subscription(format!("provider YAML invalid: {}", e)))?;
    Ok(doc
        .as_mapping()
        .and_then(|m| m.get("proxies"))
        .and_then(|v| v.as_sequence())
        .cloned()
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clashedge_core::normalize::MAX_PROVIDER_COUNT;

    #[test]
    fn provider_fixture_inline_and_classification() {
        let body = r#"
proxies:
  - name: Top1
    type: ss
    server: 1.1.1.1
    port: 8388
    cipher: aes-128-gcm
    password: a
proxy-providers:
  inlineP:
    type: inline
    proxies:
      - name: Inline1
        type: ss
        server: 2.2.2.2
        port: 8388
        cipher: aes-128-gcm
        password: b
  weird:
    type: made-up
    url: https://example.com/x.yaml
  webP:
    type: http
    url: https://example.com/nodes.yaml
"#;
        let value: Value = serde_norway::from_str(body).unwrap();
        let map = value.as_mapping().unwrap();

        // 顶层 proxies 原样抽取
        let top: Vec<Value> = map
            .get("proxies")
            .and_then(|v| v.as_sequence())
            .cloned()
            .unwrap_or_default();
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].get("name").and_then(|v| v.as_str()), Some("Top1"));

        // provider 数量：3 个（inlineP/weird/webP），合法
        let providers = map
            .get("proxy-providers")
            .and_then(|v| v.as_mapping())
            .unwrap();
        assert!(validate_provider_count(providers.len()).is_ok());

        // inline provider 内嵌节点可抽取，经 append_prefixed 加前缀
        let inline_nodes = providers
            .get(serde_norway::Value::String("inlineP".into()))
            .and_then(|v| v.as_mapping())
            .and_then(|m| m.get("proxies"))
            .and_then(|v| v.as_sequence())
            .cloned()
            .unwrap_or_default();
        assert_eq!(inline_nodes.len(), 1);
        let mut out = Vec::new();
        append_prefixed(&mut out, "inlineP", inline_nodes);
        assert_eq!(
            out[0].get("name").and_then(|v| v.as_str()),
            Some("inlineP-Inline1")
        );

        // unsupported type 会被跳过、发出警告（不进入节点集）
        let weird_type = providers
            .get(serde_norway::Value::String("weird".into()))
            .and_then(|v| v.as_mapping())
            .and_then(|m| m.get("type"))
            .and_then(|v| v.as_str())
            .unwrap()
            .to_ascii_lowercase();
        assert_eq!(weird_type, "made-up");
        assert!(
            !matches!(
                weird_type.as_str(),
                "http" | "compatible" | "file" | "inline"
            ),
            "unsupported type should not be network/inline"
        );
    }

    /// 订阅兼容性 fixtures：超过 32 个 provider 的恶意订阅被拒绝。
    #[test]
    fn provider_fixture_too_many_is_rejected() {
        let mut body = String::from("proxy-providers:\n");
        for i in 0..(MAX_PROVIDER_COUNT + 1) {
            body.push_str(&format!(
                "  p{}:\n    type: http\n    url: https://example.com/{}.yaml\n",
                i, i
            ));
        }
        let value: Value = serde_norway::from_str(&body).unwrap();
        let providers = value
            .as_mapping()
            .unwrap()
            .get("proxy-providers")
            .unwrap()
            .as_mapping()
            .unwrap();
        assert!(
            validate_provider_count(providers.len()).is_err(),
            "{} providers must be rejected (limit {})",
            providers.len(),
            MAX_PROVIDER_COUNT
        );
    }

    /// 订阅兼容性 fixtures：数组根不是 mapping，也不是分享链接列表 → 仍被拒绝。
    #[test]
    fn non_mapping_root_is_rejected() {
        let value: Value = serde_norway::from_str("- item1\n- item2\n").unwrap();
        assert!(value.as_mapping().is_none(), "array root is not a mapping");
        assert!(try_uri_list("- item1\n- item2\n").is_none());
    }

    /// B7：保留名节点被改名，重名保留首个，分享链接列表可直接归一化。
    #[test]
    fn finalize_renames_reserved_and_dedupes() {
        let node = |n: &str| -> Value {
            serde_norway::from_str(&format!(
                "name: \"{}\"\ntype: ss\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
                n
            ))
            .unwrap()
        };
        let out = finalize(
            vec![node("DIRECT"), node("人工优选"), node("ok"), node("ok")],
            vec![],
        )
        .unwrap();
        let names: Vec<&str> = out
            .proxies
            .iter()
            .filter_map(|n| n.get("name").and_then(|v| v.as_str()))
            .collect();
        assert_eq!(names, vec!["DIRECT (node)", "人工优选 (node)", "ok"]);
        assert_eq!(out.warnings.len(), 2);
    }

    #[test]
    fn uri_list_body_normalizes_without_network() {
        let r = try_uri_list("trojan://pw@a.example:443#A\ntrojan://pw@b.example:443#B\n")
            .expect("recognized")
            .expect("ok");
        assert_eq!(r.proxies.len(), 2);
        let bad = try_uri_list("ftp://x\nss://\n").map(|r| r.is_err());
        assert_eq!(bad, Some(true));
    }

    // ---- Golden files driven test (D4: shared fixtures) ----

    /// 离线归一化：仅走不需要 AppHandle 的路径（顶层 proxies + inline provider + URI 列表）。
    /// http / file / compatible provider 需要网络/AppHandle，离线测试跳过。
    fn normalize_offline(body: &str) -> Result<NormalizedSubscription> {
        if let Some(r) = try_uri_list(body) {
            return r;
        }
        let value: Value = serde_norway::from_str(body)
            .map_err(|e| Error::Subscription(format!("Invalid YAML: {}", e)))?;
        let map = value.as_mapping().ok_or_else(|| {
            Error::Subscription("Subscription root must be a YAML mapping".to_string())
        })?;
        let mut proxies: Vec<Value> = Vec::new();
        if let Some(seq) = map.get("proxies").and_then(|v| v.as_sequence()) {
            proxies.extend(seq.iter().cloned());
        }
        if let Some(providers) = map.get("proxy-providers").and_then(|v| v.as_mapping()) {
            for (name_val, prov_val) in providers {
                let name = name_val.as_str().unwrap_or("");
                let Some(prov_map) = prov_val.as_mapping() else {
                    continue;
                };
                let ptype = prov_map
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("compatible")
                    .to_ascii_lowercase();
                if ptype == "inline" {
                    let nodes = prov_map
                        .get("proxies")
                        .and_then(|v| v.as_sequence())
                        .cloned()
                        .unwrap_or_default();
                    append_prefixed(&mut proxies, name, nodes);
                }
                // http / compatible / file 需要网络/ AppHandle，离线跳过
            }
        }
        finalize(proxies, Vec::new())
    }

    #[test]
    fn golden_fixtures_match() {
        // 仓库根目录: CARGO_MANIFEST_DIR = apps/windows/src-tauri
        let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let fixtures_dir = manifest_dir
            .join("..")
            .join("..")
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("subscription");
        assert!(
            fixtures_dir.exists(),
            "fixtures dir not found: {}",
            fixtures_dir.display()
        );

        let mut entries: Vec<_> = std::fs::read_dir(&fixtures_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|ft| ft.is_file()).unwrap_or(false))
            .collect();
        entries.sort_by_key(|e| e.file_name());

        let mut passed = 0;
        let mut failed = Vec::new();
        for entry in entries {
            let path = entry.path();
            let name = path.file_name().unwrap().to_string_lossy();
            // 只测试输入文件（.yaml / .txt），不测 .expected.json
            if !matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("yaml" | "txt")
            ) {
                continue;
            }
            let stem = path.file_stem().unwrap().to_string_lossy();
            let expected_path = fixtures_dir.join(format!("{}.expected.json", stem));
            if !expected_path.exists() {
                failed.push(format!("{}: missing expected file", name));
                continue;
            }
            let body = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {}", path.display(), e))
                .trim_start_matches('\u{feff}') // 容忍 BOM
                .to_string();
            let expected_text = std::fs::read_to_string(&expected_path)
                .unwrap_or_else(|e| panic!("read {}: {}", expected_path.display(), e))
                .trim_start_matches('\u{feff}')
                .to_string();

            let res = normalize_offline(&body);
            match res {
                Ok(norm) => {
                    // 对比：把 serde_norway::Value -> serde_json::Value（键自动按字母序），再比较
                    let actual_json: Vec<serde_json::Value> = norm
                        .proxies
                        .iter()
                        .map(|p| serde_json::to_value(p).unwrap())
                        .collect();
                    let expected_json: Vec<serde_json::Value> =
                        serde_json::from_str(&expected_text).unwrap_or_else(|e| {
                            panic!("parse expected {}: {}", expected_path.display(), e)
                        });
                    if actual_json == expected_json {
                        passed += 1;
                    } else {
                        failed.push(format!(
                            "{}: mismatch\n  actual:   {}\n  expected: {}",
                            name,
                            serde_json::to_string_pretty(&actual_json).unwrap(),
                            serde_json::to_string_pretty(&expected_json).unwrap()
                        ));
                    }
                }
                Err(e) => {
                    failed.push(format!("{}: parse error: {}", name, e));
                }
            }
        }
        if !failed.is_empty() {
            panic!(
                "Golden fixtures FAILED ({} passed, {} failed):\n{}",
                passed,
                failed.len(),
                failed.join("\n")
            );
        }
        assert!(passed > 0, "no fixtures tested");
    }
}
