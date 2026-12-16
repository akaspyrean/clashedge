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

async fn normalize_inner(app: &AppHandle, body: &str) -> Result<NormalizedSubscription> {
    let mut parts = clashedge_core::subscription_payload::split_payload(body)
        .map_err(|error| Error::Subscription(error.to_string()))?;
    let providers = std::mem::take(&mut parts.external_providers);
    let mut total_bytes: u64 = 0;
    let mut expanded: Vec<(String, Vec<Value>)> = Vec::new();
    for provider in providers {
        match provider.kind.as_str() {
            "http" | "compatible" => {
                match expand_http_provider(app, &provider.name, &provider.spec, &mut total_bytes)
                    .await
                {
                    Ok(nodes) => expanded.push((provider.name, nodes)),
                    Err(error) => parts.warnings.push(format!(
                        "http provider '{}' could not be expanded: {}",
                        provider.name, error
                    )),
                }
            }
            "file" => match expand_file_provider(app, &provider.name, &provider.spec) {
                Ok(nodes) => expanded.push((provider.name, nodes)),
                Err(error) => parts.warnings.push(format!(
                    "file provider '{}' could not be expanded: {}",
                    provider.name, error
                )),
            },
            other => unreachable!("split_payload returned unexpected provider kind '{other}'"),
        }
    }

    clashedge_core::subscription_payload::finish_payload(parts, expanded)
        .map_err(|error| Error::Subscription(error.to_string()))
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

    // ---- Golden files driven test (D4: shared fixtures) ----

    /// 离线归一化：直接走共享 core 的两阶段入口；外部 provider 需要网络/AppHandle，
    /// 离线测试不展开。
    fn normalize_offline(body: &str) -> Result<NormalizedSubscription> {
        let parts = clashedge_core::subscription_payload::split_payload(body)
            .map_err(|error| Error::Subscription(error.to_string()))?;
        clashedge_core::subscription_payload::finish_payload(parts, Vec::new())
            .map_err(|error| Error::Subscription(error.to_string()))
    }

    #[test]
    fn golden_fixtures_match() {
        // 仓库根目录: CARGO_MANIFEST_DIR = apps/client/src-tauri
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
