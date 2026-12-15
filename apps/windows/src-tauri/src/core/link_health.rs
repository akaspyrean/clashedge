// src-tauri/src/core/link_health.rs
//! 代理链路健康缓存（供 UI 显示"进程在跑但链路不可用"）。
//!
//! 节点池巡检每 120s 已经读取一次 mihomo `/proxies` 并判定节点池是否失活；
//! 本模块只缓存该结论，让 `get_status` 无需额外请求即可区分：
//! - `Unknown`：尚无足够探测历史（新订阅 / 刚启动），不得显示为健康；
//! - `Healthy`：有证据且未判定为失活；
//! - `Degraded`：节点池整体失活或当前选路全部失效（已有自愈在跟进）。
//!
//! 锁自由（AtomicU8）：巡检写入、状态轮询读取，二者都不得阻塞。

use std::sync::atomic::{AtomicU8, Ordering};

/// 代理链路的最近一次可观测状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LinkHealth {
    /// 没有足够的探测历史，不能断言可用。
    #[default]
    Unknown,
    /// 有探测证据且未发现整体失活。
    Healthy,
    /// 节点池整体失活或当前选路全部失效。
    Degraded,
}

impl LinkHealth {
    /// 稳定的前端契约字符串（`CoreStatus.link`）。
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

/// 进程内共享的链路健康缓存。
#[derive(Default)]
pub struct LinkHealthCache(AtomicU8);

impl LinkHealthCache {
    pub fn get(&self) -> LinkHealth {
        LinkHealth::from_code(self.0.load(Ordering::Relaxed))
    }

    pub fn set(&self, health: LinkHealth) {
        self.0.store(health.code(), Ordering::Relaxed);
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
            cache.set(health);
            assert_eq!(cache.get(), health);
        }
    }
}
