//! C ABI bindings for eggfetch-core.
//!
//! Exposes blocking FFI functions backed by an internal tokio runtime.
//! [`ClientHandle`] is `Send + Sync` and may be shared across threads.
//! [`RequestHandle`], [`ResponseHandle`], and [`ErrorHandle`] are single-thread
//! and single-use. [`StreamingResponseHandle`] shares state via `Arc`, so a
//! `next` call may block while another thread cancels, but each stream is
//! still single-use. Callbacks must be `extern "C"`.

#![allow(
    unsafe_code,
    reason = "the C ABI boundary needs raw-pointer handling in every module; the crate-level allowance is what makes those blocks compile"
)]

/// Run an exported FFI operation without allowing a Rust panic to unwind
/// across the C ABI. The operation's documented sentinel value is returned
/// when a panic is caught.
#[doc(hidden)]
#[macro_export]
macro_rules! ffi_guard {
    ($fallback:expr, $body:block) => {{
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| $body)) {
            Ok(value) => value,
            Err(_) => $fallback,
        }
    }};
}

mod builder;
mod client;
mod error;
mod ffi_response;
mod handle;
mod protocol;
mod request;
mod response;
mod runtime;
mod streaming;

pub use builder::*;
pub use client::*;
pub use error::*;
pub use ffi_response::*;
pub use handle::*;
pub use request::*;
pub use response::*;
pub use streaming::*;
