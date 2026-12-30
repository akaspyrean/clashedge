const SUBSCRIBE_URL: &str = "subscribe-url:";
const SUBSCRIPTION_USERINFO: &str = "subscription-userinfo:";
const SUBSCRIPTION_ETAG: &str = "subscription-etag:";
const SUBSCRIPTION_LAST_MODIFIED: &str = "subscription-last-modified:";
const SUBSCRIBE_USER_AGENT: &str = "subscribe-user-agent:";

const HEADER_KEYS: &[&str] = &[
    SUBSCRIBE_URL,
    SUBSCRIPTION_USERINFO,
    SUBSCRIPTION_ETAG,
    SUBSCRIPTION_LAST_MODIFIED,
    SUBSCRIBE_USER_AGENT,
];

fn header_value<'a>(content: &'a str, key: &str) -> Option<&'a str> {
    content.lines().find_map(|line| {
        let rest = line
            .trim()
            .trim_start_matches('\u{feff}')
            .strip_prefix('#')?
            .trim_start();
        let value = rest.strip_prefix(key)?.trim();
        (!value.is_empty()).then_some(value)
    })
}

fn is_header_line(line: &str, key: &str) -> bool {
    line.trim_start()
        .trim_start_matches('\u{feff}')
        .strip_prefix('#')
        .map(|rest| rest.trim_start().starts_with(key))
        .unwrap_or(false)
}

pub fn extract_subscribe_url(content: &str) -> Option<String> {
    header_value(content, SUBSCRIBE_URL).map(str::to_string)
}

pub fn extract_subscription_userinfo(content: &str) -> Option<String> {
    header_value(content, SUBSCRIPTION_USERINFO).map(str::to_string)
}

pub fn extract_subscription_etag(content: &str) -> Option<String> {
    header_value(content, SUBSCRIPTION_ETAG).and_then(sanitize_etag)
}

pub fn extract_subscription_last_modified(content: &str) -> Option<String> {
    header_value(content, SUBSCRIPTION_LAST_MODIFIED).and_then(sanitize_last_modified)
}

pub fn extract_subscribe_user_agent(content: &str) -> Option<String> {
    header_value(content, SUBSCRIBE_USER_AGENT).map(str::to_string)
}

/// Base64 payloads cannot contain comment lines, so the header must be gone
pub fn strip_subscribe_header(content: &str) -> String {
    let has_bom = content.starts_with('\u{feff}');
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut stripped = content
        .lines()
        .filter(|line| !HEADER_KEYS.iter().any(|key| is_header_line(line, key)))
        .collect::<Vec<_>>()
        .join("\n");
    if has_bom {
        stripped.insert(0, '\u{feff}');
    }
    stripped
}

fn sanitize_visible_ascii(raw: &str, max_len: usize) -> Option<String> {
    let value = raw.trim();
    if value.is_empty()
        || value.len() > max_len
        || !value.bytes().all(|b| (0x20..=0x7e).contains(&b))
    {
        return None;
    }
    Some(value.to_string())
}

pub fn sanitize_etag(raw: &str) -> Option<String> {
    sanitize_visible_ascii(raw, 500)
}

pub fn sanitize_last_modified(raw: &str) -> Option<String> {
    sanitize_visible_ascii(raw, 128)
}

pub fn sanitize_user_agent(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| ('\x20'..='\x7e').contains(c))
        .take(200)
        .collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

pub fn sanitize_userinfo(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '=' | ';' | '.' | ' ' | '_' | '-'))
        .take(200)
        .collect();
    let cleaned = cleaned.trim();
    cleaned.contains('=').then(|| cleaned.to_string())
}

pub fn build_header(url: &str, userinfo: Option<&str>, user_agent: Option<&str>) -> String {
    let mut header = format!("# {SUBSCRIBE_URL} {url}\n");
    if let Some(userinfo) = userinfo {
        header.push_str(&format!("# {SUBSCRIPTION_USERINFO} {userinfo}\n"));
    }
    if let Some(user_agent) = user_agent {
        header.push_str(&format!("# {SUBSCRIBE_USER_AGENT} {user_agent}\n"));
    }
    header
}

pub fn append_etag(header: &mut String, etag: Option<&str>) {
    if let Some(etag) = etag.and_then(sanitize_etag) {
        header.push_str(&format!("# {SUBSCRIPTION_ETAG} {etag}\n"));
    }
}

pub fn append_last_modified(header: &mut String, last_modified: Option<&str>) {
    if let Some(last_modified) = last_modified.and_then(sanitize_last_modified) {
        header.push_str(&format!("# {SUBSCRIPTION_LAST_MODIFIED} {last_modified}\n"));
    }
}

pub fn apply_header_user_agent(content: &str, user_agent: Option<&str>) -> String {
    let has_bom = content.starts_with('\u{feff}');
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let ends_with_newline = content.ends_with('\n');
    let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
    let ua_idx = lines
        .iter()
        .position(|line| is_header_line(line, SUBSCRIBE_USER_AGENT));

    match (user_agent, ua_idx) {
        (Some(ua), Some(idx)) => lines[idx] = format!("# {SUBSCRIBE_USER_AGENT} {ua}"),
        (Some(ua), None) => {
            let insert_at = lines
                .iter()
                .position(|line| is_header_line(line, SUBSCRIBE_URL))
                .map(|idx| idx + 1)
                .unwrap_or(0);
            lines.insert(insert_at, format!("# {SUBSCRIBE_USER_AGENT} {ua}"));
        }
        (None, Some(idx)) => {
            lines.remove(idx);
        }
        (None, None) => {}
    }

    let mut out = lines.join("\n");
    if has_bom {
        out.insert(0, '\u{feff}');
    }
    if ends_with_newline {
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# subscribe-url: https://example.com/sub/token\n\
# subscription-userinfo: upload=1; download=2; total=100\n\
# subscription-etag: \"abc123\"\n\
# subscription-last-modified: Wed, 21 Oct 2015 07:28:00 GMT\n\
# subscribe-user-agent: ClashEdge/1\n\
proxies:\n  - name: a\n";

    #[test]
    fn reads_every_header() {
        assert_eq!(
            extract_subscribe_url(SAMPLE).as_deref(),
            Some("https://example.com/sub/token")
        );
        assert_eq!(
            extract_subscription_userinfo(SAMPLE).as_deref(),
            Some("upload=1; download=2; total=100")
        );
        assert_eq!(
            extract_subscription_etag(SAMPLE).as_deref(),
            Some("\"abc123\"")
        );
        assert_eq!(
            extract_subscription_last_modified(SAMPLE).as_deref(),
            Some("Wed, 21 Oct 2015 07:28:00 GMT")
        );
        assert_eq!(
            extract_subscribe_user_agent(SAMPLE).as_deref(),
            Some("ClashEdge/1")
        );
    }

    #[test]
    fn reads_subscription_url_after_bom_and_document_marker() {
        assert_eq!(
            extract_subscribe_url(
                "\u{feff}# subscribe-url: https://example.com/first\nproxies: []\n"
            )
            .as_deref(),
            Some("https://example.com/first")
        );
        assert_eq!(
            extract_subscribe_url("\u{feff}--- # document start\n# subscribe-url: https://example.com/after-marker\nproxies: []\n")
                .as_deref(),
            Some("https://example.com/after-marker")
        );
    }

    #[test]
    fn accepts_compact_header_spelling() {
        let compact = "#subscribe-url: https://example.com/x\n#subscribe-user-agent: ua\n";
        assert_eq!(
            extract_subscribe_url(compact).as_deref(),
            Some("https://example.com/x")
        );
        assert_eq!(extract_subscribe_user_agent(compact).as_deref(), Some("ua"));
    }

    #[test]
    fn strip_removes_header_only() {
        assert_eq!(strip_subscribe_header(SAMPLE), "proxies:\n  - name: a");
    }

    #[test]
    fn stripping_bom_prefixed_subscription_header_keeps_bom() {
        assert_eq!(
            strip_subscribe_header(
                "\u{feff}# subscribe-url: https://example.com/token\nproxies: []\n"
            ),
            "\u{feff}proxies: []"
        );
    }

    #[test]
    fn sanitizers_reject_injection() {
        assert_eq!(
            sanitize_user_agent("a\r\nInjected: 1"),
            Some("aInjected: 1".into())
        );
        assert_eq!(sanitize_user_agent("\u{7f}"), None);
        assert_eq!(
            sanitize_userinfo("upload=1; download=2"),
            Some("upload=1; download=2".into())
        );
        assert_eq!(sanitize_userinfo("no-equals"), None);
        assert_eq!(sanitize_etag("x".repeat(501).as_str()), None);
    }

    #[test]
    fn user_agent_header_is_updated_in_place() {
        let updated = apply_header_user_agent(SAMPLE, Some("new-ua"));
        assert_eq!(
            extract_subscribe_user_agent(&updated).as_deref(),
            Some("new-ua")
        );
        assert_eq!(updated.matches("# subscribe-user-agent:").count(), 1);
        assert!(updated.ends_with('\n'));

        let removed = apply_header_user_agent(&updated, None);
        assert_eq!(extract_subscribe_user_agent(&removed), None);
    }

    #[test]
    fn bom_prefixed_first_line_user_agent_can_be_replaced_and_removed() {
        let input = "\u{feff}# subscribe-user-agent: old-agent\nproxies: []\n";
        let replaced = apply_header_user_agent(input, Some("new-agent"));
        assert!(replaced.starts_with("\u{feff}# subscribe-user-agent: new-agent\n"));
        assert_eq!(
            extract_subscribe_user_agent(&replaced).as_deref(),
            Some("new-agent")
        );

        let removed = apply_header_user_agent(input, None);
        assert!(removed.starts_with("\u{feff}proxies: []\n"));
        assert_eq!(extract_subscribe_user_agent(&removed), None);
    }

    #[test]
    fn user_agent_header_inserts_after_url() {
        let content = "# subscribe-url: https://example.com/x\nproxies: []\n";
        let out = apply_header_user_agent(content, Some("ua"));
        assert_eq!(
            out,
            "# subscribe-url: https://example.com/x\n# subscribe-user-agent: ua\nproxies: []\n"
        );
    }

    #[test]
    fn header_roundtrip() {
        let mut header = build_header("https://example.com/x", Some("upload=1"), Some("ua"));
        append_etag(&mut header, Some("\"e\""));
        append_last_modified(&mut header, Some("Wed, 21 Oct 2015 07:28:00 GMT"));
        let content = format!("{header}proxies: []\n");
        assert_eq!(
            extract_subscribe_url(&content).as_deref(),
            Some("https://example.com/x")
        );
        assert_eq!(
            extract_subscription_etag(&content).as_deref(),
            Some("\"e\"")
        );
        assert_eq!(strip_subscribe_header(&content), "proxies: []");
    }
}
