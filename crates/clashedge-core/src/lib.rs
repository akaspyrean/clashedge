//! ClashEdge platform-independent business core.
//!
//! Everything in this crate must stay free of Tauri, OS and UI dependencies:
//! subscription decoding, node normalization and profile-header handling are
//! identical on every platform, so they live here exactly once. Platform shells
//! (Tauri desktop, Android/iOS) only supply I/O, permissions and lifecycle.

#![cfg_attr(not(feature = "ffi"), forbid(unsafe_code))]

pub mod normalize;
pub mod security;
pub mod subscription;
pub mod subscription_payload;
pub mod uri_list;
pub mod validate;

#[cfg(feature = "ffi")]
pub mod ffi;
