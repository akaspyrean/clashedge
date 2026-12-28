use std::sync::atomic::{AtomicU8, Ordering};
use tauri::{Emitter, Manager};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LinkHealth {
    /// 没有足够的探测历史，不能断言可用。
    #[default]
    Unknown,
    Healthy,
    Degraded,
}

impl LinkHealth {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Healthy => "healthy",
            Self::Degraded => "degraded",
        }
    }

    const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Healthy,
            2 => Self::Degraded,
            _ => Self::Unknown,
        }
    }

    const fn code(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Healthy => 1,
            Self::Degraded => 2,
        }
    }
}

#[derive(Default)]
pub struct LinkHealthCache(AtomicU8);

impl LinkHealthCache {
    pub fn get(&self) -> LinkHealth {
        LinkHealth::from_code(self.0.load(Ordering::Relaxed))
    }

    pub fn set(&self, health: LinkHealth) -> bool {
        self.0.swap(health.code(), Ordering::Relaxed) != health.code()
    }
}

pub fn set_for_app(app: &tauri::AppHandle, health: LinkHealth) {
    if app.state::<crate::AppState>().link_health.set(health) {
        #[cfg(desktop)]
        crate::core::runtime::schedule_tray_refresh(app);
        let _ = app.emit(
            "core-status-changed",
            serde_json::json!({ "link": health.as_str() }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_unknown_not_healthy() {
        let cache = LinkHealthCache::default();
        assert_eq!(cache.get(), LinkHealth::Unknown);
        assert_eq!(cache.get().as_str(), "unknown");
    }

    #[test]
    fn every_state_roundtrips_through_the_atomic() {
        let cache = LinkHealthCache::default();
        for health in [
            LinkHealth::Healthy,
            LinkHealth::Degraded,
            LinkHealth::Unknown,
        ] {
            assert!(cache.set(health));
            assert_eq!(cache.get(), health);
        }
        assert!(!cache.set(LinkHealth::Unknown));
    }
}
