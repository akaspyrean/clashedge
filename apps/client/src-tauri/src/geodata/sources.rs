use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct GeoSources {
    #[serde(default)]
    pub geoip: Vec<String>,

    #[serde(default)]
    pub geosite: Vec<String>,
}

impl GeoSources {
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

    pub fn geoip_primary(&self) -> Option<&str> {
        self.geoip.first().map(|s| s.as_str())
    }

    pub fn geosite_primary(&self) -> Option<&str> {
        self.geosite.first().map(|s| s.as_str())
    }
}

impl Default for GeoSources {
    fn default() -> Self {
        Self::new()
    }
}
