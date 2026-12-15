use std::time::Duration;

use crate::util::error::{Error, Result};

const PORT_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) async fn probe_tcp<A: tokio::net::ToSocketAddrs>(
    addr: A,
    timeout: Duration,
) -> Result<()> {
    tokio::time::timeout(timeout, tokio::net::TcpStream::connect(addr))
        .await
        .map_err(|_| Error::Other("port probe timed out".to_string()))?
        .map_err(|e| Error::Other(format!("port not listening: {}", e)))?;
    Ok(())
}

pub(crate) async fn probe_str_addr(addr: &str) -> Result<()> {
    match tokio::time::timeout(PORT_PROBE_TIMEOUT, tokio::net::TcpStream::connect(addr)).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(Error::Other(format!("{} not listening: {}", addr, e))),
        Err(_) => Err(Error::Other(format!("{} probe timed out", addr))),
    }
}

pub(crate) fn normalize_dns_listen(listen: &str) -> String {
    let normalized = listen.replacen("[::]:", "[::1]:", 1);
    let normalized = normalized.replacen("0.0.0.0:", "127.0.0.1:", 1);
    if normalized.starts_with(':') {
        format!("127.0.0.1{}", normalized)
    } else {
        normalized
    }
}

pub(crate) fn parse_bind_error(content: &str) -> Option<String> {
    content.lines().find_map(|line| {
        if !line.contains("level=error") {
            return None;
        }
        let detail = line
            .split("msg=")
            .nth(1)
            .unwrap_or_default()
            .trim_matches('"')
            .trim();
        let bind_error = detail.contains("bind:")
            || detail.contains("address already in use")
            || detail.contains("Only one usage of each socket address");
        if !bind_error {
            return None;
        }
        Some(format!(
            "端口绑定失败：{}。请先关闭占用该端口的程序（如旧版 Clash.F.Win 仍在后台运行）后重试。",
            detail
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_bind_error_detects_port_conflict() {
        // 正常启动日志：无 level=error+bind → None
        let ok = "time=\"...\" level=info msg=\"RESTful API listening at: 127.0.0.1:50715\"\n";
        assert_eq!(parse_bind_error(ok), None);

        let conflict = "time=\"...\" level=error msg=\"Start Mixed(http+socks) server error: listen tcp 127.0.0.1:7890: bind: Only one usage of each socket address (protocol/network address/port) is normally permitted.\"\n";
        let msg = parse_bind_error(conflict).unwrap();
        assert!(msg.contains("7890"), "should name the port: {}", msg);
        assert!(
            msg.contains("关闭占用该端口的程序"),
            "actionable hint: {}",
            msg
        );

        let provider = "time=\"...\" level=error msg=\"[Provider] direct pull error: context deadline exceeded\"\n";
        assert_eq!(parse_bind_error(provider), None);
    }

    // dns.listen 归一化（探测地址必须可连接）
    #[test]
    fn test_normalize_dns_listen() {
        assert_eq!(normalize_dns_listen("127.0.0.1:1053"), "127.0.0.1:1053");
        assert_eq!(normalize_dns_listen("0.0.0.0:1053"), "127.0.0.1:1053");
        assert_eq!(normalize_dns_listen(":1053"), "127.0.0.1:1053");
        assert_eq!(normalize_dns_listen("[::]:1053"), "[::1]:1053");
    }

    #[test]
    fn parse_bind_error_ignores_node_names_containing_bind() {
        let line = "time=\"...\" level=error msg=\"proxy bind-node started: bind-node\"\n";
        assert_eq!(parse_bind_error(line), None);
    }
}
