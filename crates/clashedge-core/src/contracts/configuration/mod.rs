//! Configuration data model.
//!
//! T05: the real `config.yaml` model was migrated verbatim from
//! `apps/client/src-tauri/src/config/model.rs` into this crate
//! (`model.rs`). Serialization names (kebab-case) and behavior are unchanged,
//! so persisted configs remain compatible across shells.
//!
//! Canonical type: `ApplicationConfig` (the struct previously named `Config`).
//! The Windows shell re-exports everything under its historical
//! `crate::contracts::config::model::Config` path.
//!
//! NOTE: `ApplicationConfig` contains pass-through `serde_norway::Value`
//! fields (`extra`, `rule_providers`, `proxy_groups`); the config YAML schema
//! is pinned by the frontend `api/config.ts` interfaces.

pub mod model;

pub use model::*;

pub type ApplicationConfig = model::ApplicationConfig;
