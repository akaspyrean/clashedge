//! NOTE: `ApplicationConfig` contains pass-through `serde_norway::Value`

pub mod model;

pub use model::*;

pub type ApplicationConfig = model::ApplicationConfig;
