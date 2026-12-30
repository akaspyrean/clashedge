//! 不能像其它 REST 端点一样一次读完（这就是"日志需通过外部控制器接口获取，

use std::time::Duration;

use tauri::{AppHandle, Emitter};

use crate::util::error::Error;

const MAX_LINE_BUFFER: usize = 1024 * 1024;
const MAX_TOTAL_BUFFER: usize = 4 * 1024 * 1024;
const MAX_LOG_MESSAGE_BYTES: usize = 16 * 1024;

const RECONNECT_BACKOFF_INITIAL: Duration = Duration::from_secs(2);
const RECONNECT_BACKOFF_MAX: Duration = Duration::from_secs(30);

pub const EVENT_LOG_LINE: &str = "log-line";
pub const EVENT_LOG_CONNECTED: &str = "log-connected";
pub const EVENT_LOG_ERROR: &str = "log-error";

const LOG_BATCH_MAX_ENTRIES: usize = 32;
const LOG_BATCH_MAX_WAIT: Duration = Duration::from_millis(50);

pub fn spawn_log_stream(
    app: AppHandle,
    controller: &str,
    secret: &str,
) -> tauri::async_runtime::JoinHandle<()> {
    let controller = controller.to_string();
    let secret = secret.to_string();

    tauri::async_runtime::spawn(async move {
        let base = if controller.starts_with("http://") || controller.starts_with("https://") {
            controller
        } else {
            format!("http://{}", controller)
        };
        let url = format!("{}/logs?level=debug", base);
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let mut down = false;
        let mut backoff = RECONNECT_BACKOFF_INITIAL;
        let mut headers = reqwest::header::HeaderMap::new();
        match crate::core::controller::authorization_headers(&secret) {
            Ok(h) => headers = h,
            Err(e) => {
                tracing::warn!("Invalid controller secret for log stream: {}", e);
                emit_error(&app, &mut down, &e.to_string());
            }
        }

        loop {
            let mut session_up = false;
            match client.get(&url).headers(headers.clone()).send().await {
                Ok(resp) if resp.status().is_success() => {
                    down = false;
                    session_up = true;
                    let _ = app.emit(EVENT_LOG_CONNECTED, ());
                    let mut stream = resp;
                    let mut buffer = Vec::new();
                    let mut batch: Vec<serde_json::Value> =
                        Vec::with_capacity(LOG_BATCH_MAX_ENTRIES);
                    let mut last_emit = std::time::Instant::now();
                    loop {
                        match stream.chunk().await {
                            Ok(Some(bytes)) => {
                                buffer.extend_from_slice(&bytes);
                                if buffer.len() > MAX_LINE_BUFFER && !buffer.contains(&b'\n') {
                                    buffer.clear();
                                }
                                if buffer.len() > MAX_TOTAL_BUFFER {
                                    buffer.clear();
                                }
                                let mut pos = 0usize;
                                while pos < buffer.len() {
                                    if let Some(newline_pos) =
                                        buffer[pos..].iter().position(|&b| b == b'\n')
                                    {
                                        let line_end = pos + newline_pos + 1;
                                        let line = &buffer[pos..line_end];
                                        if let Some(entry) = parse_line(line) {
                                            batch.push(entry);
                                            if batch.len() >= LOG_BATCH_MAX_ENTRIES {
                                                flush_batch(&app, &mut batch, &mut last_emit);
                                            }
                                        }
                                        pos = line_end;
                                    } else {
                                        break;
                                    }
                                }
                                if pos > 0 {
                                    buffer.copy_within(pos.., 0);
                                    buffer.truncate(buffer.len() - pos);
                                }
                            }
                            Ok(None) => break,
                            Err(e) => {
                                // Error::from 强制 without_url：错误文本不得携带请求 URL
                                emit_error(&app, &mut down, &Error::from(e).to_string());
                                break;
                            }
                        }
                        if !batch.is_empty() && last_emit.elapsed() >= LOG_BATCH_MAX_WAIT {
                            flush_batch(&app, &mut batch, &mut last_emit);
                        }
                    }
                    if !batch.is_empty() {
                        flush_batch(&app, &mut batch, &mut last_emit);
                    }
                }
                Ok(resp) => {
                    emit_error(
                        &app,
                        &mut down,
                        &format!("Controller returned {}", resp.status()),
                    );
                }
                Err(e) => {
                    emit_error(&app, &mut down, &Error::from(e).to_string());
                }
            }
            if session_up {
                backoff = RECONNECT_BACKOFF_INITIAL;
            } else {
                backoff = backoff.saturating_mul(2);
                if backoff > RECONNECT_BACKOFF_MAX {
                    backoff = RECONNECT_BACKOFF_MAX;
                }
            }
            tokio::time::sleep(backoff).await;
        }
    })
}

fn parse_line(line: &[u8]) -> Option<serde_json::Value> {
    if line.len() > MAX_LINE_BUFFER {
        return None;
    }
    let text = String::from_utf8_lossy(line).trim().to_string();
    if text.is_empty() || text.starts_with(':') {
        return None;
    }
    let json_str = text.strip_prefix("data:").map(str::trim).unwrap_or(&text);
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str) else {
        return None;
    };
    let level = v
        .get("type")
        .and_then(|t| t.as_str())
        .unwrap_or("info")
        .to_string();
    let mut message = v
        .get("payload")
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_string();
    if message.len() > MAX_LOG_MESSAGE_BYTES {
        let mut end = MAX_LOG_MESSAGE_BYTES;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message.truncate(end);
    }
    Some(serde_json::json!({ "level": level, "message": message }))
}

fn flush_batch(
    app: &AppHandle,
    batch: &mut Vec<serde_json::Value>,
    last_emit: &mut std::time::Instant,
) {
    if batch.is_empty() {
        return;
    }
    let entries = std::mem::take(batch);
    let _ = app.emit(EVENT_LOG_LINE, serde_json::json!({ "batch": entries }));
    *last_emit = std::time::Instant::now();
}

fn emit_error(app: &AppHandle, down: &mut bool, error: &str) {
    if !*down {
        *down = true;
        let _ = app.emit(EVENT_LOG_ERROR, serde_json::json!({ "error": error }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_line_rejects_oversized_records() {
        assert!(parse_line(&vec![b'x'; MAX_LINE_BUFFER + 1]).is_none());
    }

    #[test]
    fn parse_line_caps_messages_without_splitting_utf8() {
        let message = "界".repeat(MAX_LOG_MESSAGE_BYTES);
        let line = serde_json::to_vec(&serde_json::json!({
            "type": "info",
            "payload": message,
        }))
        .unwrap();

        let parsed = parse_line(&line).expect("valid log record");
        let message = parsed["message"].as_str().expect("message");
        assert!(message.len() <= MAX_LOG_MESSAGE_BYTES);
        assert!(message.is_char_boundary(message.len()));
        assert_eq!(message, "界".repeat(MAX_LOG_MESSAGE_BYTES / "界".len()));
    }
}
