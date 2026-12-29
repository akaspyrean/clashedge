use serde_norway::Value;
use std::io::Read;
use tauri::AppHandle;

use crate::util::error::{Error, Result};

pub use clashedge_core::normalize::NormalizedSubscription;

const MAX_PROVIDER_BYTES: u64 = 10 * 1024 * 1024;
const MAX_TOTAL_PROVIDER_BYTES: u64 = 20 * 1024 * 1024;
const MAX_PROVIDER_COUNT: usize = 32;
pub const TOTAL_NORMALIZE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

#[derive(Default)]
pub struct NormalizationBudget {
    total_bytes: u64,
    provider_count: usize,
    exceeded: bool,
}

impl NormalizationBudget {
    fn reserve_providers(&mut self, count: usize) -> Result<()> {
        self.provider_count = self.provider_count.saturating_add(count);
        if self.provider_count > MAX_PROVIDER_COUNT {
            self.exceeded = true;
            return Err(Error::Subscription(format!(
                "provider count exceeds {}",
                MAX_PROVIDER_COUNT
            )));
        }
        Ok(())
    }

    fn add_bytes(&mut self, bytes: usize) -> Result<()> {
        self.total_bytes = self.total_bytes.saturating_add(bytes as u64);
        if self.total_bytes > MAX_TOTAL_PROVIDER_BYTES {
            self.exceeded = true;
            return Err(Error::Subscription(format!(
                "total provider bytes exceed {}",
                MAX_TOTAL_PROVIDER_BYTES
            )));
        }
        Ok(())
    }

    fn reject_remaining_bytes(&mut self) -> Error {
        self.exceeded = true;
        Error::Subscription(format!(
            "total provider bytes exceed {}",
            MAX_TOTAL_PROVIDER_BYTES
        ))
    }

    fn can_fit(&self, bytes: u64) -> bool {
        self.total_bytes.saturating_add(bytes) <= MAX_TOTAL_PROVIDER_BYTES
    }

    fn remaining_bytes(&self) -> u64 {
        MAX_TOTAL_PROVIDER_BYTES.saturating_sub(self.total_bytes)
    }

    fn exceeded(&self) -> bool {
        self.exceeded
    }
}

pub async fn normalize_subscription(app: &AppHandle, body: &str) -> Result<NormalizedSubscription> {
    let mut budget = NormalizationBudget::default();
    let deadline = tokio::time::Instant::now() + TOTAL_NORMALIZE_TIMEOUT;
    let normalized = tokio::time::timeout_at(
        deadline,
        normalize_subscription_with_budget(app, body, &mut budget),
    )
    .await
    .map_err(|_| Error::Subscription("Subscription normalization timed out".to_string()))??;
    if tokio::time::Instant::now() >= deadline {
        return Err(Error::Subscription(
            "Subscription normalization timed out".to_string(),
        ));
    }
    Ok(normalized)
}

pub async fn normalize_subscription_with_budget(
    app: &AppHandle,
    body: &str,
    budget: &mut NormalizationBudget,
) -> Result<NormalizedSubscription> {
    let mut parts = clashedge_core::subscription_payload::split_payload(body)
        .map_err(|error| Error::Subscription(error.to_string()))?;
    budget.reserve_providers(parts.provider_count)?;
    let providers = std::mem::take(&mut parts.external_providers);
    let mut expanded: Vec<(String, Vec<Value>)> = Vec::new();
    for provider in providers {
        match provider.kind.as_str() {
            "http" | "compatible" => {
                match expand_http_provider(app, &provider.name, &provider.spec, budget).await {
                    Ok(nodes) => expanded.push((provider.name, nodes)),
                    Err(error) if budget.exceeded() => return Err(error),
                    Err(error) => parts.warnings.push(format!(
                        "http provider '{}' could not be expanded: {}",
                        provider.name, error
                    )),
                }
            }
            "file" => {
                match expand_file_provider(app, &provider.name, &provider.spec, budget).await {
                    Ok(nodes) => expanded.push((provider.name, nodes)),
                    Err(error) if budget.exceeded() => return Err(error),
                    Err(error) => parts.warnings.push(format!(
                        "file provider '{}' could not be expanded: {}",
                        provider.name, error
                    )),
                }
            }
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
    budget: &mut NormalizationBudget,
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
        if !budget.can_fit(len) {
            return Err(budget.reject_remaining_bytes());
        }
        if len > MAX_PROVIDER_BYTES {
            return Err(Error::Subscription(format!(
                "provider response exceeds {} bytes",
                MAX_PROVIDER_BYTES
            )));
        }
    }
    let mut bytes: Vec<u8> = Vec::new();
    let mut response_bytes = 0u64;
    while let Some(chunk) = resp.chunk().await? {
        response_bytes = response_bytes.saturating_add(chunk.len() as u64);
        budget.add_bytes(chunk.len())?;
        if response_bytes > MAX_PROVIDER_BYTES {
            return Err(Error::Subscription(format!(
                "provider response exceeds {} bytes",
                MAX_PROVIDER_BYTES
            )));
        }
        bytes.extend_from_slice(&chunk);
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

async fn expand_file_provider(
    app: &AppHandle,
    name: &str,
    prov_map: &serde_norway::Mapping,
    budget: &mut NormalizationBudget,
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
    let provider_path = p.to_path_buf();
    let provider_name = name.to_string();
    let read_limit = budget.remaining_bytes().min(MAX_PROVIDER_BYTES);
    let (bytes, read_error) = tokio::task::spawn_blocking(move || {
        read_file_provider_blocking(&base, &provider_name, &provider_path, read_limit)
    })
    .await
    .map_err(|e| Error::Subscription(format!("file provider task failed: {}", e)))??;
    budget.add_bytes(bytes.len())?;
    if let Some(error) = read_error {
        return Err(Error::Subscription(format!(
            "file provider '{}' unreadable after {} bytes: {}",
            name,
            bytes.len(),
            error
        )));
    }
    if bytes.len() as u64 > read_limit {
        return Err(Error::Subscription(format!(
            "file provider '{}' exceeds {} bytes",
            name, read_limit
        )));
    }
    let text = String::from_utf8(bytes).map_err(|e| {
        Error::Subscription(format!("file provider '{}' is not UTF-8: {}", name, e))
    })?;
    let doc: Value = serde_norway::from_str(&text)
        .map_err(|e| Error::Subscription(format!("provider YAML invalid: {}", e)))?;
    Ok(doc
        .as_mapping()
        .and_then(|m| m.get("proxies"))
        .and_then(|v| v.as_sequence())
        .cloned()
        .unwrap_or_default())
}

fn read_file_provider_blocking(
    base: &std::path::Path,
    name: &str,
    path: &std::path::Path,
    max_bytes: u64,
) -> Result<(Vec<u8>, Option<std::io::Error>)> {
    let base_canon = base
        .canonicalize()
        .map_err(|e| Error::Subscription(format!("cannot canonicalize data dir: {}", e)))?;
    let full = base.join(path);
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
    let file = std::fs::File::open(&full_canon)
        .map_err(|e| Error::Subscription(format!("file provider '{}' unreadable: {}", name, e)))?;
    let mut bytes = Vec::new();
    let mut limited = file.take(max_bytes + 1);
    let mut chunk = [0u8; 8192];
    loop {
        match limited.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => bytes.extend_from_slice(&chunk[..read]),
            Err(error) => return Ok((bytes, Some(error))),
        }
    }
    Ok((bytes, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_budget_caps_total_provider_count_and_bytes() {
        let mut budget = NormalizationBudget::default();
        budget.reserve_providers(MAX_PROVIDER_COUNT).unwrap();
        assert!(budget.reserve_providers(1).is_err());

        let mut budget = NormalizationBudget::default();
        budget.add_bytes(MAX_TOTAL_PROVIDER_BYTES as usize).unwrap();
        assert!(budget.add_bytes(1).is_err());
        assert!(budget.exceeded());
    }

    #[test]
    fn normalization_budget_counts_inline_and_external_providers_across_profiles() {
        let inline = clashedge_core::subscription_payload::split_payload(
            "proxy-providers:\n  inline-a:\n    type: inline\n    proxies: []\n  remote-a:\n    type: http\n    url: https://example.com/a.yaml\n",
        )
        .unwrap();
        assert_eq!(inline.provider_count, 2);

        let mut budget = NormalizationBudget::default();
        budget.reserve_providers(inline.provider_count).unwrap();
        budget.reserve_providers(30).unwrap();
        assert!(budget.reserve_providers(1).is_err());
    }

    fn normalize_offline(body: &str) -> Result<NormalizedSubscription> {
        let parts = clashedge_core::subscription_payload::split_payload(body)
            .map_err(|error| Error::Subscription(error.to_string()))?;
        clashedge_core::subscription_payload::finish_payload(parts, Vec::new())
            .map_err(|error| Error::Subscription(error.to_string()))
    }

    #[test]
    fn golden_fixtures_match() {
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
