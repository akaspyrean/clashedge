//! T05.4 capability interfaces.
//!
//! Eight traits express what the application layer needs from a platform.
//! Implementations live in platform adapters (Windows: Tauri/WinRT; Android:
//! JNI/Compose). Async signatures are `#[async_trait]` and every trait
//! requires `Send + Sync`, so implementations are safe to share across the
//! runtime's threads.
//!
//! Capability availability types come from `clashedge-contracts` — this crate
//! never redefines them. `UnsupportedPlatform` implements every trait with
//! `ErrorCategory::PlatformUnsupported` (code `platform.unsupported_capability`)
//! — the reference for platforms that genuinely cannot offer a capability,
//! proving no fake success is required.

use std::path::PathBuf;

use async_trait::async_trait;
use clashedge_contracts::error::ApplicationError;
use clashedge_contracts::{
    ApplicationConfig, ApplicationEvent, MihomoState, NetworkAccessState, NetworkChannel,
    OperationResult,
};

/// 应用配置读写（config.yaml 层；T06.2 将默认值/校验/迁移迁入此层的实现）。
#[async_trait]
pub trait ConfigurationStore: Send + Sync {
    async fn load(&self) -> OperationResult<ApplicationConfig>;
    async fn store(&self, config: &ApplicationConfig) -> OperationResult<()>;
    async fn validate(&self, config: &ApplicationConfig) -> OperationResult<()>;
}

/// Profile（分组/订阅文件）读写与激活。
#[async_trait]
pub trait ProfileStore: Send + Sync {
    async fn list(&self) -> OperationResult<Vec<String>>;
    async fn read(&self, name: &str) -> OperationResult<String>;
    async fn write(&self, name: &str, content: &str) -> OperationResult<()>;
    async fn activate(&self, name: &str) -> OperationResult<()>;
    async fn delete(&self, name: &str) -> OperationResult<()>;
}

/// Mihomo 生命周期（start/stop/restart/status）。
#[async_trait]
pub trait MihomoRuntime: Send + Sync {
    async fn start(&self) -> OperationResult<()>;
    async fn stop(&self) -> OperationResult<()>;
    async fn restart(&self) -> OperationResult<()>;
    async fn status(&self) -> OperationResult<MihomoState>;
}

/// 平台网络接入：系统代理 / TUN / VPN 三个独立通道。
#[async_trait]
pub trait NetworkAccess: Send + Sync {
    async fn enable(&self, channel: NetworkChannel) -> OperationResult<()>;
    async fn disable(&self, channel: NetworkChannel) -> OperationResult<()>;
    async fn state(&self) -> OperationResult<NetworkAccessState>;
}

/// 底层事件发布（仅低频 [`ApplicationEvent`]；日志/流量等高频数据必须使用
/// 独立的有界通道，见 `clashedge_contracts::HighFrequencyChannel`）。
pub trait ApplicationEventSink: Send + Sync {
    fn emit(&self, event: ApplicationEvent);
}

/// 网络变化监听（Wi-Fi↔蜂窝切换、系统代理被外部程序修改等）。
#[async_trait]
pub trait NetworkChangeMonitor: Send + Sync {
    async fn current_reachability(&self) -> OperationResult<bool>;
}

/// 平台通知（Toast / 通知中心）。
#[async_trait]
pub trait NotificationService: Send + Sync {
    async fn notify(&self, title: &str, body: &str) -> OperationResult<()>;
}

/// 平台路径（Data / Logs / Config）。同步方法，但结果仍是
/// [`OperationResult`]：不支持的平台上返回 UnsupportedCapability，
/// 绝不编造路径。
pub trait PlatformPaths: Send + Sync {
    fn data_dir(&self) -> OperationResult<PathBuf>;
    fn logs_dir(&self) -> OperationResult<PathBuf>;
    fn config_dir(&self) -> OperationResult<PathBuf>;
}

/// 不支持任何平台能力的引用实现：每项均返回
/// `platform.unsupported_capability`，从不伪造成功。
pub struct UnsupportedPlatform;

impl Default for UnsupportedPlatform {
    fn default() -> Self {
        Self
    }
}

impl UnsupportedPlatform {
    pub fn new() -> Self {
        Self
    }
}

fn unsupported(capability: &str) -> ApplicationError {
    ApplicationError::unsupported_capability(capability)
}

#[async_trait]
impl ConfigurationStore for UnsupportedPlatform {
    async fn load(&self) -> OperationResult<ApplicationConfig> {
        OperationResult::err(unsupported("configuration_store"))
    }
    async fn store(&self, _config: &ApplicationConfig) -> OperationResult<()> {
        OperationResult::err(unsupported("configuration_store"))
    }
    async fn validate(&self, _config: &ApplicationConfig) -> OperationResult<()> {
        OperationResult::err(unsupported("configuration_store"))
    }
}

#[async_trait]
impl ProfileStore for UnsupportedPlatform {
    async fn list(&self) -> OperationResult<Vec<String>> {
        OperationResult::err(unsupported("profile_store"))
    }
    async fn read(&self, _name: &str) -> OperationResult<String> {
        OperationResult::err(unsupported("profile_store"))
    }
    async fn write(&self, _name: &str, _content: &str) -> OperationResult<()> {
        OperationResult::err(unsupported("profile_store"))
    }
    async fn activate(&self, _name: &str) -> OperationResult<()> {
        OperationResult::err(unsupported("profile_store"))
    }
    async fn delete(&self, _name: &str) -> OperationResult<()> {
        OperationResult::err(unsupported("profile_store"))
    }
}

#[async_trait]
impl MihomoRuntime for UnsupportedPlatform {
    async fn start(&self) -> OperationResult<()> {
        OperationResult::err(unsupported("mihomo_runtime"))
    }
    async fn stop(&self) -> OperationResult<()> {
        OperationResult::err(unsupported("mihomo_runtime"))
    }
    async fn restart(&self) -> OperationResult<()> {
        OperationResult::err(unsupported("mihomo_runtime"))
    }
    async fn status(&self) -> OperationResult<MihomoState> {
        OperationResult::err(unsupported("mihomo_runtime"))
    }
}

#[async_trait]
impl NetworkAccess for UnsupportedPlatform {
    async fn enable(&self, _channel: NetworkChannel) -> OperationResult<()> {
        OperationResult::err(unsupported("network_access"))
    }
    async fn disable(&self, _channel: NetworkChannel) -> OperationResult<()> {
        OperationResult::err(unsupported("network_access"))
    }
    async fn state(&self) -> OperationResult<NetworkAccessState> {
        OperationResult::err(unsupported("network_access"))
    }
}

impl ApplicationEventSink for UnsupportedPlatform {
    fn emit(&self, _event: ApplicationEvent) {
        // 无事件可发的平台：静默忽略（等价于“无订阅者”），不产生副作用。
    }
}

#[async_trait]
impl NetworkChangeMonitor for UnsupportedPlatform {
    async fn current_reachability(&self) -> OperationResult<bool> {
        OperationResult::err(unsupported("network_change_monitor"))
    }
}

#[async_trait]
impl NotificationService for UnsupportedPlatform {
    async fn notify(&self, _title: &str, _body: &str) -> OperationResult<()> {
        OperationResult::err(unsupported("notification_service"))
    }
}

impl PlatformPaths for UnsupportedPlatform {
    fn data_dir(&self) -> OperationResult<PathBuf> {
        OperationResult::err(unsupported("platform_paths"))
    }
    fn logs_dir(&self) -> OperationResult<PathBuf> {
        OperationResult::err(unsupported("platform_paths"))
    }
    fn config_dir(&self) -> OperationResult<PathBuf> {
        OperationResult::err(unsupported("platform_paths"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clashedge_contracts::error::ErrorCategory;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

    /// std-only block_on（无 executor 依赖）：用于在测试中驱动 async trait 方法。
    fn block_on<F: std::future::Future>(fut: F) -> F::Output {
        fn noop_raw_waker() -> RawWaker {
            fn noop(_: *const ()) {}
            fn clone(p: *const ()) -> RawWaker {
                RawWaker::new(p, &VTABLE)
            }
            static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
            RawWaker::new(std::ptr::null(), &VTABLE)
        }
        let waker = unsafe { Waker::from_raw(noop_raw_waker()) };
        let mut cx = Context::from_waker(&waker);
        let mut fut = Box::pin(fut);
        #[allow(clippy::never_loop)]
        loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(v) => return v,
                // 本测试的未来都不会真正 pending（UnsupportedPlatform 立即返回）。
                Poll::Pending => panic!("test future unexpectedly pending"),
            }
        }
    }

    fn assert_unsupported<T>(result: &OperationResult<T>, capability: &str) {
        match result {
            OperationResult::Ok(_) => panic!("fake success is forbidden for {capability}"),
            OperationResult::Err(e) => {
                assert_eq!(e.category, ErrorCategory::PlatformUnsupported);
                assert_eq!(e.code, "platform.unsupported_capability");
                assert_eq!(
                    e.details.get("capability").map(String::as_str),
                    Some(capability)
                );
            }
        }
    }

    /// 每个能力接口在 UnsupportedPlatform 上都返回明确的
    /// UnsupportedCapability，绝不返回伪造的成功。
    #[test]
    fn unsupported_platform_never_fakes_success() {
        let p = UnsupportedPlatform::new();
        let p: &dyn ConfigurationStore = &p;
        assert_unsupported(&block_on(p.load()), "configuration_store");

        let p = UnsupportedPlatform::new();
        let p: &dyn ProfileStore = &p;
        assert_unsupported(&block_on(p.list()), "profile_store");

        let p = UnsupportedPlatform::new();
        let p: &dyn MihomoRuntime = &p;
        assert_unsupported(&block_on(p.status()), "mihomo_runtime");

        let p = UnsupportedPlatform::new();
        let p: &dyn NetworkAccess = &p;
        assert_unsupported(&block_on(p.enable(NetworkChannel::Vpn)), "network_access");

        let p = UnsupportedPlatform::new();
        let p: &dyn NetworkChangeMonitor = &p;
        assert_unsupported(
            &block_on(p.current_reachability()),
            "network_change_monitor",
        );

        let p = UnsupportedPlatform::new();
        let p: &dyn NotificationService = &p;
        assert_unsupported(&block_on(p.notify("t", "b")), "notification_service");

        let p = UnsupportedPlatform::new();
        let p: &dyn PlatformPaths = &p;
        assert_unsupported(&p.data_dir(), "platform_paths");

        // 事件发射是无副作用的 no-op（无订阅者语义），而非错误。
        let p = UnsupportedPlatform::new();
        let p: &dyn ApplicationEventSink = &p;
        p.emit(clashedge_contracts::ApplicationEvent::ConfigurationChanged { revision: 1 });
    }
}
