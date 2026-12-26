//! 主机名都解析到 fake-ip 段。此时本地解析结果无法用于判断目标是否为内网，
//! 取不到答案一律 fail-closed——"无法确认目标是公网"不能当作"安全"。
//! 结果只用于校验（mihomo 连接时仍会自行解析，TOCTOU 窗口比"完全不校验"小得多）。
//! - 缓存值不得用于连接钉定（fake-ip 路径本来就返回空列表走 socks5h，不受影响）。

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::util::error::{Error, Result};
use once_cell::sync::Lazy;

const DEFAULT_DOH_ENDPOINTS: &[&str] = &[
    "https://120.53.53.53/dns-query",
    "https://1.12.12.12/dns-query",
    "https://223.5.5.5/resolve",
    "https://1.1.1.1/dns-query",
];
const DOH_TIMEOUT: Duration = Duration::from_secs(2);
const CACHE_TTL: Duration = Duration::from_secs(60);
const MAX_CACHE_ENTRIES: usize = 1024;

pub(super) fn parse_answers(body: &serde_json::Value) -> Vec<IpAddr> {
    body.get("Answer")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|r| matches!(r.get("type").and_then(|t| t.as_u64()), Some(1) | Some(28)))
                .filter_map(|r| r.get("data").and_then(|d| d.as_str()))
                .filter_map(|d| d.parse::<IpAddr>().ok())
                .collect()
        })
        .unwrap_or_default()
}

type CacheEntry = (Instant, Vec<IpAddr>);

static DOH_CACHE: Lazy<Mutex<HashMap<String, CacheEntry>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

static DOH_ENDPOINTS: Lazy<Mutex<Vec<String>>> = Lazy::new(|| {
    Mutex::new(
        DEFAULT_DOH_ENDPOINTS
            .iter()
            .map(|s| s.to_string())
            .collect(),
    )
});

pub fn set_doh_endpoints(endpoints: Vec<String>) {
    let mut guard = DOH_ENDPOINTS.lock().unwrap();
    if endpoints.is_empty() {
        *guard = DEFAULT_DOH_ENDPOINTS
            .iter()
            .map(|s| s.to_string())
            .collect();
    } else {
        *guard = endpoints;
    }
}

async fn query(
    client: &reqwest::Client,
    endpoint: &str,
    host: &str,
    rtype: &str,
) -> Result<Vec<IpAddr>> {
    let resp = client
        .get(endpoint)
        .query(&[("name", host), ("type", rtype)])
        .header("accept", "application/dns-json")
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(Error::Other(format!("DoH HTTP {}", resp.status())));
    }
    let body: serde_json::Value = resp.json().await?;
    Ok(parse_answers(&body))
}

async fn query_endpoint(
    client: &reqwest::Client,
    endpoint: &str,
    host: &str,
) -> Result<Vec<IpAddr>> {
    let (a_res, aaaa_res) = tokio::join!(
        query(client, endpoint, host, "A"),
        query(client, endpoint, host, "AAAA")
    );
    match (a_res, aaaa_res) {
        (Ok(mut v4), Ok(v6)) => {
            v4.extend(v6);
            Ok(v4)
        }
        (Ok(v4), Err(_)) if !v4.is_empty() => Ok(v4),
        (Err(_), Ok(v6)) if !v6.is_empty() => Ok(v6),
        (Err(e), _) | (_, Err(e)) => Err(e),
    }
}

pub async fn resolve_real_addrs(host: &str) -> Result<Vec<IpAddr>> {
    let endpoints = {
        let guard = DOH_ENDPOINTS.lock().unwrap();
        guard.clone()
    };
    resolve_with_endpoints(host, &endpoints).await
}

async fn resolve_with_endpoints(host: &str, endpoints: &[String]) -> Result<Vec<IpAddr>> {
    resolve_with_endpoints_timeout(host, endpoints, DOH_TIMEOUT).await
}

async fn resolve_with_endpoints_timeout(
    host: &str,
    endpoints: &[String],
    timeout: Duration,
) -> Result<Vec<IpAddr>> {
    {
        let mut cache = DOH_CACHE.lock().unwrap();
        if let Some((cached_at, addrs)) = cache.get(host) {
            if cached_at.elapsed() < CACHE_TTL {
                return Ok(addrs.clone());
            }
            cache.remove(host);
        }
    }

    let client = reqwest::Client::builder()
        .timeout(timeout)
        .no_proxy()
        .build()?;

    let mut last: Option<Error> = None;
    for ep in endpoints {
        let res = query_endpoint(&client, ep, host).await;
        match res {
            Ok(addrs) if !addrs.is_empty() => {
                let mut cache = DOH_CACHE.lock().unwrap();
                insert_cache_entry(
                    &mut cache,
                    host.to_string(),
                    addrs.clone(),
                    Instant::now(),
                    MAX_CACHE_ENTRIES,
                    CACHE_TTL,
                );
                return Ok(addrs);
            }
            Ok(_) => {
                last = Some(Error::Other("DoH empty response".into()));
            }
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| Error::Other("no DoH endpoint available".into())))
}

fn insert_cache_entry(
    cache: &mut HashMap<String, CacheEntry>,
    host: String,
    addrs: Vec<IpAddr>,
    now: Instant,
    max_entries: usize,
    ttl: Duration,
) {
    if max_entries == 0 {
        return;
    }
    if let Some(entry) = cache.get_mut(&host) {
        *entry = (now, addrs);
        return;
    }
    cache.retain(|_, (cached_at, _)| now.saturating_duration_since(*cached_at) < ttl);
    if cache.len() >= max_entries {
        if let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, (cached_at, _))| cached_at)
            .map(|(host, _)| host.clone())
        {
            cache.remove(&oldest);
        }
    }
    cache.insert(host, (now, addrs));
}

#[cfg(test)]
mod tests {
    use super::{
        insert_cache_entry, parse_answers, resolve_with_endpoints, resolve_with_endpoints_timeout,
        CacheEntry,
    };
    use std::collections::HashMap;
    use std::net::IpAddr;
    use std::time::{Duration, Instant};

    #[test]
    fn parses_a_and_aaaa_and_ignores_cname() {
        let body = serde_json::json!({
            "Status": 0,
            "Answer": [
                {"name": "x.", "type": 5, "data": "y.example."},
                {"name": "y.", "type": 1, "data": "93.184.216.34"},
                {"name": "y.", "type": 28, "data": "2606:2800:220:1::1"},
                {"name": "y.", "type": 1, "data": "not-an-ip"}
            ]
        });
        let got = parse_answers(&body);
        assert_eq!(got.len(), 2);
        assert!(got.contains(&"93.184.216.34".parse().unwrap()));
    }

    #[test]
    fn missing_answer_is_empty() {
        assert!(parse_answers(&serde_json::json!({"Status": 3})).is_empty());
    }

    #[test]
    fn cache_insert_evicts_oldest_entry_at_capacity() {
        let now = std::time::Instant::now();
        let mut cache: HashMap<String, CacheEntry> = HashMap::from([
            ("old.test".into(), (now - Duration::from_secs(2), vec![])),
            ("new.test".into(), (now - Duration::from_secs(1), vec![])),
        ]);
        insert_cache_entry(
            &mut cache,
            "fresh.test".into(),
            vec!["1.2.3.4".parse::<IpAddr>().unwrap()],
            now,
            2,
            Duration::from_secs(60),
        );
        assert_eq!(cache.len(), 2);
        assert!(!cache.contains_key("old.test"));
        assert!(cache.contains_key("new.test"));
        assert!(cache.contains_key("fresh.test"));
    }

    #[test]
    fn cache_insert_removes_expired_entries() {
        let now = std::time::Instant::now();
        let mut cache: HashMap<String, CacheEntry> = HashMap::from([(
            "expired.test".into(),
            (now - Duration::from_secs(61), vec![]),
        )]);
        insert_cache_entry(
            &mut cache,
            "fresh.test".into(),
            vec!["1.2.3.4".parse::<IpAddr>().unwrap()],
            now,
            2,
            Duration::from_secs(60),
        );
        assert_eq!(cache.len(), 1);
        assert!(!cache.contains_key("expired.test"));
        assert!(cache.contains_key("fresh.test"));
    }

    #[tokio::test]
    async fn endpoint_parallel_a_aaaa() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let _n = tokio::io::AsyncReadExt::read(&mut sock, &mut buf)
                    .await
                    .unwrap();
                let req = String::from_utf8_lossy(&buf);
                // 注意 "type=A" 是 "type=AAAA" 的子串，必须先判 AAAA
                let is_aaaa = req.contains("type=AAAA");
                let is_a = !is_aaaa && req.contains("type=A");
                let delay = if is_a {
                    100
                } else if is_aaaa {
                    150
                } else {
                    0
                };
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let body = if is_a {
                    r#"{"Status":0,"Answer":[{"name":"example.com.","type":1,"data":"93.184.216.34"}]}"#
                } else if is_aaaa {
                    r#"{"Status":0,"Answer":[{"name":"example.com.","type":28,"data":"2606:2800:220:1::1"}]}"#
                } else {
                    "{}"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/dns-json\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                tokio::io::AsyncWriteExt::write_all(&mut sock, resp.as_bytes())
                    .await
                    .unwrap();
                tokio::io::AsyncWriteExt::shutdown(&mut sock).await.unwrap();
            }
        });

        let mock_endpoint = format!("http://{addr}/dns-query");
        let start = Instant::now();
        let res = resolve_with_endpoints("endpoint-parallel.test", &[mock_endpoint]).await;
        let elapsed = start.elapsed();

        server.abort();
        assert!(res.is_ok(), "query failed: {:?}", res.err());
        let addrs = res.unwrap();
        assert_eq!(addrs.len(), 2);
        assert!(
            elapsed < Duration::from_millis(300),
            "expected parallel (~150ms), got {:?}",
            elapsed
        );
    }

    #[tokio::test]
    async fn cache_hit_skips_network() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hit_count = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let hit_count_clone = hit_count.clone();

        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let _n = tokio::io::AsyncReadExt::read(&mut sock, &mut buf)
                    .await
                    .unwrap();
                *hit_count_clone.lock().unwrap() += 1;
                let body =
                    r#"{"Status":0,"Answer":[{"name":"cache.test.","type":1,"data":"1.2.3.4"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/dns-json\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                tokio::io::AsyncWriteExt::write_all(&mut sock, resp.as_bytes())
                    .await
                    .unwrap();
                tokio::io::AsyncWriteExt::shutdown(&mut sock).await.unwrap();
            }
        });

        let mock_endpoint = format!("http://{addr}/dns-query");
        let _ = resolve_with_endpoints("cache.test", std::slice::from_ref(&mock_endpoint)).await;
        let _ = resolve_with_endpoints("cache.test", std::slice::from_ref(&mock_endpoint)).await;

        server.abort();
        let hits = *hit_count.lock().unwrap();
        assert_eq!(
            hits, 2,
            "expected 2 network hits (A+AAAA on 1st call, cache hit on 2nd), got {hits}"
        );
    }

    #[tokio::test]
    async fn failure_not_cached() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hit_count = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let hit_count_clone = hit_count.clone();

        let server1 = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _n = tokio::io::AsyncReadExt::read(&mut sock, &mut buf)
                .await
                .unwrap();
            *hit_count_clone.lock().unwrap() += 1;
            let resp = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n";
            tokio::io::AsyncWriteExt::write_all(&mut sock, resp.as_bytes())
                .await
                .unwrap();
            tokio::io::AsyncWriteExt::shutdown(&mut sock).await.unwrap();
        });

        let mock_endpoint = format!("http://{addr}/dns-query");
        let _ = resolve_with_endpoints("fail.test", &[mock_endpoint]).await;
        server1.await.unwrap();

        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let hit_count2 = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let hit_count2_clone = hit_count2.clone();
        let server2 = tokio::spawn(async move {
            let (mut sock, _) = listener2.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _n = tokio::io::AsyncReadExt::read(&mut sock, &mut buf)
                .await
                .unwrap();
            *hit_count2_clone.lock().unwrap() += 1;
            let body =
                r#"{"Status":0,"Answer":[{"name":"recover.test.","type":1,"data":"5.6.7.8"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/dns-json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            tokio::io::AsyncWriteExt::write_all(&mut sock, resp.as_bytes())
                .await
                .unwrap();
            tokio::io::AsyncWriteExt::shutdown(&mut sock).await.unwrap();
        });

        let mock_endpoint2 = format!("http://{addr2}/dns-query");
        let res = resolve_with_endpoints("recover.test", &[mock_endpoint2]).await;
        server2.await.unwrap();

        assert!(res.is_ok());
        let hits1 = *hit_count.lock().unwrap();
        let hits2 = *hit_count2.lock().unwrap();
        assert_eq!(hits1, 1, "first attempt hit network");
        assert_eq!(
            hits2, 1,
            "second attempt (after failure) should hit network again, not cache"
        );
    }

    #[tokio::test]
    async fn a_only_success_path() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let _n = tokio::io::AsyncReadExt::read(&mut sock, &mut buf)
                    .await
                    .unwrap();
                let req = String::from_utf8_lossy(&buf);
                // 注意 "type=A" 是 "type=AAAA" 的子串，必须先判 AAAA
                let is_aaaa = req.contains("type=AAAA");
                let is_a = !is_aaaa && req.contains("type=A");
                let (status, body) = if is_a {
                    (
                        "200 OK",
                        r#"{"Status":0,"Answer":[{"name":"aonly.test.","type":1,"data":"9.9.9.9"}]}"#,
                    )
                } else {
                    ("500 Internal Server Error", "{}")
                };
                let resp = format!(
                    "HTTP/1.1 {}\r\nContent-Type: application/dns-json\r\nContent-Length: {}\r\n\r\n{}",
                    status,
                    body.len(),
                    body
                );
                tokio::io::AsyncWriteExt::write_all(&mut sock, resp.as_bytes())
                    .await
                    .unwrap();
                tokio::io::AsyncWriteExt::shutdown(&mut sock).await.unwrap();
            }
        });

        let mock_endpoint = format!("http://{addr}/dns-query");
        let res = resolve_with_endpoints("aonly.test", &[mock_endpoint]).await;
        server.abort();

        assert!(res.is_ok());
        let addrs = res.unwrap();
        assert_eq!(addrs.len(), 1);
        assert_eq!(addrs[0], "9.9.9.9".parse::<std::net::IpAddr>().unwrap());
    }

    #[tokio::test]
    async fn both_endpoints_unreachable_timeout_bound() {
        let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener1.local_addr().unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let hang = |listener: tokio::net::TcpListener| {
            tokio::spawn(async move {
                let mut held = Vec::new();
                loop {
                    let Ok((sock, _)) = listener.accept().await else {
                        break;
                    };
                    held.push(sock);
                }
            })
        };
        let server1 = hang(listener1);
        let server2 = hang(listener2);

        let start = Instant::now();
        let res = resolve_with_endpoints_timeout(
            "unreachable.invalid.test",
            &[
                format!("http://{addr1}/dns-query"),
                format!("http://{addr2}/dns-query"),
            ],
            Duration::from_millis(200),
        )
        .await;
        let elapsed = start.elapsed();

        server1.abort();
        server2.abort();
        assert!(res.is_err());
        assert!(
            elapsed < Duration::from_secs(2),
            "total timeout should be bounded, got {:?}",
            elapsed
        );
    }
}
