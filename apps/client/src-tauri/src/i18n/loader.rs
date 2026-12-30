use once_cell::sync::Lazy;
use std::collections::HashMap;

const SUPPORTED_LOCALES: &[&str] = &["zh-CN", "en-US"];
const DEFAULT_LOCALE: &str = "zh-CN";

static RESOURCES: Lazy<HashMap<&'static str, HashMap<String, String>>> = Lazy::new(|| {
    let mut map: HashMap<&'static str, HashMap<String, String>> = HashMap::new();
    map.insert(
        "zh-CN",
        flatten_yaml(include_str!("../../resources/i18n/zh-CN.yaml")),
    );
    map.insert(
        "en-US",
        flatten_yaml(include_str!("../../resources/i18n/en-US.yaml")),
    );
    map
});

fn flatten_yaml(yaml: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    match serde_norway::from_str::<serde_norway::Value>(yaml) {
        Ok(value) => flatten_value(&value, "", &mut out),
        Err(err) => eprintln!("[i18n] failed to parse embedded yaml: {err}"),
    }
    out
}

fn flatten_value(value: &serde_norway::Value, prefix: &str, out: &mut HashMap<String, String>) {
    match value {
        serde_norway::Value::Mapping(map) => {
            for (k, v) in map {
                let key = k.as_str().unwrap_or_default();
                let joined = if prefix.is_empty() {
                    key.to_string()
                } else {
                    format!("{}.{}", prefix, key)
                };
                flatten_value(v, &joined, out);
            }
        }
        serde_norway::Value::String(s) => {
            out.insert(prefix.to_string(), s.clone());
        }
        serde_norway::Value::Number(n) => {
            out.insert(prefix.to_string(), n.to_string());
        }
        serde_norway::Value::Bool(b) => {
            out.insert(prefix.to_string(), b.to_string());
        }
        _ => {}
    }
}

fn interpolate(template: &str, args: Option<&HashMap<String, String>>) -> String {
    let Some(args) = args else {
        return template.to_string();
    };
    let mut result = template.to_string();
    for (k, v) in args {
        result = result.replace(&format!("{{{}}}", k), v);
    }
    result
}

pub struct I18n {
    locale: String,
}

impl I18n {
    pub fn new(locale: &str) -> Self {
        let locale = if SUPPORTED_LOCALES.contains(&locale) {
            locale
        } else {
            DEFAULT_LOCALE
        };
        Self {
            locale: locale.to_string(),
        }
    }

    pub fn t(&self, key: &str) -> String {
        format_message(&self.locale, key, None)
    }
}

pub fn format_message(locale: &str, key: &str, args: Option<&HashMap<String, String>>) -> String {
    let table = RESOURCES
        .get(locale)
        .or_else(|| RESOURCES.get(DEFAULT_LOCALE));

    match table.and_then(|t| t.get(key)) {
        Some(v) => interpolate(v, args),
        None => key.to_string(),
    }
}

pub fn messages_for_locale(locale: &str) -> HashMap<String, String> {
    RESOURCES
        .get(locale)
        .or_else(|| RESOURCES.get(DEFAULT_LOCALE))
        .cloned()
        .unwrap_or_default()
}

pub fn supported_locales() -> &'static [&'static str] {
    SUPPORTED_LOCALES
}

pub fn default_locale() -> &'static str {
    DEFAULT_LOCALE
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 内嵌 YAML 必须能解析且非空：同层重复键会让 serde_norway 报错，
    #[test]
    fn embedded_yaml_parses_and_non_empty() {
        for (locale, yaml) in [
            ("zh-CN", include_str!("../../resources/i18n/zh-CN.yaml")),
            ("en-US", include_str!("../../resources/i18n/en-US.yaml")),
        ] {
            serde_norway::from_str::<serde_norway::Value>(yaml)
                .unwrap_or_else(|e| panic!("{locale} yaml invalid: {e}"));
            let table = flatten_yaml(yaml);
            assert!(
                table.len() > 100,
                "{locale} message table suspiciously small: {}",
                table.len()
            );
            for key in [
                "general.fpm_off",
                "general.gdm_manual",
                "general.gdm_use-external",
                "general.auto_update_subscription_hint",
                "general.kill_switch",
                "general.kill_switch_disable_confirm",
                "tun.auto_route_hint",
            ] {
                assert!(table.contains_key(key), "{locale} missing key {key}");
            }
        }
    }
}
