use std::sync::Arc;

use parking_lot::RwLock;
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::Url;
use tracing::{info, warn};

use crate::config::model::Config;
use crate::core::pipe_http::PipeHttpClient;
use crate::util::error::{Error, Result};

pub(crate) fn controller_pipe_name(secret: &str) -> String {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(secret.as_bytes());
    let suffix = crate::util::hash::hex_encode(&digest[..16]);
    format!(r"\\.\pipe\ClashEdge-Mihomo-Controller-{suffix}")
}

pub(crate) fn effective_controller_addr(
    config: &RwLock<Config>,
    controller_override: &RwLock<Option<String>>,
) -> String {
    controller_override
        .read()
        .clone()
        .unwrap_or_else(|| config.read().proxy.external_controller.clone())
}

fn strip_multiplier_suffix(name: &str) -> &str {
    let trimmed = name.trim();
    for marker in [" ×", " x", " *"] {
        if let Some((base, suffix)) = trimmed.rsplit_once(marker) {
            let value = suffix.trim().trim_start_matches(['x', 'X', '×', '*']);
            if value.parse::<f64>().is_ok() {
                return base.trim_end();
            }
        }
    }
    trimmed
}

fn edit_distance(left: &str, right: &str) -> usize {
    let right: Vec<char> = right.chars().collect();
    let mut row: Vec<usize> = (0..=right.len()).collect();
    for (i, a) in left.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, b) in right.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (row[j + 1] + 1)
                .min(row[j] + 1)
                .min(diagonal + if a == *b { 0 } else { 1 });
            diagonal = above;
        }
    }
    row[right.len()]
}

fn tun_patch_payload<T: serde::Serialize>(tun: &T, enable: bool) -> Result<serde_json::Value> {
    let mut tun_value = serde_json::to_value(tun)?;
    if let Some(object) = tun_value.as_object_mut() {
        object.insert("enable".to_string(), serde_json::Value::Bool(enable));
    }
    Ok(serde_json::json!({ "tun": tun_value }))
}

pub(crate) fn parse_tun_enable(live: &serde_json::Value) -> bool {
    live.get("tun")
        .and_then(|tun| tun.get("enable"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

fn fuzzy_proxy_match<'a>(stale: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let wanted = strip_multiplier_suffix(stale).to_lowercase();
    let mut ranked: Vec<(usize, &str)> = candidates
        .iter()
        .map(|candidate| {
            let normalized = strip_multiplier_suffix(candidate).to_lowercase();
            (edit_distance(&wanted, &normalized), *candidate)
        })
        .collect();
    ranked.sort_by_key(|(distance, _)| *distance);
    let (best, name) = ranked.first().copied()?;
    if ranked.get(1).is_some_and(|(second, _)| *second == best) {
        return None;
    }
    let name_len = wanted.chars().count();
    let threshold = if name_len < 6 {
        0
    } else {
        (name_len / 5).min(3)
    };
    (best <= threshold).then_some(name)
}

pub(crate) struct ControllerClient {
    config: Arc<RwLock<Config>>,
    controller_override: Arc<RwLock<Option<String>>>,
    api_client: PipeHttpClient,
}

impl ControllerClient {
    pub(crate) fn new(config: Arc<RwLock<Config>>) -> Result<Self> {
        let controller_override = Arc::new(RwLock::new(None));
        let client_config = config.clone();
        #[cfg(not(windows))]
        let client_override = controller_override.clone();
        let api_client = PipeHttpClient::new_dynamic(move || {
            #[cfg(windows)]
            {
                controller_pipe_name(&client_config.read().proxy.secret)
            }
            #[cfg(not(windows))]
            {
                effective_controller_addr(&client_config, &client_override)
            }
        });
        Ok(Self {
            config,
            controller_override,
            api_client,
        })
    }

    pub(crate) fn override_handle(&self) -> Arc<RwLock<Option<String>>> {
        self.controller_override.clone()
    }

    pub(crate) fn effective_addr(&self) -> String {
        effective_controller_addr(&self.config, &self.controller_override)
    }

    fn api_base(&self) -> String {
        let addr = self.effective_addr();
        if addr.starts_with("http://") || addr.starts_with("https://") {
            addr
        } else {
            format!("http://{}", addr)
        }
    }

    pub(crate) fn api_headers(&self) -> Result<HeaderMap> {
        #[cfg(windows)]
        {
            Ok(HeaderMap::new())
        }
        #[cfg(not(windows))]
        {
            authorization_headers(&self.config.read().proxy.secret)
        }
    }

    pub(crate) fn api_client(&self) -> &PipeHttpClient {
        &self.api_client
    }

    pub(crate) fn api_url(&self, path: &[&str], query: Option<&[(&str, &str)]>) -> Result<Url> {
        api_url(&self.api_base(), path, query)
    }

    pub(crate) async fn set_proxy_mode(&self, mode: String) -> Result<()> {
        let url = self.api_url(&["configs"], None)?;
        let resp = self
            .api_client
            .patch(url)
            .headers(self.api_headers()?)
            .json(&serde_json::json!({ "mode": mode }))
            .send()
            .await?;

        if resp.status().is_success() {
            info!("Proxy mode set to {}", mode);
            Ok(())
        } else {
            warn!("Failed to set proxy mode: {}", resp.status());
            Err(Error::Other(format!(
                "Controller returned {}",
                resp.status()
            )))
        }
    }

    pub(crate) async fn apply_tun(&self, enable: bool) -> Result<()> {
        let tun = self.config.read().tun.clone();
        let patch = tun_patch_payload(&tun, enable)?;
        let url = self.api_url(&["configs"], None)?;
        let resp = self
            .api_client
            .patch(url)
            .headers(self.api_headers()?)
            .json(&patch)
            .send()
            .await?;

        if resp.status().is_success() {
            info!(
                "TUN mode {} applied to running core",
                if enable { "enabled" } else { "disabled" }
            );
            Ok(())
        } else {
            warn!("Failed to apply TUN: {}", resp.status());
            Err(Error::Other(format!(
                "Controller returned {}",
                resp.status()
            )))
        }
    }

    /// mihomo 可能静默跳过非法字段或 listen 失败。必须回读当前运行配置核对
    pub(crate) async fn get_tun_enable(&self) -> Result<bool> {
        let url = self.api_url(&["configs"], None)?;
        let resp = self
            .api_client
            .get(url)
            .headers(self.api_headers()?)
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(Error::Other(format!(
                "read-back TUN state failed: Controller returned {}",
                resp.status()
            )));
        }
        let live: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| Error::Other(format!("read-back TUN state decode failed: {}", e)))?;
        Ok(parse_tun_enable(&live))
    }

    /// 类型匹配必须按实际返回的大小写处理，不得假设全小写。
    pub(crate) async fn get_proxy_groups(&self) -> Result<Vec<serde_json::Value>> {
        let url = self.api_url(&["proxies"], None)?;
        let resp = self
            .api_client
            .get(url)
            .headers(self.api_headers()?)
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(Error::Other(format!(
                "Controller returned {}",
                resp.status()
            )));
        }

        let json: serde_json::Value = resp.json().await?;
        let mut groups = Vec::new();
        let mut regions: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        if let Some(proxies) = json.get("proxies").and_then(|v| v.as_object()) {
            for (name, value) in proxies {
                let group_type = value
                    .get("type")
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .to_string();
                if ["Selector", "URLTest", "Fallback", "LoadBalance", "Relay"]
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(&group_type))
                {
                    let now = value
                        .get("now")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let all = value
                        .get("all")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    for node in &all {
                        if let Some(region) = crate::util::region::detect_region(node) {
                            regions.insert(node.clone(), region.to_string());
                        }
                    }
                    groups.push(serde_json::json!({
                        "name": name,
                        "type": group_type,
                        "now": now,
                        "all": all,
                    }));
                }
            }
        }
        if let Some(proxies) = json.get("proxies").and_then(|v| v.as_object()) {
            for (name, value) in proxies {
                if regions.contains_key(name) {
                    continue;
                }
                let is_group = ["Selector", "URLTest", "Fallback", "LoadBalance", "Relay"]
                    .iter()
                    .any(|t| {
                        value
                            .get("type")
                            .and_then(|v| v.as_str())
                            .map(|x| t.eq_ignore_ascii_case(x))
                            .unwrap_or(false)
                    });
                if is_group {
                    continue;
                }
                if let Some(region) = crate::util::region::detect_region(name) {
                    regions.insert(name.clone(), region.to_string());
                }
            }
        }
        if !regions.is_empty() {
            let regions_json = serde_json::to_value(&regions).unwrap_or(serde_json::Value::Null);
            for g in groups.iter_mut() {
                if let Some(obj) = g.as_object_mut() {
                    obj.insert("regions".to_string(), regions_json.clone());
                }
            }
        }
        Ok(groups)
    }

    pub(crate) async fn get_proxies_raw(&self) -> Result<serde_json::Value> {
        let url = self.api_url(&["proxies"], None)?;
        let resp = self
            .api_client
            .get(url)
            .headers(self.api_headers()?)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Error::Other(format!(
                "Controller returned {}",
                resp.status()
            )));
        }
        Ok(resp.json().await?)
    }

    pub(crate) async fn get_rules(&self) -> Result<Vec<serde_json::Value>> {
        let url = self.api_url(&["rules"], None)?;
        let resp = self
            .api_client
            .get(url)
            .headers(self.api_headers()?)
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(Error::Other(format!(
                "Controller returned {}",
                resp.status()
            )));
        }

        let json: serde_json::Value = resp.json().await?;
        Ok(trim_rules(&json))
    }

    pub(crate) async fn select_proxy_group(&self, group: String, mut proxy: String) -> Result<()> {
        self.select_proxy_group_with_match(group, &mut proxy, true, None)
            .await
    }

    pub(crate) async fn select_proxy_group_exact(
        &self,
        group: String,
        expected_current: &str,
        proxy: String,
    ) -> Result<()> {
        let mut proxy = proxy;
        self.select_proxy_group_with_match(group, &mut proxy, false, Some(expected_current))
            .await
    }

    async fn select_proxy_group_with_match(
        &self,
        group: String,
        proxy: &mut String,
        allow_fuzzy_match: bool,
        expected_current: Option<&str>,
    ) -> Result<()> {
        let mut previous_proxy: Option<String> = None;
        let mut candidate_verified = false;
        let mut current_verified = expected_current.is_none();
        if let Ok(group_url) = self.api_url(&["proxies", &group], None) {
            if let Ok(response) = self
                .api_client
                .get(group_url)
                .headers(self.api_headers()?)
                .send()
                .await
            {
                if response.status().is_success() {
                    if let Ok(value) = response.json::<serde_json::Value>().await {
                        previous_proxy = value
                            .get("now")
                            .and_then(|value| value.as_str())
                            .filter(|value| !value.is_empty())
                            .map(str::to_string);
                        current_verified = expected_current
                            .is_none_or(|expected| previous_proxy.as_deref() == Some(expected));
                        if !current_verified {
                            return Err(Error::Other(
                                "Current proxy selection changed before failover".to_string(),
                            ));
                        }
                        if let Some(nodes) = value.get("all").and_then(|v| v.as_array()) {
                            let names: Vec<&str> =
                                nodes.iter().filter_map(|v| v.as_str()).collect();
                            candidate_verified = names.contains(&proxy.as_str());
                            if !candidate_verified {
                                if !allow_fuzzy_match {
                                    return Err(Error::Other(
                                        "Selected proxy is no longer a member of the group"
                                            .to_string(),
                                    ));
                                }
                                if let Some(replacement) = fuzzy_proxy_match(proxy, &names) {
                                    info!(
                                        "Resolved stale proxy selection '{}' -> '{}'",
                                        proxy, replacement
                                    );
                                    *proxy = replacement.to_string();
                                }
                            }
                        }
                    }
                }
            }
        }
        if !allow_fuzzy_match && (!candidate_verified || !current_verified) {
            return Err(Error::Other(
                "Unable to verify selected proxy group membership".to_string(),
            ));
        }
        let url = self.api_url(&["proxies", &group], None)?;
        let resp = self
            .api_client
            .put(url)
            .headers(self.api_headers()?)
            .json(&serde_json::json!({ "name": proxy }))
            .send()
            .await?;

        if resp.status().is_success() {
            info!("Selected {} -> {}", group, proxy);
            let mut targets = vec![group.as_str()];
            if let Some(previous) = previous_proxy.as_deref() {
                if previous != proxy.as_str() {
                    targets.push(previous);
                }
            }
            match self.close_connections_for_targets(&targets).await {
                Ok(n) if n > 0 => {
                    info!(
                        "Drained {} stale connection(s) after switch to '{}'",
                        n, proxy
                    )
                }
                Ok(_) => {}
                Err(e) => warn!(
                    "Failed to drain connections bound to the previous proxy after switch: {}",
                    e
                ),
            }
            Ok(())
        } else {
            warn!("Failed to select proxy group: {}", resp.status());
            Err(Error::Other(format!(
                "Controller returned {}",
                resp.status()
            )))
        }
    }

    pub(crate) async fn recover_after_network_change(&self) -> Result<()> {
        let flush_url = self.api_url(&["cache", "fakeip", "flush"], None)?;
        let flush = self
            .api_client
            .post(flush_url)
            .headers(self.api_headers()?)
            .send()
            .await?;
        if !flush.status().is_success() {
            warn!("Fake-IP cache flush returned {}", flush.status());
        }

        let group = crate::config::model::product_data::GROUP_AUTO;
        let group_url = self.api_url(&["proxies", group], None)?;
        let response = self
            .api_client
            .get(group_url)
            .headers(self.api_headers()?)
            .send()
            .await?;
        if !response.status().is_success() {
            return Ok(());
        }
        let value: serde_json::Value = response.json().await?;
        if value.get("type").and_then(|v| v.as_str()) != Some("URLTest")
            && value.get("type").and_then(|v| v.as_str()) != Some("url-test")
        {
            return Ok(());
        }
        let test_url = "https://www.msftconnecttest.com/connecttest.txt";
        let fake = {
            let cfg = self.config.read();
            crate::util::fetch::fake_ip_range_from_config(&cfg)
        };
        if let Err(error) = crate::util::fetch::validate_url_with(test_url, fake.as_ref()).await {
            warn!("Network recovery probe skipped: {}", error);
            return Ok(());
        }
        let query = [("url", test_url), ("timeout", "5000")];
        let delay_url = self.api_url(&["group", group, "delay"], Some(&query))?;
        let tested = match self
            .api_client
            .get(delay_url)
            .headers(self.api_headers()?)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(error) => {
                warn!("Automatic proxy-group retest request failed: {}", error);
                return Ok(());
            }
        };
        if !tested.status().is_success() {
            warn!("Automatic proxy-group retest returned {}", tested.status());
        }
        Ok(())
    }

    /// DoH upstream blocked, captive portal not authenticated — all make this
    /// the probe cannot run; silently skipped in that case.
    pub(crate) async fn probe_tun_connectivity(&self) -> Result<bool> {
        let group = crate::config::model::product_data::GROUP_AUTO;
        let group_url = self.api_url(&["proxies", group], None)?;
        let response = self
            .api_client
            .get(group_url)
            .headers(self.api_headers()?)
            .send()
            .await?;
        if !response.status().is_success() {
            return Ok(false);
        }
        let value: serde_json::Value = response.json().await?;
        if value.get("type").and_then(|v| v.as_str()) != Some("URLTest")
            && value.get("type").and_then(|v| v.as_str()) != Some("url-test")
        {
            return Ok(false);
        }
        let test_url = "https://www.msftconnecttest.com/connecttest.txt";
        let fake = {
            let cfg = self.config.read();
            crate::util::fetch::fake_ip_range_from_config(&cfg)
        };
        crate::util::fetch::validate_url_with(test_url, fake.as_ref()).await?;
        let query = [("url", test_url), ("timeout", "5000")];
        let delay_url = self.api_url(&["group", group, "delay"], Some(&query))?;
        let tested = self
            .api_client
            .get(delay_url)
            .headers(self.api_headers()?)
            .send()
            .await?;
        Ok(tested.status().is_success())
    }

    pub(crate) async fn close_connections_for_targets(&self, targets: &[&str]) -> Result<usize> {
        let url = self.api_url(&["connections"], None)?;
        let resp = self
            .api_client
            .get(url)
            .headers(self.api_headers()?)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Error::Other(format!(
                "Controller returned {}",
                resp.status()
            )));
        }
        let json: serde_json::Value = resp.json().await?;
        let Some(conns) = json.get("connections").and_then(|v| v.as_array()) else {
            return Ok(0);
        };

        let mut closed = 0usize;
        for conn in conns {
            let matches_target = conn
                .get("chains")
                .and_then(|chains| chains.as_array())
                .map(|chains| {
                    chains
                        .iter()
                        .any(|chain| chain.as_str().is_some_and(|chain| targets.contains(&chain)))
                })
                .unwrap_or(false);
            if !matches_target {
                continue;
            }
            let Some(id) = conn.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let del = self.api_url(&["connections", id], None)?;
            match self
                .api_client
                .delete(del)
                .headers(self.api_headers()?)
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => closed += 1,
                Ok(r) => warn!("DELETE /connections/{} returned {}", id, r.status()),
                Err(e) => warn!("DELETE /connections/{} failed: {}", id, e),
            }
        }
        Ok(closed)
    }

    pub(crate) async fn test_proxy_latency(
        &self,
        group: String,
        url: Option<String>,
    ) -> Result<Vec<serde_json::Value>> {
        let test_url =
            url.unwrap_or_else(|| "https://www.msftconnecttest.com/connecttest.txt".to_string());
        // 同样必须通过禁段校验，防止被当作跳板探测内网。
        let fake = {
            let cfg = self.config.read();
            crate::util::fetch::fake_ip_range_from_config(&cfg)
        };
        crate::util::fetch::validate_url_with(&test_url, fake.as_ref()).await?;
        let api_url = self.api_url(
            &["proxies", &group, "delay"],
            Some(&[("url", test_url.as_str()), ("timeout", "5000")]),
        )?;

        let req = self
            .api_client
            .get(api_url)
            .headers(self.api_headers()?)
            .send()
            .await?;

        if req.status().is_success() {
            let body: serde_json::Value = req.json().await.unwrap_or_default();
            Ok(vec![serde_json::json!({
                "group": group,
                "delay": body.get("delay"),
            })])
        } else {
            Ok(vec![serde_json::json!({
                "group": group,
                "delay": null,
                "message": format!("HTTP {}", req.status()),
            })])
        }
    }

    pub(crate) async fn get_connections(&self) -> Result<serde_json::Value> {
        const MAX_CONNECTIONS_RETURNED: usize = 500;

        let url = self.api_url(&["connections"], None)?;
        let resp = self
            .api_client
            .get(url)
            .headers(self.api_headers()?)
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(Error::Other(format!(
                "Controller returned {}",
                resp.status()
            )));
        }

        let json: serde_json::Value = resp.json().await?;
        let download_total = value_as_u64(json.get("downloadTotal"));
        let upload_total = value_as_u64(json.get("uploadTotal"));

        let mut connections = Vec::new();
        let total = json
            .get("connections")
            .and_then(|v| v.as_array())
            .map_or(0, Vec::len);
        if let Some(arr) = json.get("connections").and_then(|v| v.as_array()) {
            for conn in arr.iter().take(MAX_CONNECTIONS_RETURNED) {
                let metadata = conn.get("metadata");
                let host = metadata
                    .and_then(|m| m.get("host"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        metadata
                            .and_then(|m| m.get("remoteDestination"))
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                    })
                    .or_else(|| {
                        metadata
                            .and_then(|m| m.get("destinationIP"))
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                    })
                    .unwrap_or("")
                    .to_string();

                let network = metadata
                    .and_then(|m| m.get("network"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("tcp")
                    .to_string();

                let conn_type = metadata
                    .and_then(|m| m.get("type"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();

                let rule = conn
                    .get("rule")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let upload = value_as_u64(conn.get("upload"));
                let download = value_as_u64(conn.get("download"));
                let start = conn
                    .get("start")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let chains = conn
                    .get("chains")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();

                connections.push(serde_json::json!({
                    "id": conn.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    "host": host,
                    "network": network,
                    "type": conn_type,
                    "rule": rule,
                    "upload": upload,
                    "download": download,
                    "start": start,
                    "chains": chains,
                }));
            }
        }

        let truncated = total > MAX_CONNECTIONS_RETURNED;

        Ok(serde_json::json!({
            "download_total": download_total,
            "upload_total": upload_total,
            "total": total,
            "truncated": truncated,
            "connections": connections,
        }))
    }

    pub(crate) async fn close_all_connections(&self) -> Result<()> {
        let url = self.api_url(&["connections"], None)?;
        let resp = self
            .api_client
            .delete(url)
            .headers(self.api_headers()?)
            .send()
            .await?;

        if resp.status().is_success() {
            info!("All connections closed");
            Ok(())
        } else {
            warn!("Failed to close connections: {}", resp.status());
            Err(Error::Other(format!(
                "Controller returned {}",
                resp.status()
            )))
        }
    }
}

pub(crate) fn api_url(base: &str, path: &[&str], query: Option<&[(&str, &str)]>) -> Result<Url> {
    let mut url = Url::parse(base)
        .map_err(|_| Error::InvalidArgument(format!("bad external-controller url: {}", base)))?;
    {
        let mut segs = url
            .path_segments_mut()
            .map_err(|_| Error::InvalidArgument("bad controller path".to_string()))?;
        for s in path {
            segs.push(s);
        }
    }
    if let Some(q) = query {
        let mut pairs = url.query_pairs_mut();
        for (k, v) in q {
            pairs.append_pair(k, v);
        }
    }
    Ok(url)
}

pub(crate) fn authorization_headers(secret: &str) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    if !secret.is_empty() {
        let value = HeaderValue::from_str(&format!("Bearer {}", secret)).map_err(|_| {
            Error::Other(
                "控制器密钥包含非法字符（不允许的 HTTP header 字符），请检查配置".to_string(),
            )
        })?;
        headers.insert(AUTHORIZATION, value);
    }
    Ok(headers)
}

fn trim_rules(json: &serde_json::Value) -> Vec<serde_json::Value> {
    let str_field = |rule: &serde_json::Value, key: &str| -> String {
        rule.get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    json.get("rules")
        .and_then(|v| v.as_array())
        .map(|rules| {
            rules
                .iter()
                .map(|rule| {
                    serde_json::json!({
                        "type": str_field(rule, "type"),
                        "payload": str_field(rule, "payload"),
                        "proxy": str_field(rule, "proxy"),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn value_as_u64(v: Option<&serde_json::Value>) -> u64 {
    v.and_then(|v| v.as_u64())
        .or_else(|| v.and_then(|v| v.as_f64()).map(|f| f as u64))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tun_patch_preserves_settings_and_overrides_enable() {
        let tun = serde_json::json!({ "enable": false, "stack": "system", "mtu": 1400 });
        let enabled = tun_patch_payload(&tun, true).unwrap();
        assert_eq!(enabled["tun"]["enable"], true);
        assert_eq!(enabled["tun"]["stack"], "system");
        assert_eq!(enabled["tun"]["mtu"], 1400);

        let disabled = tun_patch_payload(&tun, false).unwrap();
        assert_eq!(disabled["tun"]["enable"], false);
    }

    #[test]
    fn tun_enable_parser_defaults_missing_or_malformed_state_to_false() {
        assert!(parse_tun_enable(
            &serde_json::json!({ "tun": { "enable": true } })
        ));
        assert!(!parse_tun_enable(
            &serde_json::json!({ "tun": { "enable": false } })
        ));
        assert!(!parse_tun_enable(&serde_json::json!({ "tun": {} })));
        assert!(!parse_tun_enable(
            &serde_json::json!({ "tun": { "enable": "true" } })
        ));
    }

    #[test]
    fn controller_pipe_name_is_stable_secret_derived_and_redacted() {
        let first = controller_pipe_name("install-secret-one");
        assert_eq!(first, controller_pipe_name("install-secret-one"));
        assert_ne!(first, controller_pipe_name("install-secret-two"));
        assert!(first.starts_with(r"\\.\pipe\ClashEdge-Mihomo-Controller-"));
        assert!(!first.contains("install-secret-one"));
    }

    #[test]
    fn fuzzy_proxy_match_strips_multiplier_and_handles_small_name_changes() {
        let candidates = ["🇺🇸 US Los Angeles 03 x1.20", "🇺🇸 US Los Angeles 30 x1.2"];
        assert_eq!(
            fuzzy_proxy_match("🇺🇸 US Los Angeles 03", &candidates),
            Some("🇺🇸 US Los Angeles 03 x1.20")
        );
        assert_eq!(strip_multiplier_suffix("relay ×1.5"), "relay");
    }

    #[test]
    fn fuzzy_proxy_match_rejects_ambiguous_or_distant_names() {
        assert_eq!(
            fuzzy_proxy_match("US node 1", &["US node 2", "US node 3"]),
            None
        );
        assert_eq!(fuzzy_proxy_match("old", &["a very different node"]), None);
        assert_eq!(fuzzy_proxy_match("US", &["JP"]), None);
    }

    #[test]
    fn trim_rules_keeps_only_type_payload_proxy() {
        let json = serde_json::json!({
            "rules": [
                {
                    "index": 0,
                    "type": "DomainSuffix",
                    "payload": "openai.com",
                    "proxy": "人工智能",
                    "size": -1,
                    "extra": { "hitCount": 3, "missCount": 1 }
                },
                { "type": "Match", "payload": "", "proxy": "DIRECT" }
            ]
        });
        let rules = trim_rules(&json);
        assert_eq!(rules.len(), 2);
        assert_eq!(
            rules[0],
            serde_json::json!({
                "type": "DomainSuffix",
                "payload": "openai.com",
                "proxy": "人工智能",
            })
        );
        assert_eq!(rules[0].as_object().unwrap().len(), 3);
        assert_eq!(rules[1]["type"], "Match");
        assert_eq!(rules[1]["payload"], "");
    }

    #[test]
    fn trim_rules_handles_empty_and_malformed_responses() {
        assert!(trim_rules(&serde_json::json!({ "rules": [] })).is_empty());
        assert!(trim_rules(&serde_json::json!({})).is_empty());
        assert!(trim_rules(&serde_json::json!({ "rules": "nope" })).is_empty());
        let rules = trim_rules(&serde_json::json!({ "rules": [ { "type": 7 }, {} ] }));
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0]["type"], "");
        assert_eq!(rules[1]["proxy"], "");
    }

    #[test]
    fn test_api_url_encodes_path_segments() {
        let url = api_url(
            "http://127.0.0.1:9090",
            &["proxies", "扶梯出行/香港"],
            Some(&[("timeout", "5000")]),
        )
        .unwrap();
        let s = url.to_string();
        assert!(
            s.contains("%2F"),
            "slash in group name must be encoded: {}",
            s
        );
        assert!(s.contains("timeout=5000"), "query preserved: {}", s);
        assert!(
            s.starts_with("http://127.0.0.1:9090/proxies/"),
            "base kept: {}",
            s
        );
    }
}
