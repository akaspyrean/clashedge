//! # clashedge-contracts
//!
//! Platform-independent contracts shared by every ClashEdge shell (T05).
//!
//! This crate defines the vocabulary the application layer, the platform
//! adapters and the TypeScript bridge all speak:
//!
//! - [`state`] — `ApplicationState` (with a monotonic revision), the
//!   `MihomoState` lifecycle, and per-channel `NetworkAccessState`
//!   (system proxy / TUN / VPN are modeled separately; there is no single
//!   `connected: bool`).
//! - [`capability`] — `ApplicationCapabilities` (what the app offers) and
//!   `PlatformCapabilities` (what the platform actually supports).
//! - [`command`] — `ApplicationCommand`, the canonical command set plus the
//!   mapped legacy commands. No independent Mihomo core update command exists
//!   (T01 invariant, guarded by a test).
//! - [`event`] — `ApplicationEvent`, the low-frequency state events.
//!   High-frequency data (logs, traffic samples) intentionally does NOT travel
//!   through these events; it uses separate bounded channels.
//! - [`error`] — structured `ApplicationError` (code / category / messageKey /
//!   recoverable / retryable / sanitized details) and `OperationResult`.
//! - [`configuration`] — the real application configuration model migrated
//!   from the Windows shell. **Not exported to TypeScript** (contains
//!   `serde_norway::Value` pass-through fields); the config YAML schema is
//!   pinned by the frontend `api/config.ts` interfaces until T06.2.
//!
//! ## Dependency rules
//!
//! Contracts depend only on serde/thiserror/ts-rs. No Tauri, no Tokio, no
//! Windows API, no JNI — guarded by a unit test that inspects this crate's
//! own Cargo.toml.

pub mod capability;
pub mod command;
pub mod configuration;
pub mod error;
pub mod event;
pub mod operation;
pub mod state;

pub use capability::{ApplicationCapabilities, CapabilityAvailability, PlatformCapabilities};
pub use command::ApplicationCommand;
pub use configuration::ApplicationConfig;
pub use error::{ApplicationError, ErrorCategory};
pub use event::{ApplicationEvent, HighFrequencyChannel};
pub use operation::OperationResult;
pub use state::{
    AccessChannelState, ApplicationState, DegradedInfo, MihomoRuntimeDetail, MihomoState,
    NetworkAccessState, NetworkChannel, TrafficFlow,
};
