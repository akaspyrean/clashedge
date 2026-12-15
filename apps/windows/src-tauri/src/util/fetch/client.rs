use std::net::SocketAddr;
use std::time::{Duration, Instant};

use reqwest::header::USER_AGENT;
use reqwest::redirect::Policy;
use reqwest::{Proxy, Url};
use tauri::{AppHandle, Manager};
use tracing::{info, warn};

use super::guards::{redact_url_for_log, validate_url_sync, validate_url_with};
use crate::config::model::Config;
use crate::util::error::{Error, Result};

const TIMEOUT: Duration = Duration::from_secs(30);

const MAX_REDIRECTS: usize = 3;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

const READ_TIMEOUT: Duration = Duration::from_secs(30);

const MIN_HOP_REMAINING: Duration = Duration::from_millis(100);

fn user_agent() -> String {
    format!(
        "ClashEdge/{} (clash.meta; mihomo)",
        crate::update::current_version()
    )
}

fn no_redirect_policy() -> Policy {
    Policy::none()
}

/// 直连优先、代理兜底地发起 GET 请求。
///
/// 流程：
/// 1. 先用直连 client（`no_proxy`）请求目标 URL；
/// 2. 直连失败（连接失败/超时/非 2xx）则改用应用自身 mihomo 混合端口
///    （`socks5://127.0.0.1:{mixed_port}`）作本地解析的 SOCKS5 代理重试一次；
/// 3. 返回最终 response（调用方负责消费 body / 检查状态码）。
///
/// 返回的 response 状态码不保证是 2xx——调用方需自行判定；
/// 但若直连已拿到 2xx，则不会发起代理重试。
///
/// SSRF + TOCTOU：目标 URL 必须先通过 `validate_url`（含 DNS 白名单检查，
/// 解析失败即拒绝）；校验返回的已验地址用 `resolve()` 钉定到客户端，
/// 避免连接时重新解析。重定向到新主机名时逐跳做完整异步校验再钉定。
pub async fn get_direct_first(app: &AppHandle, url: &str) -> Result<reqwest::Response> {
    get_direct_first_impl(app, url, Some(TIMEOUT), None, None).await
}

/// 大文件下载变体：`total_timeout=None` 时不设总超时（reqwest 的 `timeout()`
/// 覆盖整个请求周期含 body 读取，30s 会掐死几十 MB 的 geoip.dat 下载）。
/// 仅保留连接超时与读取超时（读取超时只约束单次 read 间隔，不限制总时长）；
/// 调用方必须自行以「大小上限 + 整体 deadline」兜底，防止慢速/恶意源把
/// 下载任务无限挂起。
pub async fn get_direct_first_streaming(app: &AppHandle, url: &str) -> Result<reqwest::Response> {
    get_direct_first_impl(app, url, None, None, None).await
}

pub async fn get_direct_first_with_validators(
    app: &AppHandle,
    url: &str,
    custom_ua: Option<&str>,
    validators: &reqwest::header::HeaderMap,
) -> Result<reqwest::Response> {
    get_direct_first_impl(app, url, Some(TIMEOUT), custom_ua, Some(validators)).await
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FetchRoute {
    Direct,
    LocalProxy,
}

fn apply_route(
    builder: reqwest::ClientBuilder,
    route: FetchRoute,
    proxy_url: &str,
) -> Result<reqwest::ClientBuilder> {
    Ok(match route {
        FetchRoute::Direct => builder.no_proxy(),
        FetchRoute::LocalProxy => builder.proxy(Proxy::all(proxy_url)?),
    })
}

pub fn fake_ip_range_from_config(cfg: &Config) -> Option<ipnet::IpNet> {
    if cfg.tun.enable && cfg.dns.enable && cfg.dns.enhanced_mode == "fake-ip" {
        cfg.dns.fake_ip_range.trim().parse().ok()
    } else {
        None
    }
}

fn fake_ip_range(app: &AppHandle) -> Option<ipnet::IpNet> {
    let cfg = app
        .state::<crate::AppState>()
        .config_manager
        .lock()
        .unwrap()
        .get_config();
    fake_ip_range_from_config(&cfg)
}

pub async fn validate_url_app(app: &AppHandle, url: &str) -> Result<()> {
    validate_url_with(url, fake_ip_range(app).as_ref())
        .await
        .map(|_| ())
}

async fn get_direct_first_impl(
    app: &AppHandle,
    url: &str,
    total_timeout: Option<Duration>,
    custom_ua: Option<&str>,
    validators: Option<&reqwest::header::HeaderMap>,
) -> Result<reqwest::Response> {
    let fake = fake_ip_range(app);
    // SSRF 防护：目标 URL 必须通过校验（含 DNS 白名单检查，返回已验地址）。
    // 返回空列表 = TUN + fake-ip 下的"未解析域名"，只能走本地代理（见 A3）。
    let resolved = validate_url_with(url, fake.as_ref()).await?;
    ensure_resolved_target_allowed(url, &resolved)?;
    let proxy_url = local_proxy_url(app);

    if resolved.is_empty() {
        info!(
            "Target {} resolves to fake-ip; fetching via local proxy (remote DNS)",
            redact_url_for_log(url)
        );
        let proxied = apply_route(
            build_client_with_resolved(url, &resolved, total_timeout)?,
            FetchRoute::LocalProxy,
            &to_remote_dns(&proxy_url, url)?,
        )?
        .redirect(no_redirect_policy())
        .build()?;
        return send_and_follow(
            &proxied,
            url,
            FetchRoute::LocalProxy,
            &proxy_url,
            total_timeout,
            fake.as_ref(),
            custom_ua,
            validators,
        )
        .await;
    }

    let direct = apply_route(
        build_client_with_resolved(url, &resolved, total_timeout)?,
        FetchRoute::Direct,
        "",
    )?
    .redirect(no_redirect_policy())
    .build()?;
    let proxied = apply_route(
        build_client_with_resolved(url, &resolved, total_timeout)?,
        FetchRoute::LocalProxy,
        &proxy_url,
    )?
    .redirect(no_redirect_policy())
    .build()?;
    send_direct_then_proxy(
        &direct,
        &proxied,
        url,
        &proxy_url,
        total_timeout,
        fake.as_ref(),
        custom_ua,
        validators,
    )
    .await
}

/// `socks5://` -> `socks5h://`（由代理端解析域名）。仅用于 fake-ip 场景：此时
/// 本机解析结果是假地址，必须把域名交给 mihomo 解析。
fn ensure_resolved_target_allowed(url: &str, resolved: &[SocketAddr]) -> Result<()> {
    if resolved.is_empty() {
        return Ok(());
    }
    let parsed = Url::parse(url)
        .map_err(|e| Error::InvalidArgument(format!("Invalid target URL: {}", e)))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| Error::InvalidArgument("Target URL has no host".to_string()))?;
    super::guards::ensure_all_globally_routable(host, resolved)
}

fn to_remote_dns(proxy_url: &str, target_url: &str) -> Result<String> {
    validate_url_sync(target_url)?;
    let parsed = Url::parse(target_url)
        .map_err(|e| Error::InvalidArgument(format!("Invalid target URL: {}", e)))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| Error::InvalidArgument("Target URL has no host".to_string()))?;
    super::guards::validate_node_server(host)?;
    Ok(proxy_url.replacen("socks5://", "socks5h://", 1))
}

#[allow(clippy::too_many_arguments)]
async fn send_direct_then_proxy(
    direct: &reqwest::Client,
    proxied: &reqwest::Client,
    url: &str,
    proxy_url: &str,
    total_timeout: Option<Duration>,
    fake: Option<&ipnet::IpNet>,
    custom_ua: Option<&str>,
    validators: Option<&reqwest::header::HeaderMap>,
) -> Result<reqwest::Response> {
    match send_and_follow(
        direct,
        url,
        FetchRoute::Direct,
        "",
        total_timeout,
        fake,
        custom_ua,
        validators,
    )
    .await
    {
        Ok(resp)
            if resp.status().is_success() || resp.status() == reqwest::StatusCode::NOT_MODIFIED =>
        {
            return Ok(resp)
        }
        Ok(resp) => {
            warn!(
                "Direct fetch got non-success status {} for {}; retrying via proxy",
                resp.status(),
                redact_url_for_log(url)
            );
        }
        Err(e) => {
            warn!(
                "Direct fetch failed for {}: {}; retrying via proxy",
                redact_url_for_log(url),
                e
            );
        }
    }

    info!(
        "Fetching {} via local proxy {}",
        redact_url_for_log(url),
        proxy_url
    );
    send_and_follow(
        proxied,
        url,
        FetchRoute::LocalProxy,
        proxy_url,
        total_timeout,
        fake,
        custom_ua,
        validators,
    )
    .await
}

fn build_client_with_resolved(
    url: &str,
    resolved: &[SocketAddr],
    total_timeout: Option<Duration>,
) -> Result<reqwest::ClientBuilder> {
    let parsed =
        Url::parse(url).map_err(|e| Error::InvalidArgument(format!("Invalid URL: {}", e)))?;
    let mut builder = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT);
    if let Some(t) = total_timeout {
        builder = builder.timeout(t);
    }
    if let Some(host) = parsed.host_str() {
        if !resolved.is_empty() {
            let host_no_brackets = host
                .strip_prefix('[')
                .and_then(|h| h.strip_suffix(']'))
                .unwrap_or(host);
            builder = builder.resolve_to_addrs(host_no_brackets, resolved);
        }
    }
    Ok(builder)
}

#[allow(clippy::too_many_arguments)]
async fn send_and_follow(
    client: &reqwest::Client,
    start_url: &str,
    route: FetchRoute,
    proxy_url: &str,
    total_timeout: Option<Duration>,
    fake: Option<&ipnet::IpNet>,
    custom_ua: Option<&str>,
    validators: Option<&reqwest::header::HeaderMap>,
) -> Result<reqwest::Response> {
    let deadline = total_timeout.map(|t| Instant::now() + t);
    let mut current_url = start_url.to_string();
    for _hop in 0..=MAX_REDIRECTS {
        // 每跳剩余时间：deadline 已耗尽（或不足最小阈值）直接判总超时
        let remaining = deadline.map(|d| d.saturating_duration_since(Instant::now()));
        if let Some(r) = remaining {
            if r < MIN_HOP_REMAINING {
                return Err(Error::Other(format!(
                    "request timed out: total deadline nearly exhausted before hop {} \
                     (remaining {:?} < minimum {:?}) for {}",
                    _hop,
                    r,
                    MIN_HOP_REMAINING,
                    redact_url_for_log(&current_url)
                )));
            }
        }
        let resolved = if _hop == 0 {
            Vec::new()
        } else {
            validate_url_with(&current_url, fake).await?
        };
        let req_url = current_url.clone();
        let req_client = if _hop == 0 {
            client.clone()
        } else {
            let hop_proxy = if resolved.is_empty() {
                if route == FetchRoute::Direct {
                    return Err(Error::Other(format!(
                        "redirect target {} needs the local proxy (fake-ip DNS)",
                        redact_url_for_log(&req_url)
                    )));
                }
                to_remote_dns(proxy_url, &req_url)?
            } else {
                proxy_url.to_string()
            };
            apply_route(
                build_client_with_resolved(&req_url, &resolved, remaining)?,
                route,
                &hop_proxy,
            )?
            .redirect(no_redirect_policy())
            .build()?
        };

        let mut request = req_client.get(&req_url).header(
            USER_AGENT,
            custom_ua.map_or_else(user_agent, str::to_string),
        );
        if _hop == 0 {
            if let Some(headers) = validators {
                request = request.headers(headers.clone());
            }
        }
        let send_fut = request.send();
        let resp = if let Some(r) = remaining {
            match tokio::time::timeout(r, send_fut).await {
                Ok(inner) => inner?,
                Err(_elapsed) => {
                    return Err(Error::Other(format!(
                        "request timed out: hop {} exceeded remaining {:?} of the shared \
                         total deadline for {}",
                        _hop,
                        r,
                        redact_url_for_log(&req_url)
                    )))
                }
            }
        } else {
            send_fut.await?
        };

        if resp.status().is_success() || resp.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(resp);
        }
        if !resp.status().is_redirection() {
            return Ok(resp);
        }
        let location = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| Error::Other(format!("redirect without Location: {}", resp.status())))?;
        let next_url = parsed_join(&current_url, location)?;
        warn!(
            "Following redirect {} -> {}",
            redact_url_for_log(&current_url),
            redact_url_for_log(next_url.as_str())
        );
        current_url = next_url.to_string();
    }
    Err(Error::Other(format!(
        "too many redirects (>{}) for {}",
        MAX_REDIRECTS, start_url
    )))
}

fn parsed_join(base: &str, location: &str) -> Result<Url> {
    let base_url = Url::parse(base)
        .map_err(|e| Error::InvalidArgument(format!("invalid base URL: {}: {}", base, e)))?;
    base_url.join(location).map_err(|e| {
        Error::InvalidArgument(format!("invalid redirect Location '{}': {}", location, e))
    })
}

fn local_proxy_url(app: &AppHandle) -> String {
    let port = app
        .state::<crate::AppState>()
        .config_manager
        .lock()
        .unwrap()
        .mixed_port();
    format!("socks5://127.0.0.1:{}", port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn parsed_join_resolves_relative_redirect() {
        let abs = parsed_join("https://example.com/a/b", "/c").unwrap();
        assert_eq!(abs.as_str(), "https://example.com/c");
        let abs = parsed_join("https://example.com/a/b", "c").unwrap();
        assert_eq!(abs.as_str(), "https://example.com/a/c");
        let abs = parsed_join("https://example.com/", "https://other.com/x").unwrap();
        assert_eq!(abs.as_str(), "https://other.com/x");
    }

    #[test]
    fn remote_dns_proxy_rejects_unsafe_targets() {
        for url in [
            "http://localhost/resource",
            "http://node.local/resource",
            "http://127.0.0.1/resource",
            "http://169.254.169.254/latest/meta-data",
            "http://10.0.0.1/resource",
        ] {
            assert!(
                to_remote_dns("socks5://127.0.0.1:7890", url).is_err(),
                "unsafe target must not reach local proxy: {url}"
            );
        }
    }

    #[test]
    fn remote_dns_proxy_accepts_validated_public_target() {
        assert_eq!(
            to_remote_dns("socks5://127.0.0.1:7890", "https://example.com/resource").unwrap(),
            "socks5h://127.0.0.1:7890"
        );
    }

    #[tokio::test]
    async fn direct_non_success_retries_through_pinned_socks5_fallback() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let direct_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let direct_addr = direct_listener.local_addr().unwrap();
        let direct_task = tokio::spawn(async move {
            let (mut conn, _) = direct_listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let _ = conn.read(&mut request).await.unwrap();
            conn.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
        });

        let socks_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_port = socks_listener.local_addr().unwrap().port();
        let socks_task = tokio::spawn(async move {
            let (mut conn, _) = socks_listener.accept().await.unwrap();
            let mut greeting = [0u8; 2];
            conn.read_exact(&mut greeting).await.unwrap();
            let mut methods = vec![0u8; greeting[1] as usize];
            conn.read_exact(&mut methods).await.unwrap();
            conn.write_all(&[5, 0]).await.unwrap();
            let mut header = [0u8; 4];
            conn.read_exact(&mut header).await.unwrap();
            assert_eq!(header[3], 1, "fallback must send a pinned IPv4 target");
            let mut target = [0u8; 6];
            conn.read_exact(&mut target).await.unwrap();
            assert_eq!(&target[..4], &[203, 0, 113, 9]);
            conn.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();
            let mut request = [0u8; 1024];
            let size = conn.read(&mut request).await.unwrap();
            assert!(String::from_utf8_lossy(&request[..size]).contains("fallback.example.test"));
            conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK")
                .await
                .unwrap();
        });

        let url = "http://fallback.example.test/resource";
        let direct = apply_route(
            build_client_with_resolved(url, &[direct_addr], Some(Duration::from_secs(5))).unwrap(),
            FetchRoute::Direct,
            "",
        )
        .unwrap()
        .redirect(no_redirect_policy())
        .build()
        .unwrap();
        let proxy_url = format!("socks5://127.0.0.1:{}", socks_port);
        let pinned = SocketAddr::new(Ipv4Addr::new(203, 0, 113, 9).into(), 80);
        let proxied = apply_route(
            build_client_with_resolved(url, &[pinned], Some(Duration::from_secs(5))).unwrap(),
            FetchRoute::LocalProxy,
            &proxy_url,
        )
        .unwrap()
        .redirect(no_redirect_policy())
        .build()
        .unwrap();

        let response = send_direct_then_proxy(
            &direct,
            &proxied,
            url,
            &proxy_url,
            Some(Duration::from_secs(5)),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        direct_task.await.unwrap();
        socks_task.await.unwrap();
    }

    /// integration：SOCKS5 fallback 必须同时满足：
    /// 1) SOCKS connect 目标是 validate_url 已验证的 IP（代理端不做 DNS）；
    /// 2) TLS ClientHello SNI 仍是原 hostname（证书 hostname 校验不被破坏）。
    #[tokio::test]
    async fn socks5_fallback_pins_ip_but_preserves_tls_sni() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_port = listener.local_addr().unwrap().port();
        let proxy_task = tokio::spawn(async move {
            let (mut conn, _) = listener.accept().await.unwrap();
            let mut greeting = [0u8; 2];
            conn.read_exact(&mut greeting).await.unwrap();
            assert_eq!(greeting[0], 5);
            let mut methods = vec![0u8; greeting[1] as usize];
            conn.read_exact(&mut methods).await.unwrap();
            conn.write_all(&[5, 0]).await.unwrap();

            let mut request = [0u8; 4];
            conn.read_exact(&mut request).await.unwrap();
            assert_eq!(&request[..3], &[5, 1, 0]);
            assert_eq!(
                request[3], 1,
                "SOCKS target must be IPv4, not a proxy-resolved domain"
            );
            let mut ip_and_port = [0u8; 6];
            conn.read_exact(&mut ip_and_port).await.unwrap();
            conn.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();

            let mut client_hello = Vec::new();
            let mut chunk = [0u8; 2048];
            for _ in 0..8 {
                match tokio::time::timeout(Duration::from_millis(250), conn.read(&mut chunk)).await
                {
                    Ok(Ok(0)) | Err(_) => break,
                    Ok(Ok(size)) => {
                        client_hello.extend_from_slice(&chunk[..size]);
                        if client_hello
                            .windows(b"tls-name.example.test".len())
                            .any(|window| window == b"tls-name.example.test")
                        {
                            break;
                        }
                    }
                    Ok(Err(e)) => panic!("failed reading TLS ClientHello: {}", e),
                }
            }
            (ip_and_port, client_hello)
        });

        let url = "https://tls-name.example.test/path";
        let resolved = vec![SocketAddr::new(Ipv4Addr::new(203, 0, 113, 7).into(), 443)];
        let builder =
            build_client_with_resolved(url, &resolved, Some(Duration::from_secs(5))).unwrap();
        let proxy_url = format!("socks5://127.0.0.1:{}", proxy_port);
        let client = apply_route(builder, FetchRoute::LocalProxy, &proxy_url)
            .unwrap()
            .redirect(no_redirect_policy())
            .build()
            .unwrap();

        let send_result = client
            .get(url)
            .header(USER_AGENT, user_agent())
            .send()
            .await;

        let (ip_and_port, client_hello) = tokio::time::timeout(Duration::from_secs(3), proxy_task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&ip_and_port[..4], &[203, 0, 113, 7]);
        assert_eq!(u16::from_be_bytes([ip_and_port[4], ip_and_port[5]]), 443);
        assert!(
            client_hello
                .windows(b"tls-name.example.test".len())
                .any(|window| window == b"tls-name.example.test"),
            "TLS ClientHello must preserve the original hostname as SNI (send={:?}, {} bytes: {:02x?})",
            send_result,
            client_hello.len(),
            &client_hello[..client_hello.len().min(96)]
        );
    }

    /// 重定向链共享总 deadline：任何一跳（含首跳）都不得越过整链总预算。
    ///
    /// 测试设计说明：第二跳重定向目标若用伪造主机名，`validate_url` 的真实
    /// DNS 查询会先行失败（`.test` TLD 无解析），连接根本到不了本地 listener；
    /// 因此用「首跳慢速」验证共享 deadline 的 per-hop 代码路径（与重定向跳
    /// 同一条逻辑：剩余时间检查 → client 超时 → tokio timeout 包裹），并用
    /// remaining 阈值分支与 None（streaming）模式补齐行为断言。
    #[tokio::test]
    async fn redirect_chain_enforces_shared_total_deadline() {
        use tokio::io::AsyncReadExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            while let Ok((mut conn, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = conn.read(&mut buf).await;
                    tokio::time::sleep(Duration::from_secs(10)).await;
                });
            }
        });

        let url = "http://slow-redirect.example.test/first";
        let client = apply_route(
            build_client_with_resolved(url, &[addr], None).unwrap(),
            FetchRoute::Direct,
            "",
        )
        .unwrap()
        .redirect(no_redirect_policy())
        .build()
        .unwrap();

        // 场景 A：总 deadline = 1s —— 必须在 ~1s（容忍 +500ms）内返回
        // 含超时语义的错误，而不是挂死。
        let start = Instant::now();
        let result = send_and_follow(
            &client,
            url,
            FetchRoute::Direct,
            "",
            Some(Duration::from_secs(1)),
            None,
            None,
            None,
        )
        .await;
        let elapsed = start.elapsed();
        let err = result.expect_err("total deadline must abort the request");
        assert!(
            format!("{}", err).contains("timed out"),
            "error must carry timeout semantics: {}",
            err
        );
        assert!(
            elapsed >= Duration::from_millis(900),
            "must not fail before the deadline: {:?}",
            elapsed
        );
        assert!(
            elapsed <= Duration::from_millis(1500),
            "must respect the 1s deadline (+500ms tolerance): {:?}",
            elapsed
        );

        let pending = tokio::time::timeout(
            Duration::from_millis(1500),
            send_and_follow(&client, url, FetchRoute::Direct, "", None, None, None, None),
        )
        .await;
        assert!(
            pending.is_err(),
            "None deadline mode must stay pending beyond 1.5s, got {:?}",
            pending
        );

        // 场景 C：剩余时间不足阈值（100ms）——发送前直接判总超时，立即返回。
        let start = Instant::now();
        let result = send_and_follow(
            &client,
            url,
            FetchRoute::Direct,
            "",
            Some(Duration::from_millis(50)),
            None,
            None,
            None,
        )
        .await;
        let err = result.expect_err("remaining below the minimum threshold must abort");
        assert!(
            format!("{}", err).contains("timed out"),
            "threshold error must carry timeout semantics: {}",
            err
        );
        assert!(
            start.elapsed() <= Duration::from_millis(200),
            "threshold branch must be immediate, took {:?}",
            start.elapsed()
        );

        server.abort();
    }

    #[tokio::test]
    #[ignore = "requires an isolated real Mihomo and internet access"]
    async fn real_https_fallback_targets_keep_tls_and_redirect_safety() {
        let proxy_url = std::env::var("CLASHEDGE_TEST_PROXY")
            .expect("set CLASHEDGE_TEST_PROXY to an isolated Mihomo SOCKS5 mixed-port");
        for url in [
            "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/geoip.dat",
            "https://raw.githubusercontent.com/akaspyrean/external/main/rules/direct.yaml",
            "https://cdn.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@release/geosite.dat",
        ] {
            let resolved = super::validate_url_with(url, None).await.unwrap();
            let client = apply_route(
                build_client_with_resolved(url, &resolved, Some(Duration::from_secs(45))).unwrap(),
                FetchRoute::LocalProxy,
                &proxy_url,
            )
            .unwrap()
            .redirect(no_redirect_policy())
            .build()
            .unwrap();
            let response = send_and_follow(
                &client,
                url,
                FetchRoute::LocalProxy,
                &proxy_url,
                Some(Duration::from_secs(45)),
                None,
                None,
                None,
            )
            .await
            .unwrap_or_else(|e| panic!("real proxy fetch failed for {}: {}", url, e));
            assert!(response.status().is_success(), "non-success for {}", url);
        }
    }
}
