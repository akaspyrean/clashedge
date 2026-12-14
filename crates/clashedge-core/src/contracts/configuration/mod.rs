//! Configuration data model.
//!
//! T05: the real `config.yaml` model was migrated verbatim from
//! `apps/windows/src-tauri/src/config/model.rs` into this crate
//! (`model.rs`). Serialization names (kebab-case) and behavior are unchanged,
//! so persisted configs remain compatible across shells.
//!
//! Canonical type: `ApplicationConfig` (the struct previously named `Config`).
//! The Windows shell re-exports everything under its historical
//! `crate::contracts::config::model::Config` path.
//!
//! NOTE: `ApplicationConfig` contains pass-through `serde_norway::Value`
//! fields (`extra`, `rule_providers`, `proxy_groups`) so ts-rs cannot emit a
//! faithful TypeScript binding for it. The IPC contract types exported to the
//! frontend bridge live in the sibling modules (`state`, `command`, `event`,
//! `error`, `capability`, `operation`); the config YAML schema keeps being
//! pinned by the frontend `api/config.ts` interfaces until T06.2 completes
//! the full config migration into the application layer.

pub mod model;

pub use model::*;

pub type ApplicationConfig = model::ApplicationConfig;
