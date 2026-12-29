//! Client builder FFI functions.
//!
//! Provides fine-grained control over client configuration before building.

use std::ptr;

use eggfetch_core::Client;

use crate::handle::ClientBuilderHandle;

/// Create a new client builder with default settings.
///
/// Returns null on allocation failure. Caller must free with [`eggfetch_client_builder_free`].
///
/// # Safety
///
/// Caller must free the returned handle with [`eggfetch_client_builder_free`].
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_new() -> *mut ClientBuilderHandle {
    crate::ffi_guard!(ptr::null_mut(), {
        Box::into_raw(Box::new(ClientBuilderHandle {
            builder: Some(Client::builder()),
            missing_capability: None,
        }))
    })
}

/// Free a client builder handle.
///
/// # Safety
///
/// `handle` must have been returned by [`eggfetch_client_builder_new`] and not freed yet.
/// Passing a null pointer is a no-op.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_free(handle: *mut ClientBuilderHandle) {
    crate::ffi_guard!((), {
        if !handle.is_null() {
            drop(Box::from_raw(handle));
        }
    });
}

/// Build a client from the configured builder.
///
/// Does not free the builder handle. The caller owns a non-null result and
/// frees it with [`crate::eggfetch_client_free`]. Returns null if `raw` is
/// NULL, already built, or allocation fails.
///
/// # Safety
/// `raw` must be NULL or a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_build(
    raw: *mut ClientBuilderHandle,
) -> *mut crate::handle::ClientHandle {
    crate::ffi_guard!(ptr::null_mut(), {
        let Some(handle) = raw.as_mut() else {
            return ptr::null_mut();
        };
        let Some(builder) = handle.builder.take() else {
            // Already built: leave the shell allocation in place so the
            // caller can still release it exactly once via
            // eggfetch_client_builder_free (no dangling handle).
            return ptr::null_mut();
        };
        let client = builder.build();
        Box::into_raw(Box::new(crate::handle::ClientHandle {
            client,
            missing_capability: handle.missing_capability,
        }))
    })
}

/// Set the overall request timeout in seconds.
///
/// Merges into the current timeout configuration, setting only the `total`
/// phase and preserving connect/read/write/pool values from earlier calls.
/// Returns 0 on success, -1 if handle is invalid.
///
/// # Safety
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_timeout(
    handle: *mut ClientBuilderHandle,
    secs: u64,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        let timeout = eggfetch_core::Timeout::builder()
            .total(std::time::Duration::from_secs(secs))
            .build();
        // Merge so setting one phase preserves earlier phases.
        update_builder(handle, |builder| builder.merge_timeout(timeout))
    })
}

/// Set the connect timeout in seconds.
///
/// Returns 0 on success, -1 if handle is invalid.
///
/// # Safety
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_connect_timeout(
    handle: *mut ClientBuilderHandle,
    secs: u64,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        let timeout = eggfetch_core::Timeout::builder()
            .connect(std::time::Duration::from_secs(secs))
            .build();
        // Merge so setting one phase preserves earlier phases.
        update_builder(handle, |builder| builder.merge_timeout(timeout))
    })
}

/// Set the read timeout in seconds.
///
/// Returns 0 on success, -1 if handle is invalid.
///
/// # Safety
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_read_timeout(
    handle: *mut ClientBuilderHandle,
    secs: u64,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        let timeout = eggfetch_core::Timeout::builder()
            .read(std::time::Duration::from_secs(secs))
            .build();
        // Merge so setting one phase preserves earlier phases.
        update_builder(handle, |builder| builder.merge_timeout(timeout))
    })
}

/// Set the write timeout in seconds.
///
/// Returns 0 on success, -1 if handle is invalid.
///
/// # Safety
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_write_timeout(
    handle: *mut ClientBuilderHandle,
    secs: u64,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        let timeout = eggfetch_core::Timeout::builder()
            .write(std::time::Duration::from_secs(secs))
            .build();
        // Merge so setting one phase preserves earlier phases.
        update_builder(handle, |builder| builder.merge_timeout(timeout))
    })
}

/// Enable or disable automatic redirect following.
///
/// Returns 0 on success, -1 if handle is invalid.
///
/// # Safety
///
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_follow_redirects(
    handle: *mut ClientBuilderHandle,
    follow: i32,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        update_builder(handle, |builder| builder.follow_redirects(follow != 0))
    })
}

/// Set the maximum number of redirects to follow.
///
/// Returns 0 on success, -1 if handle is invalid.
///
/// # Safety
///
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_max_redirects(
    handle: *mut ClientBuilderHandle,
    max: usize,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        update_builder(handle, |builder| builder.max_redirects(max))
    })
}

/// Set the User-Agent header.
///
/// Returns 0 on success, -1 if handle or agent are invalid.
///
/// # Safety
///
/// - `handle` must be a valid, non-freed builder handle.
/// - `agent` must be a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_user_agent(
    handle: *mut ClientBuilderHandle,
    agent: *const std::os::raw::c_char,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        let Some(agent_str) = crate::handle::cstr_to_string(agent) else {
            return -1;
        };
        update_builder(handle, |builder| builder.user_agent(&agent_str))
    })
}

/// Add a default header to all requests.
///
/// Returns 0 on success, -1 if handle or arguments are invalid.
///
/// # Safety
///
/// - `handle` must be a valid, non-freed builder handle.
/// - `name` and `value` must be valid null-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_default_header(
    handle: *mut ClientBuilderHandle,
    name: *const std::os::raw::c_char,
    value: *const std::os::raw::c_char,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        let Some(name_str) = crate::handle::cstr_to_string(name) else {
            return -1;
        };
        let Some(value_str) = crate::handle::cstr_to_string(value) else {
            return -1;
        };
        // Pre-validate without consuming the builder: `update_builder_result`
        // destroys the builder on Err (ClientBuilder is not Clone), so one bad
        // header must not take the builder. Reject invalid headers here.
        if http::HeaderName::from_bytes(name_str.as_bytes()).is_err() {
            return -1;
        }
        if http::HeaderValue::from_str(&value_str).is_err() {
            return -1;
        }
        update_builder_result(handle, |builder| {
            builder.default_header(&name_str, &value_str)
        })
    })
}

/// Set the HTTP version policy.
///
/// `policy`: 0 `Http1Only`, 1 `Http2Only`, 2 `Auto`, 3 `Auto` with HTTP/3
/// discovery, 4 `Http3Only`. Strict policies whose compiled feature is absent
/// are rejected before connecting; `Auto` always negotiates down.
/// Returns 0 on success, -1 if handle is invalid or policy value is unknown.
/// # Safety
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_http_version(
    handle: *mut ClientBuilderHandle,
    policy: i32,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        let version_policy = match policy {
            0 => eggfetch_core::HttpVersionPolicy::Http1Only,
            1 => eggfetch_core::HttpVersionPolicy::Http2Only,
            2 => eggfetch_core::HttpVersionPolicy::Auto { allow_http3: false },
            3 => eggfetch_core::HttpVersionPolicy::Auto { allow_http3: true },
            4 => eggfetch_core::HttpVersionPolicy::Http3Only,
            _ => return -1,
        };
        // Record the capability gap for strict policies this build cannot
        // honor. The last accepted policy wins, so a later accepted policy
        // clears an earlier gap.
        handle.missing_capability = crate::protocol::missing_capability(version_policy);
        update_builder(handle, |builder| {
            builder.http_version_policy(version_policy)
        })
    })
}

/// Enable or disable automatic decompression.
///
/// Returns 0 on success, -1 if handle is invalid.
///
/// # Safety
///
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_automatic_decompression(
    handle: *mut ClientBuilderHandle,
    enabled: i32,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        update_builder(handle, |builder| {
            builder.automatic_decompression(enabled != 0)
        })
    })
}

/// Set the maximum decoded body size in bytes.
///
/// Responses whose decompressed body exceeds the limit error. The default is
/// unlimited. Returns 0 on success, -1 if handle is invalid.
///
/// # Safety
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_max_decoded_body_size(
    handle: *mut ClientBuilderHandle,
    max: usize,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        update_builder(handle, |builder| builder.max_decoded_body_size(max))
    })
}

/// Set the maximum decompression ratio.
///
/// Responses whose expansion ratio exceeds the limit error, guarding against
/// zip bombs. The default is unlimited. Returns 0 on success, -1 if invalid.
///
/// # Safety
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_max_decompression_ratio(
    handle: *mut ClientBuilderHandle,
    ratio: f64,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        if !ratio.is_finite() || ratio <= 0.0 {
            return -1;
        }
        update_builder(handle, |builder| builder.max_decompression_ratio(ratio))
    })
}

/// Set the maximum number of idle connections in the pool.
///
/// Returns 0 on success, -1 if handle is invalid.
///
/// # Safety
///
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_max_idle_connections(
    handle: *mut ClientBuilderHandle,
    max: usize,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        update_builder(handle, |builder| builder.max_idle_connections(max))
    })
}

/// Set the maximum number of idle connections per host.
///
/// Returns 0 on success, -1 if handle is invalid.
///
/// # Safety
///
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_max_idle_connections_per_host(
    handle: *mut ClientBuilderHandle,
    max: usize,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        update_builder(handle, |builder| builder.max_idle_connections_per_host(max))
    })
}

/// Enable or disable insecure TLS (skip certificate verification).
///
/// **WARNING**: Disables certificate verification; use for testing only.
/// Returns 0 on success, -1 if handle is invalid or TLS is not compiled in.
///
/// # Safety
/// `handle` must be a valid, non-freed builder handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_danger_accept_invalid_certs(
    handle: *mut ClientBuilderHandle,
    accept: i32,
) -> i32 {
    crate::ffi_guard!(-1, {
        #[cfg(not(feature = "tls-rustls"))]
        {
            let _ = (handle, accept);
            return -1;
        }
        #[cfg(feature = "tls-rustls")]
        {
            let Some(handle) = handle.as_mut() else {
                return -1;
            };
            update_builder(handle, |builder| {
                builder.danger_accept_invalid_certs(accept != 0)
            })
        }
    })
}

/// Set a basic auth credential on the client.
///
/// All requests include the Authorization header. Returns 0 on success, -1 if
/// handle or arguments are invalid.
///
/// # Safety
/// - `handle` must be a valid, non-freed builder handle.
/// - `username` and `password` must be valid null-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_basic_auth(
    handle: *mut ClientBuilderHandle,
    username: *const std::os::raw::c_char,
    password: *const std::os::raw::c_char,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        let Some(username_str) = crate::handle::cstr_to_string(username) else {
            return -1;
        };
        let Some(password_str) = crate::handle::cstr_to_string(password) else {
            return -1;
        };
        let Ok(auth) = eggfetch_core::AuthScheme::basic(username_str, password_str) else {
            return -1;
        };
        update_builder(handle, |builder| builder.auth(auth))
    })
}

/// Set a bearer auth token on the client.
///
/// All requests include the Authorization header. Returns 0 on success, -1 if
/// handle or arguments are invalid.
///
/// # Safety
/// - `handle` must be a valid, non-freed builder handle.
/// - `token` must be a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_builder_bearer_auth(
    handle: *mut ClientBuilderHandle,
    token: *const std::os::raw::c_char,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_mut() else {
            return -1;
        };
        let Some(token_str) = crate::handle::cstr_to_string(token) else {
            return -1;
        };
        let Ok(auth) = eggfetch_core::AuthScheme::bearer(token_str) else {
            return -1;
        };
        update_builder(handle, |builder| builder.auth(auth))
    })
}

fn update_builder<F>(handle: &mut ClientBuilderHandle, update: F) -> i32
where
    F: FnOnce(eggfetch_core::ClientBuilder) -> eggfetch_core::ClientBuilder,
{
    let Some(builder) = handle.builder.take() else {
        return -1;
    };
    handle.builder = Some(update(builder));
    0
}

fn update_builder_result<F>(handle: &mut ClientBuilderHandle, update: F) -> i32
where
    F: FnOnce(eggfetch_core::ClientBuilder) -> eggfetch_core::Result<eggfetch_core::ClientBuilder>,
{
    let Some(builder) = handle.builder.take() else {
        return -1;
    };
    match update(builder) {
        Ok(builder) => {
            handle.builder = Some(builder);
            0
        }
        // The consumed builder cannot be restored (ClientBuilder is not Clone);
        // callers must pre-validate fallible inputs so this poison path is
        // unreachable in practice (see default_header below).
        Err(_) => -1,
    }
}
