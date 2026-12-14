//! Android FFI bridge over the shared ClashEdge business core.
//!
//! The Android shell owns the UI and the VPN service, but *not* the business
//! rules: subscription decoding and runtime-config synthesis are the same
//! functions the Windows shell uses (`clashedge_core::subscription_payload` and
//! `clashedge_application::config::build_runtime_config`). Keeping them here
//! means the Kotlin layer only marshals strings and can never drift from the
//! desktop implementation.
//!
//! Two layers live in this crate:
//!
//! * pure `*_json` helpers — testable on any host with `cargo test`;
//! * JNI entry points (Android only) named
//!   `Java_com_clashedge_android_core_NativeCore_*`, loaded by Kotlin via
//!   `System.loadLibrary("clashedge_ffi")`.
//!
//! The returned strings are JSON envelopes so one malformed input can never
//! poison the process or be silently swallowed:
//!
//! * parse: `{"node_count": N, "warnings": [...], "error": null|"..."}`
//! * config: `{"config": "...|null", "nodes": N, "warnings": [...], "error": ...}`

use clashedge_application::config::build_runtime_config;
use clashedge_contracts::configuration::ApplicationConfig;
use clashedge_core::subscription_payload::parse_payload;
use clashedge_core::validate::{validate_node_protocol, validate_node_server};
use serde_json::json;
use serde_norway::{Mapping, Value};

/// `System.loadLibrary` name must stay in sync with the Kotlin bridge.
pub const LIBRARY_NAME: &str = "clashedge_ffi";

/// Parse a subscription body and return the node/warning envelope.
pub fn parse_subscription_json(payload: &str) -> String {
    match parse_payload(payload) {
        Ok(normalized) => json!({
            // Kotlin only needs the count + warnings; shipping the full proxy
            // mappings across JNI would copy up to 10 MB of YAML-derived JSON
            // into the JVM heap for no benefit (the raw payload is persisted
            // and mihomo reports the live group tree after start).
            "node_count": normalized.proxies.len(),
            "warnings": normalized.warnings,
            "error": serde_json::Value::Null,
        })
        .to_string(),
        Err(error) => json!({
            "node_count": 0,
            "warnings": [],
            "error": error.to_string(),
        })
        .to_string(),
    }
}

/// Build the Mihomo runtime config for Android from the app mode + profile payload.
pub fn build_runtime_config_json(mode: &str, profile_payload: &str) -> String {
    let normalized = match parse_payload(profile_payload) {
        Ok(normalized) => normalized,
        Err(error) => {
            return json!({
                "config": serde_json::Value::Null,
                "nodes": 0,
                "warnings": [],
                "error": error.to_string(),
            })
            .to_string()
        }
    };

    let profile_yaml = match profile_yaml(&normalized.proxies) {
        Ok(yaml) => yaml,
        Err(error) => {
            return json!({
                "config": serde_json::Value::Null,
                "nodes": normalized.proxies.len(),
                "warnings": normalized.warnings,
                "error": error,
            })
            .to_string()
        }
    };

    let app = android_application_config(mode);
    let mut runtime = match build_runtime_config(&app, Some(&profile_yaml), "") {
        Ok(runtime) => runtime,
        Err(error) => {
            return json!({
                "config": serde_json::Value::Null,
                "nodes": normalized.proxies.len(),
                "warnings": normalized.warnings,
                "error": error.to_string(),
            })
            .to_string()
        }
    };
    strip_desktop_controller_keys(&mut runtime);

    match serde_norway::to_string(&runtime) {
        Ok(config) => json!({
            "config": config,
            "nodes": normalized.proxies.len(),
            "warnings": normalized.warnings,
            "error": serde_json::Value::Null,
        })
        .to_string(),
        Err(error) => json!({
            "config": serde_json::Value::Null,
            "nodes": normalized.proxies.len(),
            "warnings": normalized.warnings,
            "error": format!("serialize runtime config: {error}"),
        })
        .to_string(),
    }
}

/// Validate a node server address (SSRF pre-check used by import UI helpers).
pub fn validate_node_server_text(server: &str) -> Result<(), String> {
    validate_node_server(server).map_err(|error| error.to_string())
}

/// Validate one proxy node's protocol fields (YAML mapping text).
pub fn validate_node_protocol_text(yaml: &str, index: usize) -> Result<(), String> {
    let value: Value =
        serde_norway::from_str(yaml).map_err(|error| format!("YAML parse error: {error}"))?;
    validate_node_protocol(&value, index).map_err(|error| error.to_string())
}

/// Android defaults layered on the shared `ApplicationConfig` baseline.
///
/// Everything that is product policy (proxy groups, rules, DNS shape, TUN
/// semantics) comes from the shared defaults; this function only encodes the
/// facts that are genuinely Android-specific:
///
/// * VpnService supplies the TUN fd, so `auto-route` / `auto-detect-interface`
///   must stay off and the stack is `gvisor`;
/// * mihomo is driven through the gomobile bindings, not a REST controller;
/// * the app has no settings UI for ports yet, so the fixed MVP values apply.
fn android_application_config(mode: &str) -> ApplicationConfig {
    let mut app = ApplicationConfig::default();
    app.general.proxy_mode = match mode.trim().to_ascii_lowercase().as_str() {
        "global" => "global".to_string(),
        "direct" => "direct".to_string(),
        _ => "rule".to_string(),
    };
    app.general.log_level = "info".to_string();
    app.general.mixed_port = 7890;
    app.general.allow_lan = false;
    app.general.find_process_mode = "off".to_string();

    app.tun.enable = true;
    app.tun.stack = "gvisor".to_string();
    app.tun.auto_route = false;
    app.tun.auto_detect_interface = false;
    app.tun.strict_route = false;

    app.dns.listen = "127.0.0.1:1053".to_string();

    // No REST controller on Android: the shell calls the gomobile API directly.
    app.proxy.external_controller = String::new();
    app.proxy.secret = String::new();
    app
}

/// Wrap the normalized proxies as the profile YAML `build_runtime_config` takes.
fn profile_yaml(proxies: &[Value]) -> Result<String, String> {
    let mut map = Mapping::new();
    map.insert(
        Value::String("proxies".to_string()),
        Value::Sequence(proxies.to_vec()),
    );
    serde_norway::to_string(&Value::Mapping(map))
        .map_err(|error| format!("serialize profile nodes: {error}"))
}

/// Desktop-only keys must not reach the Android runtime config.
fn strip_desktop_controller_keys(runtime: &mut Value) {
    let Some(map) = runtime.as_mapping_mut() else {
        return;
    };
    for key in ["external-controller", "external-controller-pipe", "secret"] {
        map.remove(Value::String(key.to_string()));
    }
}

#[cfg(target_os = "android")]
mod jni_bridge {
    use jni::objects::{JObject, JString};
    use jni::sys::jstring;
    use jni::JNIEnv;

    fn new_string(env: &mut JNIEnv<'_>, text: String) -> jstring {
        match env.new_string(text) {
            Ok(value) => value.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    }

    fn read_string(env: &mut JNIEnv<'_>, value: &JString<'_>) -> Option<String> {
        env.get_string(value).ok().map(String::from)
    }

    #[no_mangle]
    pub extern "system" fn Java_com_clashedge_android_core_NativeCore_parseSubscription<'local>(
        mut env: JNIEnv<'local>,
        _this: JObject<'local>,
        payload: JString<'local>,
    ) -> jstring {
        let Some(input) = read_string(&mut env, &payload) else {
            return std::ptr::null_mut();
        };
        new_string(&mut env, crate::parse_subscription_json(&input))
    }

    #[no_mangle]
    pub extern "system" fn Java_com_clashedge_android_core_NativeCore_buildRuntimeConfig<'local>(
        mut env: JNIEnv<'local>,
        _this: JObject<'local>,
        mode: JString<'local>,
        payload: JString<'local>,
    ) -> jstring {
        let (Some(mode), Some(payload)) = (
            read_string(&mut env, &mode),
            read_string(&mut env, &payload),
        ) else {
            return std::ptr::null_mut();
        };
        new_string(&mut env, crate::build_runtime_config_json(&mode, &payload))
    }

    #[no_mangle]
    pub extern "system" fn Java_com_clashedge_android_core_NativeCore_validateNodeServer<'local>(
        mut env: JNIEnv<'local>,
        _this: JObject<'local>,
        server: JString<'local>,
    ) -> jstring {
        let Some(server) = read_string(&mut env, &server) else {
            return std::ptr::null_mut();
        };
        match crate::validate_node_server_text(&server) {
            Ok(()) => std::ptr::null_mut(),
            Err(message) => new_string(&mut env, message),
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_com_clashedge_android_core_NativeCore_validateNodeProtocol<
        'local,
    >(
        mut env: JNIEnv<'local>,
        _this: JObject<'local>,
        yaml: JString<'local>,
        index: i32,
    ) -> jstring {
        let Some(yaml) = read_string(&mut env, &yaml) else {
            return std::ptr::null_mut();
        };
        let index = usize::try_from(index).unwrap_or(0);
        match crate::validate_node_protocol_text(&yaml, index) {
            Ok(()) => std::ptr::null_mut(),
            Err(message) => new_string(&mut env, message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(text: &str) -> serde_json::Value {
        serde_json::from_str(text).expect("JSON envelope")
    }

    const SS_YAML: &str = "proxies:\n  - { name: Node A, type: ss, server: 1.1.1.1, port: 8388, cipher: aes-128-gcm, password: p }\n";

    #[test]
    fn parse_envelope_reports_nodes() {
        let parsed = envelope(&parse_subscription_json(SS_YAML));
        assert!(parsed["error"].is_null());
        assert_eq!(parsed["node_count"], 1);
        assert!(parsed.get("nodes").is_none());
    }

    #[test]
    fn parse_envelope_reports_errors() {
        let parsed = envelope(&parse_subscription_json("definitely not a subscription"));
        assert!(parsed["error"].is_string());
    }

    #[test]
    fn runtime_config_uses_android_tun_and_shared_groups() {
        let parsed = envelope(&build_runtime_config_json("global", SS_YAML));
        assert!(parsed["error"].is_null(), "{parsed}");
        let config = parsed["config"].as_str().unwrap();
        let value: Value = serde_norway::from_str(config).unwrap();
        let map = value.as_mapping().unwrap();

        assert_eq!(map.get("mode").and_then(Value::as_str), Some("global"));
        assert_eq!(
            map.get("tun")
                .and_then(|tun| tun.get("stack"))
                .and_then(Value::as_str),
            Some("gvisor")
        );
        assert_eq!(
            map.get("tun")
                .and_then(|tun| tun.get("enable"))
                .and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            map.get("proxies")
                .and_then(Value::as_sequence)
                .map(Vec::len),
            Some(1)
        );
        // Shared product groups are present; no desktop controller leaks.
        let groups = map
            .get("proxy-groups")
            .and_then(Value::as_sequence)
            .unwrap();
        assert!(groups
            .iter()
            .any(|group| group.get("name").and_then(Value::as_str) == Some("自动优选")));
        assert!(map.get("external-controller").is_none());
        assert!(map.get("secret").is_none());
    }

    #[test]
    fn runtime_config_rejects_invalid_mode_by_falling_back_to_rule() {
        let parsed = envelope(&build_runtime_config_json("bogus", SS_YAML));
        let config = parsed["config"].as_str().unwrap();
        let value: Value = serde_norway::from_str(config).unwrap();
        assert_eq!(value.get("mode").and_then(Value::as_str), Some("rule"));
    }

    #[test]
    fn validate_node_server_text_rejects_loopback() {
        assert!(validate_node_server_text("127.0.0.1").is_err());
        assert!(validate_node_server_text("1.1.1.1").is_ok());
    }
}
