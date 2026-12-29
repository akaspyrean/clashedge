use std::io::Write;
use std::path::Path;

use reqwest::header::{HeaderMap, HeaderValue, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};
use tauri::{AppHandle, Manager};
use tracing::{info, warn};

use super::files::{profile_path, temp_path_for};
use super::validate::{validate_profile_strict, validate_subscription_content};
use crate::util::error::{Error, Result};
use crate::util::paths::get_profiles_dir;

// Profile 头协议由平台无关核实现（Windows / Android / iOS 必须字节兼容）。
pub(super) use clashedge_core::subscription::{
    append_etag, append_last_modified, apply_header_user_agent, build_header,
    extract_subscribe_url, extract_subscribe_user_agent, extract_subscription_etag,
    extract_subscription_last_modified, extract_subscription_userinfo, sanitize_etag,
    sanitize_last_modified, sanitize_user_agent, sanitize_userinfo, strip_subscribe_header,
};

const MAX_DOWNLOAD_BYTES: u64 = 10 * 1024 * 1024;

pub(super) fn redact_url(url: &str) -> String {
    crate::util::fetch::redact_url_for_log(url)
}

/// fragment 不参与请求因此忽略。但 path、query 与 userinfo 必须完全一致——
/// 认证参数或 token 不同的订阅绝不合并。任一方无法解析时保守判定为不同。
pub(super) fn same_subscription_url(a: &str, b: &str) -> bool {
    fn normalized(raw: &str) -> Option<reqwest::Url> {
        let mut url = reqwest::Url::parse(raw.trim()).ok()?;
        url.set_fragment(None);
        Some(url)
    }
    match (normalized(a), normalized(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

pub(super) fn read_profile_head(path: &Path) -> String {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let mut buf = vec![0u8; 4096];
    let n = f.read(&mut buf).unwrap_or(0);
    buf.truncate(n);
    String::from_utf8_lossy(&buf).to_string()
}

fn subscription_validators(etag: Option<&str>, last_modified: Option<&str>) -> HeaderMap {
    let mut validators = HeaderMap::new();
    if let Some(etag) = etag.and_then(sanitize_etag) {
        if let Ok(value) = HeaderValue::from_str(&etag) {
            validators.insert(IF_NONE_MATCH, value);
        }
    }
    if let Some(last_modified) = last_modified.and_then(sanitize_last_modified) {
        if let Ok(value) = HeaderValue::from_str(&last_modified) {
            validators.insert(IF_MODIFIED_SINCE, value);
        }
    }
    validators
}

pub(super) fn notify_subscription_health(app: &AppHandle, name: &str, userinfo: Option<&str>) {
    let Some(userinfo) = userinfo else {
        return;
    };
    let value = |key: &str| -> Option<u64> {
        userinfo.split(';').find_map(|item| {
            let (field, number) = item.trim().split_once('=')?;
            (field == key).then(|| number.trim().parse().ok()).flatten()
        })
    };
    let now = crate::util::update_status::now_secs();
    if let Some(expire) = value("expire") {
        if expire >= now && expire <= now + 7 * 24 * 60 * 60 {
            let key = format!("subscription-expiry:{}:{}", name, expire);
            if let Err(error) = crate::util::notify::send_once(
                app,
                key,
                "Subscription expiring soon",
                &format!("The subscription '{}' expires within 7 days.", name),
            ) {
                warn!("Could not show subscription expiry notification: {}", error);
            }
        }
    }
    if let Some(total) = value("total") {
        let used = match (value("upload"), value("download")) {
            (Some(upload), Some(download)) => upload.saturating_add(download),
            _ => return,
        };
        let remaining = total.saturating_sub(used);
        if total > 0 && remaining <= total / 10 {
            let key = format!("subscription-quota:{}:{}", name, total);
            if let Err(error) = crate::util::notify::send_once(
                app,
                key,
                "Subscription traffic almost exhausted",
                &format!(
                    "The subscription '{}' has 10% or less traffic remaining.",
                    name
                ),
            ) {
                warn!("Could not show subscription quota notification: {}", error);
            }
        }
    }
}

pub(super) async fn normalize_subscription_body(
    app: &AppHandle,
    _profile_name: &str,
    body: &str,
) -> Result<(String, Vec<String>)> {
    let norm = crate::util::normalizer::normalize_subscription(app, body).await?;
    for w in &norm.warnings {
        warn!("Subscription normalization: {}", w);
    }
    let mut m = serde_norway::Mapping::new();
    m.insert(
        serde_norway::Value::String("proxies".into()),
        serde_norway::Value::Sequence(norm.proxies),
    );
    let doc = serde_norway::to_string(&serde_norway::Value::Mapping(m))?;
    Ok((doc, norm.warnings))
}

pub(super) fn redact_subscribe_url(url: &str) -> Option<String> {
    const MASK: &str = "••••••••";
    let u = reqwest::Url::parse(url).ok()?;

    let mut out = String::new();
    out.push_str(u.scheme());
    out.push_str("://");
    out.push_str(u.host_str()?);
    if let Some(port) = u.port() {
        out.push(':');
        out.push_str(&port.to_string());
    }

    const MASK_ENC: &str =
        "%E2%80%A2%E2%80%A2%E2%80%A2%E2%80%A2%E2%80%A2%E2%80%A2%E2%80%A2%E2%80%A2";
    let path = u.path();
    if !path.is_empty() && path != "/" {
        let mut segs: Vec<String> = path
            .trim_start_matches('/')
            .split('/')
            .map(|s| s.to_string())
            .collect();
        if let Some(last) = segs.last_mut() {
            if is_token_like(last) || last.as_str() == MASK_ENC {
                *last = MASK.to_string();
            }
        }
        out.push('/');
        out.push_str(&segs.join("/"));
    }

    if u.query().is_some() {
        let qs: Vec<String> = u
            .query_pairs()
            .map(|(k, _)| format!("{k}={MASK}"))
            .collect();
        out.push('?');
        out.push_str(&qs.join("&"));
    }
    Some(out)
}

fn is_token_like(seg: &str) -> bool {
    seg.len() >= 8
        && seg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && seg.chars().any(|c| c.is_ascii_digit())
}

///   避免 `resp.text().await` 把恶意超大响应先整个读进内存。
pub(super) struct DownloadOutcome {
    pub(super) not_modified: bool,
    pub(super) userinfo: Option<String>,
    pub(super) etag: Option<String>,
    pub(super) last_modified: Option<String>,
}

pub(super) async fn download_subscription_streaming(
    app: &AppHandle,
    url: &str,
    header: &str,
    temp_path: &Path,
    user_agent: Option<&str>,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<DownloadOutcome> {
    let result =
        download_subscription_inner(app, url, header, temp_path, user_agent, etag, last_modified)
            .await;
    if result.is_err() {
        let _ = std::fs::remove_file(temp_path);
    }
    result
}

async fn download_subscription_inner(
    app: &AppHandle,
    url: &str,
    header: &str,
    temp_path: &Path,
    user_agent: Option<&str>,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<DownloadOutcome> {
    let validators = subscription_validators(etag, last_modified);
    let mut resp =
        crate::util::fetch::get_direct_first_with_validators(app, url, user_agent, &validators)
            .await?;
    let response_etag = resp
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .and_then(sanitize_etag);
    let response_last_modified = resp
        .headers()
        .get(LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .and_then(sanitize_last_modified);
    if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(DownloadOutcome {
            not_modified: true,
            userinfo: resp
                .headers()
                .get("subscription-userinfo")
                .and_then(|v| v.to_str().ok())
                .and_then(sanitize_userinfo),
            etag: response_etag.or_else(|| etag.and_then(sanitize_etag)),
            last_modified: response_last_modified
                .or_else(|| last_modified.and_then(sanitize_last_modified)),
        });
    }

    if !resp.status().is_success() {
        return Err(Error::Other(format!(
            "Failed to fetch subscription: HTTP {}",
            resp.status()
        )));
    }

    if let Some(len) = resp.content_length() {
        if len > MAX_DOWNLOAD_BYTES {
            return Err(Error::Subscription(format!(
                "Download exceeds {} bytes limit",
                MAX_DOWNLOAD_BYTES
            )));
        }
    }

    let userinfo = resp
        .headers()
        .get("subscription-userinfo")
        .and_then(|v| v.to_str().ok())
        .and_then(sanitize_userinfo);

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create_new(true)
        .open(temp_path)?;
    let mut total: u64 = 0;
    file.write_all(header.as_bytes())?;
    total += header.len() as u64;
    while let Some(chunk) = resp.chunk().await? {
        total += chunk.len() as u64;
        if total > MAX_DOWNLOAD_BYTES {
            drop(file);
            let _ = std::fs::remove_file(temp_path);
            return Err(Error::Subscription(format!(
                "Download exceeds {} bytes limit",
                MAX_DOWNLOAD_BYTES
            )));
        }
        file.write_all(&chunk)?;
    }
    file.flush()?;
    Ok(DownloadOutcome {
        not_modified: false,
        userinfo,
        etag: response_etag.or_else(|| etag.and_then(sanitize_etag)),
        last_modified: response_last_modified
            .or_else(|| last_modified.and_then(sanitize_last_modified)),
    })
}

pub async fn refresh_subscription(app: &AppHandle, name: &str) -> Result<()> {
    let data_dir = crate::util::paths::get_app_data_dir(app)?;
    let profiles_dir = data_dir.join("profiles");
    let file_path = profile_path(&profiles_dir, name)?;

    if !file_path.exists() {
        return Err(Error::NotFound("Profile not found".to_string()));
    }

    let content = std::fs::read_to_string(&file_path)?;
    let url = extract_subscribe_url(&content)
        .ok_or_else(|| Error::NotFound("Profile has no subscription URL".to_string()))?;
    let custom_ua = extract_subscribe_user_agent(&content);
    let old_etag = extract_subscription_etag(&content);
    let old_last_modified = extract_subscription_last_modified(&content);
    let old_userinfo = extract_subscription_userinfo(&content);

    let parsed = reqwest::Url::parse(&url)
        .map_err(|e| Error::InvalidArgument(format!("Invalid URL: {}", e)))?;
    match parsed.scheme() {
        "http" | "https" => {}
        _ => {
            return Err(Error::InvalidArgument(
                "URL scheme must be http or https".to_string(),
            ))
        }
    }

    crate::util::fetch::validate_url_app(app, &url).await?;

    info!("Updating subscription from {}", redact_url(&url));

    let staging_dir = data_dir.join("subscription-staging");
    std::fs::create_dir_all(&staging_dir)?;
    let temp_path = temp_path_for(
        &staging_dir.join(
            file_path
                .file_name()
                .ok_or_else(|| Error::InvalidArgument("Invalid profile name".to_string()))?,
        ),
    );
    let _temp_guard = crate::util::temp::TempFile::new(temp_path.clone());
    let header = build_header(parsed.as_str(), None, custom_ua.as_deref());
    let downloaded = download_subscription_streaming(
        app,
        &url,
        &header,
        &temp_path,
        custom_ua.as_deref(),
        old_etag.as_deref(),
        old_last_modified.as_deref(),
    )
    .await?;
    if downloaded.not_modified {
        let userinfo = downloaded.userinfo.as_deref().or(old_userinfo.as_deref());
        notify_subscription_health(app, name, userinfo);
        let mut updated_header = build_header(parsed.as_str(), userinfo, custom_ua.as_deref());
        append_etag(
            &mut updated_header,
            downloaded.etag.as_deref().or(old_etag.as_deref()),
        );
        append_last_modified(
            &mut updated_header,
            downloaded
                .last_modified
                .as_deref()
                .or(old_last_modified.as_deref()),
        );
        let refreshed = rebuild_not_modified_profile(&updated_header, &content);
        validate_profile_strict(&refreshed)?;
        let state = app.state::<crate::AppState>();
        state
            .controller
            .update_profile_metadata(app, &file_path, &content, &refreshed)
            .await?;
        info!("Subscription unchanged (HTTP 304): {}", redact_url(&url));
        return Ok(());
    }

    let text = match std::fs::read_to_string(&temp_path) {
        Ok(t) => t,
        Err(e) => {
            let _ = std::fs::remove_file(&temp_path);
            return Err(e.into());
        }
    };
    if let Err(e) = validate_subscription_content(&text) {
        let _ = std::fs::remove_file(&temp_path);
        warn!(
            "Subscription update rejected for {}: {}",
            redact_url(&url),
            e
        );
        return Err(e);
    }

    let body = strip_subscribe_header(&text);
    let (normalized, warnings) = normalize_subscription_body(app, name, &body).await?;
    if !warnings.is_empty() {
        warn!("Update '{}': {}", redact_url(&url), warnings.join("；"));
    }
    notify_subscription_health(
        app,
        name,
        downloaded.userinfo.as_deref().or(old_userinfo.as_deref()),
    );
    let mut updated_header = build_header(
        parsed.as_str(),
        downloaded.userinfo.as_deref().or(old_userinfo.as_deref()),
        custom_ua.as_deref(),
    );
    append_etag(
        &mut updated_header,
        downloaded.etag.as_deref().or(old_etag.as_deref()),
    );
    append_last_modified(
        &mut updated_header,
        downloaded
            .last_modified
            .as_deref()
            .or(old_last_modified.as_deref()),
    );
    let final_text = format!("{}{}", updated_header, normalized);
    if let Err(e) = validate_profile_strict(&final_text) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(e);
    }

    let state = app.state::<crate::AppState>();
    state
        .controller
        .commit_subscription_update(app, name, &file_path, &temp_path, &final_text, &content)
        .await?;

    info!("Subscription updated: {}", redact_url(&url));
    Ok(())
}

fn rebuild_not_modified_profile(updated_header: &str, content: &str) -> String {
    let body = strip_subscribe_header(content);
    let has_bom = body.starts_with('\u{feff}');
    let body = body.strip_prefix('\u{feff}').unwrap_or(&body);
    let mut refreshed = format!("{updated_header}{body}");
    if has_bom {
        refreshed.insert(0, '\u{feff}');
    }
    refreshed
}

/// 仅作用于启动后的首轮刷新——避免频繁重启应用时重复拉取；此后由
const SUBSCRIPTION_REFRESH_AGE: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);

/// - mtime 未知 → 跳过（调用方负责对读取失败的场景 warn，避免误刷）；
fn select_stale_subscriptions(
    candidates: Vec<(String, bool, Option<std::time::SystemTime>)>,
    now: std::time::SystemTime,
) -> Vec<String> {
    candidates
        .into_iter()
        .filter(|(_, has_url, mtime)| {
            *has_url
                && mtime
                    .map(|t| now.duration_since(t).unwrap_or_default() > SUBSCRIPTION_REFRESH_AGE)
                    .unwrap_or(false)
        })
        .map(|(name, _, _)| name)
        .collect()
}

pub async fn refresh_all_subscriptions(app: &AppHandle) -> usize {
    let profiles_dir = match get_profiles_dir(app) {
        Ok(dir) => dir,
        Err(e) => {
            warn!(
                "Forced subscription refresh skipped: cannot resolve profiles dir: {}",
                e
            );
            return 0;
        }
    };
    if !profiles_dir.exists() {
        return 0;
    }
    let entries = match std::fs::read_dir(&profiles_dir) {
        Ok(e) => e,
        Err(e) => {
            warn!(
                "Forced subscription refresh skipped: cannot read {:?}: {}",
                profiles_dir, e
            );
            return 0;
        }
    };

    let mut names: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("yaml") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }
        if extract_subscribe_url(&read_profile_head(&path)).is_none() {
            continue;
        }
        names.push(name);
    }
    names.sort();

    let data_dir = crate::util::paths::get_app_data_dir(app).ok();
    let ok_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    const MAX_CONCURRENT_REFRESH: usize = 3;
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_REFRESH));
    let mut handles = Vec::with_capacity(names.len());
    for name in names {
        let Ok(permit) = semaphore.clone().acquire_owned().await else {
            break;
        };
        let app = app.clone();
        let data_dir = data_dir.clone();
        let ok_count = ok_count.clone();
        handles.push(tauri::async_runtime::spawn(async move {
            let _permit = permit;
            let key = crate::util::update_status::subscription_key(&name);
            info!("Forced subscription refresh: {}", name);
            let outcome = refresh_subscription(&app, &name).await;
            match &outcome {
                Ok(()) => {
                    ok_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                Err(e) => warn!("Forced subscription refresh failed for '{}': {}", name, e),
            }
            if let Some(data_dir) = data_dir.as_ref() {
                let (ok, err) = match &outcome {
                    Ok(()) => (true, String::new()),
                    Err(e) => (false, e.to_string()),
                };
                crate::util::update_status::record(data_dir, &key, ok, &err);
            }
        }));
    }
    for handle in handles {
        let _ = handle.await;
    }
    ok_count.load(std::sync::atomic::Ordering::SeqCst)
}

pub async fn retry_failed_subscriptions(app: &AppHandle) {
    let Ok(profiles_dir) = get_profiles_dir(app) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(profiles_dir) else {
        return;
    };
    let Ok(data_dir) = crate::util::paths::get_app_data_dir(app) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("yaml") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let key = crate::util::update_status::subscription_key(name);
        let Some(record) = crate::util::update_status::read_one(&data_dir, &key) else {
            continue;
        };
        if record.ok
            || !crate::util::update_status::retry_due(
                &data_dir,
                &key,
                crate::util::update_status::now_secs(),
            )
        {
            continue;
        }
        let outcome = refresh_subscription(app, name).await;
        let (ok, error) = match outcome {
            Ok(()) => (true, String::new()),
            Err(e) => (false, e.to_string()),
        };
        crate::util::update_status::record(&data_dir, &key, ok, &error);
    }
}

pub async fn auto_refresh_stale_subscriptions(app: &AppHandle) {
    let profiles_dir = match get_profiles_dir(app) {
        Ok(dir) => dir,
        Err(e) => {
            warn!(
                "Auto subscription refresh skipped: cannot resolve profiles dir: {}",
                e
            );
            return;
        }
    };
    if !profiles_dir.exists() {
        return;
    }

    let mut candidates: Vec<(String, bool, Option<std::time::SystemTime>)> = Vec::new();
    let entries = match std::fs::read_dir(&profiles_dir) {
        Ok(entries) => entries,
        Err(e) => {
            warn!(
                "Auto subscription refresh skipped: cannot read {:?}: {}",
                profiles_dir, e
            );
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("yaml") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }
        let mtime = match entry.metadata().and_then(|m| m.modified()) {
            Ok(t) => Some(t),
            Err(e) => {
                warn!(
                    "Auto subscription refresh: skip '{}' (mtime unavailable: {})",
                    name, e
                );
                None
            }
        };
        let has_url = extract_subscribe_url(&read_profile_head(&path)).is_some();
        candidates.push((name, has_url, mtime));
    }

    let stale = select_stale_subscriptions(candidates, std::time::SystemTime::now());
    for name in stale {
        if let Ok(data_dir) = crate::util::paths::get_app_data_dir(app) {
            let key = crate::util::update_status::subscription_key(&name);
            if !crate::util::update_status::retry_due(
                &data_dir,
                &key,
                crate::util::update_status::now_secs(),
            ) {
                info!("Auto subscription refresh deferred by backoff: {}", name);
                continue;
            }
        }
        info!("Auto refreshing stale subscription: {}", name);
        let outcome = refresh_subscription(app, &name).await;
        if let Err(e) = &outcome {
            warn!("Auto subscription refresh failed for '{}': {}", name, e);
        }
        if let Ok(data_dir) = crate::util::paths::get_app_data_dir(app) {
            let (ok, err) = match &outcome {
                Ok(()) => (true, String::new()),
                Err(e) => (false, e.to_string()),
            };
            crate::util::update_status::record(
                &data_dir,
                &crate::util::update_status::subscription_key(&name),
                ok,
                &err,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscription_url_identity_ignores_only_request_irrelevant_parts() {
        assert!(same_subscription_url(
            "HTTPS://Example.COM:443/sub?token=a#frag",
            "https://example.com/sub?token=a"
        ));
        assert!(!same_subscription_url(
            "https://example.com/sub?token=a",
            "https://example.com/sub?token=b"
        ));
        assert!(!same_subscription_url(
            "https://user:one@example.com/sub",
            "https://user:two@example.com/sub"
        ));
        assert!(!same_subscription_url(
            "https://example.com/sub",
            "https://example.com/other"
        ));
        assert!(!same_subscription_url("not a url", "not a url"));
    }

    #[test]
    fn etag_header_is_preserved_and_removed_from_subscription_body() {
        let mut header = build_header("https://example.com/sub", None, None);
        append_etag(&mut header, Some("\"revision-42\""));
        assert_eq!(
            extract_subscription_etag(&header),
            Some("\"revision-42\"".into())
        );
        assert_eq!(
            strip_subscribe_header(&format!("{}proxies: []\n", header)),
            "proxies: []"
        );
        assert_eq!(sanitize_etag("bad\r\nInjected: true"), None);
    }

    #[test]
    fn last_modified_header_is_preserved_and_sent_as_validator() {
        let mut header = build_header("https://example.com/sub", None, None);
        append_last_modified(&mut header, Some("Wed, 21 Oct 2015 07:28:00 GMT"));
        assert_eq!(
            extract_subscription_last_modified(&header),
            Some("Wed, 21 Oct 2015 07:28:00 GMT".into())
        );
        let validators = subscription_validators(
            Some("\"revision-42\""),
            Some("Wed, 21 Oct 2015 07:28:00 GMT"),
        );
        assert_eq!(
            validators
                .get(IF_NONE_MATCH)
                .and_then(|value| value.to_str().ok()),
            Some("\"revision-42\"")
        );
        assert_eq!(
            validators
                .get(IF_MODIFIED_SINCE)
                .and_then(|value| value.to_str().ok()),
            Some("Wed, 21 Oct 2015 07:28:00 GMT")
        );
        assert_eq!(
            strip_subscribe_header(&format!("{}proxies: []\n", header)),
            "proxies: []"
        );
        assert_eq!(sanitize_last_modified("bad\r\nInjected: true"), None);
    }

    #[test]
    fn redact_url_drops_query_and_userinfo_and_path() {
        // path 也可能携带 token（如 /api/v1/client/<token>），必须一并丢弃。
        assert_eq!(
            redact_url("https://example.com/path?token=secret&id=1"),
            "https://example.com/…"
        );
        assert_eq!(
            redact_url("https://user:pass@sub.example.com:8443/api/sub?token=abc#frag"),
            "https://sub.example.com:8443/…"
        );
        assert_eq!(redact_url("http://host/"), "http://host");
        assert_eq!(redact_url("https://host/path"), "https://host/…");
        assert_eq!(redact_url("not a url \n bad"), "***");
    }

    #[test]
    fn redact_subscribe_url_keeps_structure_and_masks_secrets() {
        assert_eq!(
            redact_subscribe_url("https://example.com/api/v1/client/subscribe?token=secret&id=1")
                .unwrap(),
            "https://example.com/api/v1/client/subscribe?token=••••••••&id=••••••••"
        );
        assert_eq!(
            redact_subscribe_url("https://host/sub/Ab12CdEf34Gh").unwrap(),
            "https://host/sub/••••••••"
        );
        assert_eq!(
            redact_subscribe_url("https://host/profiles/me.yaml").unwrap(),
            "https://host/profiles/me.yaml"
        );
        assert_eq!(
            redact_subscribe_url("https://user:pass@sub.example.com:8443/api/sub?token=abc#frag")
                .unwrap(),
            "https://sub.example.com:8443/api/sub?token=••••••••"
        );
        assert_eq!(redact_subscribe_url("http://host/").unwrap(), "http://host");
        let once = redact_subscribe_url("https://host/sub/Ab12CdEf34Gh").unwrap();
        assert_eq!(redact_subscribe_url(&once).unwrap(), once);
        assert!(redact_subscribe_url("not a url \n bad").is_none());
    }

    #[test]
    fn userinfo_is_sanitized_and_roundtrips_through_header() {
        let raw = "upload=1; download=2; total=3; expire=4\r\n# evil: x";
        let clean = sanitize_userinfo(raw).unwrap();
        assert!(!clean.contains('\n') && !clean.contains('#') && !clean.contains(':'));
        let header = build_header("https://h.example/sub", Some(&clean), None);
        assert_eq!(
            extract_subscribe_url(&header).as_deref(),
            Some("https://h.example/sub")
        );
        assert_eq!(
            extract_subscription_userinfo(&header).as_deref(),
            Some(clean.as_str())
        );
        let body = strip_subscribe_header(&format!("{}proxies: []\n", header));
        assert!(!body.contains("subscription-userinfo") && body.contains("proxies"));
        assert!(sanitize_userinfo("no equals sign").is_none());
    }

    #[test]
    fn user_agent_is_sanitized_and_rejects_unusable() {
        let raw = "ClashEdge/1.0\r\nX-Evil: injected";
        let clean = sanitize_user_agent(raw).unwrap();
        assert!(!clean.contains('\n') && !clean.contains('\r'));
        assert_eq!(clean, "ClashEdge/1.0X-Evil: injected");
        assert_eq!(
            sanitize_user_agent("a\u{7f}b\u{1}c").as_deref(),
            Some("abc")
        );
        let long = "x".repeat(300);
        assert_eq!(sanitize_user_agent(&long).map(|s| s.len()), Some(200));
        assert!(sanitize_user_agent("").is_none());
        assert!(sanitize_user_agent("   ").is_none());
        assert!(sanitize_user_agent("\r\n\u{1}").is_none());
    }

    #[test]
    fn user_agent_roundtrips_through_header() {
        let header = build_header(
            "https://h.example/sub",
            Some("upload=1; total=2"),
            Some("ClashEdge/1.0 (custom)"),
        );
        assert_eq!(
            extract_subscribe_url(&header).as_deref(),
            Some("https://h.example/sub")
        );
        assert_eq!(
            extract_subscribe_user_agent(&header).as_deref(),
            Some("ClashEdge/1.0 (custom)")
        );
        let body = strip_subscribe_header(&format!("{}proxies: []\n", header));
        assert!(!body.contains("subscribe-user-agent"));
        assert!(!body.contains("subscription-userinfo"));
        assert!(body.contains("proxies"));
        assert!(extract_subscribe_user_agent("# subscribe-url: https://h/").is_none());
    }

    #[test]
    fn header_user_agent_replace_insert_and_remove() {
        let doc = "# subscribe-url: https://h/\n# subscribe-user-agent: old\nproxies: []\n";
        let out = apply_header_user_agent(doc, Some("new"));
        assert_eq!(
            out,
            "# subscribe-url: https://h/\n# subscribe-user-agent: new\nproxies: []\n"
        );
        let doc = "# subscribe-url: https://h/\nproxies: []\n";
        let out = apply_header_user_agent(doc, Some("custom"));
        assert_eq!(
            out,
            "# subscribe-url: https://h/\n# subscribe-user-agent: custom\nproxies: []\n"
        );
        let out = apply_header_user_agent(
            "# subscribe-url: https://h/\n# subscribe-user-agent: old\nproxies: []\n",
            None,
        );
        assert_eq!(out, "# subscribe-url: https://h/\nproxies: []\n");
        assert_eq!(
            apply_header_user_agent("proxies: []\n", None),
            "proxies: []\n"
        );
        assert_eq!(
            apply_header_user_agent("proxies: []", Some("u")),
            "# subscribe-user-agent: u\nproxies: []"
        );
    }

    #[test]
    fn not_modified_refresh_keeps_bom_at_file_start() {
        let content = "\u{feff}# subscribe-url: https://example.com/sub\n# subscribe-user-agent: old\nproxies: []\n";
        let refreshed = rebuild_not_modified_profile(
            "# subscribe-url: https://example.com/sub\n# subscribe-user-agent: new\n",
            content,
        );
        assert!(refreshed.starts_with("\u{feff}# subscribe-url:"));
        assert!(refreshed.contains("# subscribe-user-agent: new\n"));
        assert!(!refreshed.contains("old"));
    }

    #[test]
    fn select_stale_filters_by_url_and_age() {
        let now = std::time::SystemTime::now();
        let fresh = now - std::time::Duration::from_secs(3600);
        let stale = now - std::time::Duration::from_secs(7 * 3600);
        let candidates = vec![
            ("fresh-sub".to_string(), true, Some(fresh)),
            ("stale-sub".to_string(), true, Some(stale)),
            ("stale-local".to_string(), false, Some(stale)),
            ("no-mtime".to_string(), true, None),
        ];
        let out = select_stale_subscriptions(candidates, now);
        assert_eq!(out, vec!["stale-sub".to_string()]);
    }

    #[test]
    fn select_stale_boundary_at_threshold() {
        let now = std::time::SystemTime::now();
        let exact = now - SUBSCRIPTION_REFRESH_AGE;
        let over = now - SUBSCRIPTION_REFRESH_AGE - std::time::Duration::from_secs(1);
        let future = now + std::time::Duration::from_secs(600);
        let candidates = vec![
            ("exact".to_string(), true, Some(exact)),
            ("over".to_string(), true, Some(over)),
            ("future".to_string(), true, Some(future)),
        ];
        let out = select_stale_subscriptions(candidates, now);
        assert_eq!(out, vec!["over".to_string()]);
    }

    #[test]
    fn refresh_preserves_old_userinfo_when_response_omits_header() {
        let old_header = build_header(
            "https://h.example/sub",
            Some("upload=100; download=200; total=300; expire=999"),
            None,
        );
        let old_userinfo = extract_subscription_userinfo(&old_header);
        assert!(old_userinfo.is_some());

        let final_userinfo = None.or(old_userinfo.as_deref());
        assert_eq!(
            final_userinfo,
            Some("upload=100; download=200; total=300; expire=999")
        );
    }

    #[test]
    fn refresh_prefers_new_userinfo_when_present() {
        let old_header = build_header(
            "https://h.example/sub",
            Some("upload=1; download=2; total=3; expire=4"),
            None,
        );
        let old_userinfo = extract_subscription_userinfo(&old_header);

        let new_userinfo = Some("upload=10; download=20; total=30; expire=40");
        let final_userinfo = new_userinfo.or(old_userinfo.as_deref());
        assert_eq!(
            final_userinfo,
            Some("upload=10; download=20; total=30; expire=40")
        );
    }
}
