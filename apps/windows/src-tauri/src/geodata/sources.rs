// src-tauri/src/geodata/sources.rs
//! GeoX/GeoIP/GeoSite URL configuration
//!
//! This module centralizes the URLs used for downloading GeoIP and GeoSite data files.
//! The default source is the built-in data repository (akaspyrean/external, the same
//! repo that ships the signed rules manifest); MetaCubeX release assets are kept only
//! as a last-resort fallback.

use serde::{Deserialize, Serialize};

/// Structure representing GeoIP/GeoSite download sources
///
/// Each variant contains a list of URLs from which the data file can be downloaded.
/// Multiple URLs are provided for fallback - if one source fails, the next is tried.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct GeoSources {
    /// GeoIP data file download URLs
    ///
    /// These URLs point to GeoIP.dat files compiled from IP-to-location mappings.
    /// The first URL is the primary source, subsequent ones are fallbacks.
    #[serde(default)]
    pub geoip: Vec<String>,

    /// GeoSite data file download URLs
    ///
    /// These URLs point to GeoSite.dat files containing domain-to-rule mappings.
    /// The first URL is the primary source, subsequent ones are fallbacks.
    #[serde(default)]
    pub geosite: Vec<String>,
}

impl GeoSources {
    /// Create a new GeoSources instance with default URLs
    ///
    /// akaspyrean/external 的 GeoIP/GeoSite/Country.mmdb 现在由签名规则清单
    /// （`releases/latest/download/rules-manifest.json`）统一分发：`update_rules`
    /// 会按清单逐文件校验 sha256 后增量下载 geodata，因此这里不再配置浮动的
    /// `main` 分支 raw URL（未签名、内容可变，会把已验签的文件覆盖回未验签状态）。
    /// 这些默认 URL 仅作为签名清单不可用时的兜底：MetaCubeX 官方 release 资产
    /// （固定 `latest` tag 路径）+ jsDelivr `@release` 镜像。
    /// 用户自定义 URL（advanced 设置）仍由 updater 排在最前。
    pub fn new() -> Self {
        Self {
            geoip: vec![
                "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/geoip.dat"
                    .to_string(),
                "https://cdn.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@release/geoip.dat"
                    .to_string(),
            ],
            geosite: vec![
                "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/geosite.dat"
                    .to_string(),
                "https://cdn.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@release/geosite.dat"
                    .to_string(),
            ],
        }
    }

    /// Get the primary URL for GeoIP download
    pub fn geoip_primary(&self) -> Option<&str> {
        self.geoip.first().map(|s| s.as_str())
    }

    /// Get the primary URL for GeoSite download
    pub fn geosite_primary(&self) -> Option<&str> {
        self.geosite.first().map(|s| s.as_str())
    }
}

/// `Default` 返回带真实默认 URL 的实例
/// （`new()` 与 `default()` 等价，二者都含真实 URL，供 updater 兜底使用）
impl Default for GeoSources {
    fn default() -> Self {
        Self::new()
    }
}
