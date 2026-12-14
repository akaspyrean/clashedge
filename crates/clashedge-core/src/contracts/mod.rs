//! Contracts absorbed into the single business core (formerly clashedge-contracts).
//!
//! Re-exported at this module root so callers use one path:
//! crate::contracts::{ApplicationConfig, ApplicationError, ...}.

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
