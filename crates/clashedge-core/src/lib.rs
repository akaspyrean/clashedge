//! ClashEdge platform-independent business core.
//!
//! Everything in this crate must stay free of Tauri, OS and UI dependencies:
//! subscription decoding, node normalization and profile-header handling are
//! identical on every platform, so they live here exactly once. Platform shells
//! (Tauri desktop, Android/iOS) only supply I/O, permissions and lifecycle.

#![cfg_attr(not(feature = "ffi"), forbid(unsafe_code))]

pub mod normalize;
pub mod subscription;
pub mod uri_list;
pub mod validate;

/// Current Unix time in milliseconds, clamped to `u64`.
///
/// Single authoritative implementation shared by platform shells (node health
/// timestamps, profile-failover state). Shells must not reimplement it.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

#[cfg(feature = "ffi")]
pub mod ffi;
