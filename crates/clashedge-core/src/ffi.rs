// clashedge-core/src/ffi.rs - C FFI 接口，供 Android Kotlin/JNI 调用。
// 仅暴露纯函数：
// - validate_node_server（SSRF 预检）
// - validate_node_protocol（协议字段校验）
// - parse_subscription（完整订阅解析：URI list / Base64 / YAML → 归一化节点）
// Android 侧通过 System.loadLibrary("clashedge_core") 加载。

use std::ffi::{CStr, CString};
use std::os::raw::c_char;

use crate::normalize::finalize as normalize_finalize;
use crate::normalize::MAX_NODE_COUNT;
use crate::subscription_payload::parse_payload;
use crate::validate::RESERVED_NODE_NAMES;
use crate::validate::{validate_node_protocol, validate_node_server};
use serde_norway::Value;

/// C ABI：校验节点服务器地址（SSRF 预检）。
/// 返回 null 表示通过，否则返回错误消息字符串（调用方需释放）。
/// # Safety
/// `server` 必须是有效的以 null 结尾的 C 字符串。
#[no_mangle]
pub unsafe extern "C" fn clashedge_validate_node_server(server: *const c_char) -> *mut c_char {
    let server_str = unsafe { CStr::from_ptr(server) }.to_string_lossy();
    match validate_node_server(&server_str) {
        Ok(()) => std::ptr::null_mut(),
        Err(e) => {
            let msg = CString::new(e.to_string()).unwrap_or_default();
            msg.into_raw()
        }
    }
}

/// C ABI：校验单个代理节点的协议字段。
/// `yaml` 是单个节点的 YAML 表示（非整个订阅文档）。
/// 返回 null 表示通过，否则返回错误消息字符串。
/// # Safety
/// `yaml` 必须是有效的以 null 结尾的 C 字符串。
#[no_mangle]
pub unsafe extern "C" fn clashedge_validate_node_protocol(
    yaml: *const c_char,
    index: usize,
) -> *mut c_char {
    let yaml_str = unsafe { CStr::from_ptr(yaml) }.to_string_lossy();
    let node: Value = match serde_norway::from_str(&yaml_str) {
        Ok(v) => v,
        Err(e) => {
            let msg = CString::new(format!("YAML parse error: {}", e)).unwrap_or_default();
            return msg.into_raw();
        }
    };
    match validate_node_protocol(&node, index) {
        Ok(()) => std::ptr::null_mut(),
        Err(e) => {
            let msg = CString::new(e.to_string()).unwrap_or_default();
            msg.into_raw()
        }
    }
}

/// C ABI：完整订阅解析管线（URI list / Base64 / YAML → 归一化节点）。
/// 返回 JSON 字符串：{"nodes": [...], "warnings": [...], "error": null} 或错误时 {"error": "..."}。
/// # Safety
/// `payload` 必须是有效的以 null 结尾的 C 字符串。
#[no_mangle]
pub unsafe extern "C" fn clashedge_parse_subscription(payload: *const c_char) -> *mut c_char {
    let payload_str = unsafe { CStr::from_ptr(payload) }.to_string_lossy();

    // 1. 统一入口：URI list / Base64 / Clash YAML（含资源上限），禁止平台层重复解码。
    let parsed = match parse_payload(&payload_str) {
        Ok(p) => p,
        Err(e) => {
            let result = serde_json::json!({ "error": e.to_string() });
            return CString::new(result.to_string())
                .unwrap_or_default()
                .into_raw();
        }
    };

    // 2. 归一化（上限、去重、保留名冲突重命名）
    let normalized = match normalize_finalize(
        parsed.proxies,
        parsed.warnings,
        RESERVED_NODE_NAMES,
        MAX_NODE_COUNT,
    ) {
        Ok(n) => n,
        Err(e) => {
            let msg = CString::new(format!("{}", e)).unwrap_or_default();
            return msg.into_raw();
        }
    };

    // 3. 序列化为 JSON 返回
    let result = serde_json::json!({
        "nodes": normalized.proxies,
        "warnings": normalized.warnings,
        "error": serde_json::Value::Null
    });
    let json = match serde_json::to_string(&result) {
        Ok(s) => s,
        Err(e) => {
            return CString::new(format!("JSON serialize error: {}", e))
                .unwrap_or_default()
                .into_raw()
        }
    };
    CString::new(json).unwrap_or_default().into_raw()
}

/// C ABI：释放由本库分配的字符串。
/// # Safety
/// `s` 必须是之前由本库返回的指针。
#[no_mangle]
pub unsafe extern "C" fn clashedge_free_string(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn validate_node_server_ffi_accepts_public_ip() {
        let ip = std::ffi::CString::new("1.1.1.1").unwrap();
        let result = unsafe { clashedge_validate_node_server(ip.as_ptr()) };
        assert!(result.is_null(), "public IP must pass");
    }

    #[test]
    fn validate_node_server_ffi_rejects_private_ip() {
        let ip = std::ffi::CString::new("127.0.0.1").unwrap();
        let result = unsafe { clashedge_validate_node_server(ip.as_ptr()) };
        assert!(!result.is_null(), "private IP must be rejected");
        let msg = unsafe { CStr::from_ptr(result) }.to_string_lossy();
        assert!(msg.contains("not a globally routable"), "{}", msg);
        unsafe { clashedge_free_string(result) };
    }

    #[test]
    fn validate_node_server_ffi_rejects_localhost() {
        let host = std::ffi::CString::new("localhost").unwrap();
        let result = unsafe { clashedge_validate_node_server(host.as_ptr()) };
        assert!(!result.is_null());
        unsafe { clashedge_free_string(result) };
    }

    #[test]
    fn validate_node_protocol_ffi_accepts_valid_node() {
        let yaml = std::ffi::CString::new(
            "name: test\ntype: ss\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
        )
        .unwrap();
        let result = unsafe { clashedge_validate_node_protocol(yaml.as_ptr(), 1) };
        assert!(result.is_null(), "valid node must pass");
    }

    #[test]
    fn validate_node_protocol_ffi_rejects_missing_name() {
        let yaml = std::ffi::CString::new(
            "type: ss\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
        )
        .unwrap();
        let result = unsafe { clashedge_validate_node_protocol(yaml.as_ptr(), 1) };
        assert!(!result.is_null(), "missing name must be rejected");
        unsafe { clashedge_free_string(result) };
    }

    #[test]
    fn parse_subscription_ffi_accepts_ss_uri() {
        let uri = std::ffi::CString::new("ss://YWVzLTI1Ni1nY206cA==@1.1.1.1:8388#node1\n").unwrap();
        let result = unsafe { clashedge_parse_subscription(uri.as_ptr()) };
        assert!(!result.is_null(), "must return JSON pointer");
        let json = unsafe { CStr::from_ptr(result) }.to_string_lossy();
        assert!(json.contains("nodes"), "json: {}", json);
        assert!(json.contains("node1"), "json: {}", json);
        unsafe { clashedge_free_string(result) };
    }

    #[test]
    fn parse_subscription_ffi_accepts_multiple_uris() {
        let uris = std::ffi::CString::new("ss://YWVzLTI1Ni1nY206cA==@1.1.1.1:8388#a\nvmess://eyJhZGQiOiIxLjEuMS4xIiwicG9ydCI6IjgzODgiLCJpZCI6InUiLCJhaWQiOiIwIiwic2N5IjoiYXV0byJ9#b\n").unwrap();
        let result = unsafe { clashedge_parse_subscription(uris.as_ptr()) };
        assert!(!result.is_null());
        let json = unsafe { CStr::from_ptr(result) }.to_string_lossy();
        assert!(json.contains("a"), "json: {}", json);
        assert!(json.contains("b"), "json: {}", json);
        unsafe { clashedge_free_string(result) };
    }

    #[test]
    fn parse_subscription_ffi_accepts_clash_yaml() {
        let yaml = std::ffi::CString::new(
            "proxies:\n  - name: yaml-node\n    type: ss\n    server: 1.1.1.1\n    port: 8388\n    cipher: aes-128-gcm\n    password: p\n",
        )
        .unwrap();
        let result = unsafe { clashedge_parse_subscription(yaml.as_ptr()) };
        assert!(!result.is_null(), "must return JSON pointer");
        let json = unsafe { CStr::from_ptr(result) }.to_string_lossy();
        assert!(json.contains("yaml-node"), "json: {}", json);
        assert!(
            !json.contains("\"error\":\"") || json.contains("\"error\": null"),
            "json: {}",
            json
        );
        unsafe { clashedge_free_string(result) };
    }

    #[test]
    fn parse_subscription_ffi_returns_error_on_invalid() {
        let bad = std::ffi::CString::new("not a valid subscription\n").unwrap();
        let result = unsafe { clashedge_parse_subscription(bad.as_ptr()) };
        assert!(!result.is_null());
        let json = unsafe { CStr::from_ptr(result) }.to_string_lossy();
        assert!(json.contains("error"), "json: {}", json);
        unsafe { clashedge_free_string(result) };
    }
}
