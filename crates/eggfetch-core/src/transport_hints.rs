//! Protocol-neutral controls for native transport behavior.
//!
//! These types do not depend on high-level URL semantics.

use std::net::SocketAddr;
use std::sync::Arc;

use bytes::Bytes;

use crate::timeout::Timeout;
use crate::trace::TraceObserver;

/// Validated socket destinations for one logical HTTP origin.
///
/// Addresses affect only the physical TCP destination; origin semantics use the logical URI.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedTarget {
    addresses: Arc<[SocketAddr]>,
}

impl ResolvedTarget {
    /// Construct a resolved destination from one or more socket addresses.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::InvalidResolvedTarget`] for an empty set.
    pub fn new<I>(addresses: I) -> crate::Result<Self>
    where
        I: IntoIterator<Item = SocketAddr>,
    {
        let addresses: Vec<_> = addresses.into_iter().collect();
        if addresses.is_empty() {
            return Err(crate::Error::InvalidResolvedTarget(
                "resolved destination set must not be empty".into(),
            ));
        }
        Ok(Self {
            addresses: addresses.into(),
        })
    }

    /// Return the caller-supplied destination addresses in their attempt order.
    #[must_use]
    pub fn addresses(&self) -> &[SocketAddr] {
        &self.addresses
    }

    /// Clone the ordered address snapshot used for route-cache keying.
    pub(crate) fn addresses_shared(&self) -> Arc<[SocketAddr]> {
        Arc::clone(&self.addresses)
    }
}

impl std::fmt::Debug for ResolvedTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedTarget")
            .field("address_count", &self.addresses.len())
            .finish()
    }
}

/// The diagnostic used when a wire request-target extension is not UTF-8.
///
/// The text is shared so every transport that decodes
/// [`TransportHints::target`] reports the same failure.
pub(crate) const TARGET_NOT_UTF8_MESSAGE: &str = "target extension is not valid UTF-8";

/// Decode a wire request-target extension as UTF-8.
///
/// # Errors
/// Returns [`crate::Error::InvalidUrl`] for invalid UTF-8.
pub(crate) fn target_extension_str(target: &[u8]) -> crate::Result<&str> {
    std::str::from_utf8(target)
        .map_err(|_| crate::Error::InvalidUrl(TARGET_NOT_UTF8_MESSAGE.into()))
}

/// Transport controls that affect wire behavior, not logical request semantics.
#[derive(Default, Clone)]
pub struct TransportHints {
    /// Override the wire request target without changing the logical origin.
    pub target: Option<Bytes>,
    /// Override the TLS Server Name Indication hostname.
    ///
    /// TCP connects to the URI host/IP; TLS uses this name for SNI and
    /// certificate verification.
    pub sni_hostname: Option<String>,
    /// Pin direct routing to caller-supplied addresses without DNS lookup.
    ///
    /// Unsupported routes and cross-origin redirects fail closed.
    pub resolved_target: Option<ResolvedTarget>,
    /// Observer for typed transport lifecycle events.
    ///
    /// Invoked synchronously in the async context; it must not block.
    pub trace: Option<Arc<dyn TraceObserver>>,
}

impl std::fmt::Debug for TransportHints {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `target` may carry absolute-form URIs with query material
        // (e.g. forward-proxy `?api_key=`); log presence + length only.
        let target = self.target.as_ref().map(bytes::Bytes::len);
        f.debug_struct("TransportHints")
            .field("target_len", &target)
            .field("sni_hostname", &self.sni_hostname)
            .field("resolved_target", &self.resolved_target)
            .field("trace", &self.trace.as_ref().map(|_| "..."))
            .finish()
    }
}

/// Options for [`Client::execute_http_body`](crate::Client::execute_http_body).
#[derive(Default, Clone)]
pub struct NativeRequestOptions {
    /// Optional timeout override. It is merged with the client timeout using
    /// the same phase-aware rules as ordinary requests.
    pub timeout: Option<Timeout>,
    /// Typed transport hints such as a resolved destination or SNI name.
    pub transport_hints: TransportHints,
}

impl std::fmt::Debug for NativeRequestOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeRequestOptions")
            .field("timeout", &self.timeout)
            .field("transport_hints", &self.transport_hints)
            .finish()
    }
}

impl NativeRequestOptions {
    /// Set a request-scoped timeout override.
    #[must_use]
    pub fn timeout(mut self, timeout: Timeout) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Set typed transport hints for this request.
    #[must_use]
    pub fn transport_hints(mut self, transport_hints: TransportHints) -> Self {
        self.transport_hints = transport_hints;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::{target_extension_str, TARGET_NOT_UTF8_MESSAGE};

    #[test]
    fn target_extension_decodes_valid_utf8() {
        assert_eq!(
            target_extension_str(b"/absolute/path").expect("valid"),
            "/absolute/path"
        );
        assert_eq!(target_extension_str(b"*").expect("valid"), "*");
    }

    #[test]
    fn target_extension_rejects_non_utf8_with_the_shared_message() {
        let error = target_extension_str(&[0xff, 0xfe]).expect_err("invalid UTF-8 must fail");
        assert!(
            matches!(&error, crate::Error::InvalidUrl(message) if message == TARGET_NOT_UTF8_MESSAGE),
            "got {error:?}"
        );
    }
}
