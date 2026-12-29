/// Conservative per-line scrubbing for Mihomo stdout/stderr before it lands
/// on disk. Mihomo may echo proxy URIs (ss/vmess/trojan/...) containing
/// credentials and subscription URLs carrying tokens; those must never
/// reach the log files. Rules are intentionally narrow so ordinary
/// diagnostic lines survive untouched.
pub fn scrub_line(line: &str) -> String {
    let mut out = scrub_userinfo(line);
    out = scrub_opaque_proxy_payloads(&out);
    scrub_sensitive_query_params(&out)
}

/// `scheme://user:pass@host/...` -> `scheme://***@host/...`
fn scrub_userinfo(line: &str) -> String {
    let Some(scheme_pos) = line.find("://") else {
        return line.to_string();
    };
    let after = &line[scheme_pos + 3..];
    let authority_end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let authority = &after[..authority_end];
    let Some(at) = authority.rfind('@') else {
        return line.to_string();
    };
    if at == 0 {
        return line.to_string();
    }
    let userinfo_start = scheme_pos + 3;
    let mut out = String::with_capacity(line.len());
    out.push_str(&line[..userinfo_start]);
    out.push_str("***");
    out.push_str(&line[userinfo_start + at..]);
    out
}

/// Schemes whose payload after `scheme://` is the credential material
/// itself (base64 node config or `method:password@host`). If a userinfo
/// `@` survived scrub_userinfo the credentials are already gone; otherwise
/// the whole payload is replaced.
const OPAQUE_PAYLOAD_SCHEMES: [&str; 9] = [
    "ss://",
    "vmess://",
    "trojan://",
    "vless://",
    "hysteria://",
    "hysteria2://",
    "hy2://",
    "tuic://",
    "juicity://",
];

fn scrub_opaque_proxy_payloads(line: &str) -> String {
    let mut out = line.to_string();
    for scheme in OPAQUE_PAYLOAD_SCHEMES {
        let Some(start) = out.find(scheme) else {
            continue;
        };
        let payload_start = start + scheme.len();
        let rest = &out[payload_start..];
        if rest.starts_with("***@") {
            continue;
        }
        let payload_end = rest
            .find([' ', '\t', '"', '\'', ']', ')', ','])
            .unwrap_or(rest.len());
        let mut next = String::with_capacity(out.len());
        next.push_str(&out[..payload_start]);
        next.push_str("***");
        next.push_str(&rest[payload_end..]);
        out = next;
    }
    out
}

/// `?token=…&` style query values -> `***`
const SENSITIVE_QUERY_KEYS: [&str; 6] = [
    "token=",
    "password=",
    "pass=",
    "secret=",
    "key=",
    "api_key=",
];

fn scrub_sensitive_query_params(line: &str) -> String {
    let mut out = line.to_string();
    for key in SENSITIVE_QUERY_KEYS {
        let mut search_from = 0usize;
        while let Some(rel) = out[search_from..].find(key) {
            let value_start = search_from + rel + key.len();
            let value_end = out[value_start..]
                .find(['&', ' ', '"', '\'', ']', ')'])
                .map(|end| value_start + end)
                .unwrap_or(out.len());
            if value_end == value_start {
                search_from = value_start;
                continue;
            }
            out.replace_range(value_start..value_end, "***");
            search_from = value_start + 3;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::scrub_line;

    #[test]
    fn redacts_userinfo_in_proxy_uri() {
        assert_eq!(
            scrub_line("start proxy ss://aes-128-gcm:secretpw@1.2.3.4:8388 ok"),
            "start proxy ss://***@1.2.3.4:8388 ok"
        );
    }

    #[test]
    fn redacts_opaque_base64_payload() {
        let scrubbed = scrub_line("init vmess://eyJhZGQiOiIxLjIuMy40IiwiaWQiOiJ1dWlkIn0=");
        assert!(scrubbed.starts_with("init vmess://***"));
        assert!(!scrubbed.contains("eyJhZGQ"));
    }

    #[test]
    fn redacts_subscription_token_in_query() {
        assert_eq!(
            scrub_line("GET /download?target=clash&token=abc123def ok"),
            "GET /download?target=clash&token=*** ok"
        );
    }

    #[test]
    fn redacts_bare_ss_uri_without_userinfo() {
        let scrubbed = scrub_line("parse ss://YWVzLTEyOC1nY206cHdkQDEuMi4zLjQ6ODM4OA#node1");
        assert!(scrubbed.starts_with("parse ss://***"));
        assert!(!scrubbed.contains("YWVzLTEyOC1nY206"));
    }

    #[test]
    fn leaves_ordinary_log_lines_untouched() {
        let line = "INFO[0001] inbound/mixed: listening at 127.0.0.1:7890";
        assert_eq!(scrub_line(line), line);
    }

    #[test]
    fn leaves_urls_without_userinfo_untouched() {
        let line = "GET https://example.com/api/v1/version 200 OK";
        assert_eq!(scrub_line(line), line);
    }

    #[test]
    fn non_url_lines_pass_through() {
        let line = "panic: runtime error: index out of range [5]";
        assert_eq!(scrub_line(line), line);
    }
}
