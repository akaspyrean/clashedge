//! ClashEdge platform-independent business core.
//!
//! Everything in this crate must stay free of Tauri, OS and UI dependencies:
//! subscription decoding, node normalization and profile-header handling are
//! identical on every platform, so they live here exactly once. Platform shells
//! (Tauri desktop, Android/iOS) only supply I/O, permissions and lifecycle.

#![forbid(unsafe_code)]

pub mod normalize;
pub mod subscription;
pub mod uri_list;
pub mod validate;
