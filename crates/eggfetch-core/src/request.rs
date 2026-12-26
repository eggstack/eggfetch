//! High-level URL request types and builder.

use std::net::SocketAddr;
use std::sync::Arc;

use bytes::Bytes;
use http::Version;

use crate::body::RequestBody;
use crate::client::Client;
use crate::error::Result;
use crate::headers::Headers;
use crate::redirect::RedirectPolicy;
use crate::response::Response;
#[cfg(feature = "logical-retry")]
use crate::retry::RetryPolicy;
use crate::timeout::Timeout;

use crate::auth::AuthScheme;
#[cfg(feature = "proxy")]
use crate::proxy::ProxyConfig;

pub use crate::transport_hints::{NativeRequestOptions, ResolvedTarget, TransportHints};

/// Proxy selection for a specific request.
#[derive(Debug, Clone, Default)]
#[allow(
    clippy::large_enum_variant,
    reason = "ProxyConfig is transient and cloning it is cheap; boxing adds unnecessary allocation"
)]
pub enum ProxyOverride {
    /// Inherit the client-level proxy configuration (default).
    #[default]
    Inherit,
    /// Send the request directly, bypassing any client proxy.
    Direct,
    /// Use a specific proxy configuration for this request.
    #[cfg(feature = "proxy")]
    Override(ProxyConfig),
}

pub(crate) struct RequestParts {
    pub(crate) method: http::Method,
    pub(crate) url: url::Url,
    pub(crate) headers: Headers,
    pub(crate) body: RequestBody,
    pub(crate) version: Version,
    pub(crate) timeout: Option<Timeout>,
    pub(crate) redirect: Option<RedirectPolicy>,
    pub(crate) auth: Option<AuthScheme>,
    pub(crate) auth_disabled: bool,
    pub(crate) decompress: Option<bool>,
    pub(crate) max_decoded_body_size: Option<usize>,
    pub(crate) max_decompression_ratio: Option<f64>,
    pub(crate) proxy_override: ProxyOverride,
    #[cfg(feature = "logical-retry")]
    pub(crate) retry: Option<RetryPolicy>,
    pub(crate) retry_disabled: bool,
    pub(crate) transport_hints: TransportHints,
    pub(crate) proxied_target: Option<ResolvedTarget>,
    pub(crate) failure_context: Option<Arc<crate::error::RequestFailureContext>>,
}

impl RequestParts {
    #[allow(
        dead_code,
        reason = "exhaustiveness anchor for RequestParts: guarantees new fields fail to compile even though live code uses retry_request"
    )]
    pub(crate) fn into_request(self) -> Request {
        let RequestParts {
            method,
            url,
            headers,
            body,
            version,
            timeout,
            redirect,
            auth,
            auth_disabled,
            decompress,
            max_decoded_body_size,
            max_decompression_ratio,
            proxy_override,
            #[cfg(feature = "logical-retry")]
            retry,
            retry_disabled,
            transport_hints,
            proxied_target,
            failure_context,
        } = self;
        let mut request = Request::new(method, url);
        *request.headers_mut() = headers;
        request.set_body(body);
        request.set_version(version);
        request.set_timeout(timeout);
        request.set_redirect(redirect);
        request.set_auth(auth);
        request.set_auth_disabled(auth_disabled);
        request.set_decompress(decompress);
        request.set_max_decoded_body_size(max_decoded_body_size);
        request.set_max_decompression_ratio(max_decompression_ratio);
        #[cfg(feature = "proxy")]
        request.set_proxy_override(proxy_override);
        #[cfg(not(feature = "proxy"))]
        let _ = proxy_override;
        #[cfg(feature = "logical-retry")]
        request.set_retry(retry);
        #[cfg(not(feature = "logical-retry"))]
        let _ = ();
        request.set_retry_disabled(retry_disabled);
        request.set_transport_hints(transport_hints);
        request.set_proxied_target(proxied_target);
        request.set_failure_context(failure_context);
        request
    }

    #[cfg(feature = "logical-retry")]
    pub(crate) fn retry_request(
        &self,
        attempt_timeout: Option<Timeout>,
    ) -> crate::error::Result<Request> {
        let replayed = self.body.try_clone_for_retry()?;
        let mut request = Request::new(self.method.clone(), self.url.clone());
        *request.headers_mut() = self.headers.clone();
        request.set_body(replayed);
        request.set_version(self.version);
        request.set_timeout(attempt_timeout);
        request.set_redirect(self.redirect.clone());
        request.set_auth(self.auth.clone());
        request.set_auth_disabled(self.auth_disabled);
        request.set_decompress(self.decompress);
        request.set_max_decoded_body_size(self.max_decoded_body_size);
        request.set_max_decompression_ratio(self.max_decompression_ratio);
        #[cfg(feature = "proxy")]
        request.set_proxy_override(self.proxy_override.clone());
        request.set_retry(self.retry.clone());
        request.set_retry_disabled(self.retry_disabled);
        request.set_transport_hints(self.transport_hints.clone());
        request.set_proxied_target(self.proxied_target.clone());
        request.set_failure_context(self.failure_context.clone());
        Ok(request)
    }

    #[cfg(feature = "logical-retry")]
    pub(crate) fn shrink_total_deadline(
        timeout: &Timeout,
        elapsed: std::time::Duration,
    ) -> Timeout {
        let mut out = *timeout;
        if let Some(total) = out.total {
            out.total = Some(total.saturating_sub(elapsed));
        }
        out
    }
}

/// An outgoing HTTP request with secret-redacting debug output.
pub struct Request {
    method: http::Method,
    url: url::Url,
    headers: Headers,
    body: RequestBody,
    version: Version,
    timeout: Option<Timeout>,
    redirect: Option<RedirectPolicy>,
    auth: Option<AuthScheme>,
    auth_disabled: bool,
    decompress: Option<bool>,
    max_decoded_body_size: Option<usize>,
    max_decompression_ratio: Option<f64>,
    proxy_override: ProxyOverride,
    #[cfg(feature = "logical-retry")]
    retry: Option<RetryPolicy>,
    retry_disabled: bool,
    /// Typed transport-level hints (target override, SNI hostname, etc.).
    transport_hints: TransportHints,
    /// Caller-supplied physical destination for a proxied request.
    proxied_target: Option<ResolvedTarget>,
    /// Optional native detailed-failure context; ordinary requests leave it
    /// absent so they do not allocate diagnostics state.
    failure_context: Option<Arc<crate::error::RequestFailureContext>>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = f.debug_struct("Request");
        debug
            .field("method", &self.method)
            .field("url", &crate::redact::redact_url(&self.url))
            .field("headers", &self.headers)
            .field("body", &self.body)
            .field("version", &self.version)
            .field("timeout", &self.timeout);
        debug.field("redirect", &self.redirect);
        debug
            .field("auth", &self.auth)
            .field("auth_disabled", &self.auth_disabled)
            .field("decompress", &self.decompress)
            .field("max_decoded_body_size", &self.max_decoded_body_size)
            .field("max_decompression_ratio", &self.max_decompression_ratio)
            .field("proxy_override", &self.proxy_override);
        #[cfg(feature = "logical-retry")]
        debug.field("retry", &self.retry);
        debug.field("retry_disabled", &self.retry_disabled);
        debug
            .field("transport_hints", &self.transport_hints)
            .field("proxied_target", &self.proxied_target)
            .field(
                "failure_context",
                &self.failure_context.as_ref().map(|_| "configured"),
            )
            .finish()
    }
}

impl Request {
    pub(crate) fn new(method: http::Method, url: url::Url) -> Self {
        Self {
            method,
            url,
            headers: Headers::new(),
            body: RequestBody::default(),
            version: Version::HTTP_11,
            timeout: None,
            redirect: None,
            auth: None,
            auth_disabled: false,
            decompress: None,
            max_decoded_body_size: None,
            max_decompression_ratio: None,
            proxy_override: ProxyOverride::Inherit,
            #[cfg(feature = "logical-retry")]
            retry: None,
            retry_disabled: false,
            transport_hints: TransportHints::default(),
            proxied_target: None,
            failure_context: None,
        }
    }

    /// Returns the HTTP method.
    #[must_use]
    pub fn method(&self) -> &http::Method {
        &self.method
    }

    /// Returns the request URL.
    #[must_use]
    pub fn url(&self) -> &url::Url {
        &self.url
    }

    /// Returns a reference to the request headers.
    #[must_use]
    pub fn headers(&self) -> &Headers {
        &self.headers
    }

    /// Returns a mutable reference to the request headers.
    pub fn headers_mut(&mut self) -> &mut Headers {
        &mut self.headers
    }

    /// Returns the request body.
    #[must_use]
    pub fn body(&self) -> &RequestBody {
        &self.body
    }

    /// Set the request body.
    pub fn set_body(&mut self, body: RequestBody) {
        self.body = body;
    }

    /// Returns the HTTP version.
    #[must_use]
    pub fn version(&self) -> Version {
        self.version
    }

    /// Set the HTTP version.
    pub fn set_version(&mut self, version: Version) {
        self.version = version;
    }

    /// Returns the request timeout configuration, if set.
    #[must_use]
    pub fn timeout(&self) -> Option<&Timeout> {
        self.timeout.as_ref()
    }

    /// Set the request-level timeout.
    pub fn set_timeout(&mut self, timeout: Option<Timeout>) {
        self.timeout = timeout;
    }

    /// Returns the request-level redirect policy override, if set.
    ///
    /// The override is honored by the redirect loop when the `redirects`
    /// feature is enabled. Without that feature no redirect loop exists,
    /// so a stored policy has no effect and 3xx responses are returned
    /// unchanged.
    #[must_use]
    pub fn redirect(&self) -> Option<&RedirectPolicy> {
        self.redirect.as_ref()
    }

    /// Set the request-level redirect policy override.
    ///
    /// The override is honored by the redirect loop when the `redirects`
    /// feature is enabled. Without that feature no redirect loop exists,
    /// so the stored policy has no effect.
    pub fn set_redirect(&mut self, redirect: Option<RedirectPolicy>) {
        self.redirect = redirect;
    }

    /// Returns a reference to the request-level auth override, if set.
    #[must_use]
    pub fn auth(&self) -> Option<&AuthScheme> {
        self.auth.as_ref()
    }

    /// Set the request-level auth override.
    pub fn set_auth(&mut self, auth: Option<AuthScheme>) {
        self.auth = auth;
    }

    /// Returns whether auth has been explicitly disabled for this request.
    #[must_use]
    pub fn is_auth_disabled(&self) -> bool {
        self.auth_disabled
    }

    /// Mark this request as having auth explicitly disabled.
    pub fn set_auth_disabled(&mut self, disabled: bool) {
        self.auth_disabled = disabled;
    }

    /// Returns the per-request decompression override, if set.
    ///
    /// - `Some(true)`: force decompression on
    /// - `Some(false)`: force decompression off
    /// - `None`: use client-level setting
    #[must_use]
    pub fn decompress(&self) -> Option<bool> {
        self.decompress
    }

    /// Set the per-request decompression override.
    pub fn set_decompress(&mut self, decompress: Option<bool>) {
        self.decompress = decompress;
    }

    /// Returns the per-request decoded response body size limit, if set.
    ///
    /// `None` means the client-level setting is used.
    #[must_use]
    pub fn max_decoded_body_size(&self) -> Option<usize> {
        self.max_decoded_body_size
    }

    /// Set the per-request decoded response body size limit.
    pub fn set_max_decoded_body_size(&mut self, max: Option<usize>) {
        self.max_decoded_body_size = max;
    }

    /// Returns the per-request decompression ratio limit, if set.
    ///
    /// `None` means the client-level setting is used.
    #[must_use]
    pub fn max_decompression_ratio(&self) -> Option<f64> {
        self.max_decompression_ratio
    }

    /// Set the per-request decompression ratio limit.
    pub fn set_max_decompression_ratio(&mut self, ratio: Option<f64>) {
        self.max_decompression_ratio = ratio;
    }

    /// Returns the proxy override for this request.
    #[cfg(feature = "proxy")]
    #[must_use]
    pub fn proxy_override(&self) -> &ProxyOverride {
        &self.proxy_override
    }

    /// Set the per-request proxy override.
    #[cfg(feature = "proxy")]
    pub fn set_proxy_override(&mut self, proxy: ProxyOverride) {
        self.proxy_override = proxy;
    }

    /// Returns the per-request retry policy override, if set.
    ///
    /// Only available with the `logical-retry` feature.
    #[cfg(feature = "logical-retry")]
    #[must_use]
    pub fn retry(&self) -> Option<&RetryPolicy> {
        self.retry.as_ref()
    }

    /// Set the per-request retry policy override.
    ///
    /// Only available with the `logical-retry` feature.
    #[cfg(feature = "logical-retry")]
    pub fn set_retry(&mut self, retry: Option<RetryPolicy>) {
        self.retry = retry;
    }

    /// Returns whether logical retries are disabled for this request.
    ///
    /// Always available, so a caller can assert the single-attempt
    /// contract in a profile that compiles out the retry engine.
    #[must_use]
    pub fn is_retry_disabled(&self) -> bool {
        self.retry_disabled
    }

    /// Set whether logical retries are disabled for this request.
    ///
    /// The retry loop consults this flag when the `logical-retry` feature
    /// is enabled. Without that feature there is no retry loop, so the
    /// flag is inert.
    pub fn set_retry_disabled(&mut self, retry_disabled: bool) {
        self.retry_disabled = retry_disabled;
    }

    /// Returns a reference to the transport hints for this request.
    #[must_use]
    pub fn transport_hints(&self) -> &TransportHints {
        &self.transport_hints
    }

    /// Set the transport hints for this request.
    pub fn set_transport_hints(&mut self, hints: TransportHints) {
        self.transport_hints = hints;
    }

    /// Returns the caller-supplied physical destination for a proxied
    /// request, if configured.
    #[must_use]
    pub fn proxied_target(&self) -> Option<&ResolvedTarget> {
        self.proxied_target.as_ref()
    }

    /// Set the caller-supplied physical destination for a proxied request.
    pub fn set_proxied_target(&mut self, target: Option<ResolvedTarget>) {
        self.proxied_target = target;
    }

    pub(crate) fn set_failure_context(
        &mut self,
        context: Option<Arc<crate::error::RequestFailureContext>>,
    ) {
        self.failure_context = context;
    }

    /// Decompose a request into its parts.
    ///
    /// Returns the request fields as named parts.
    pub(crate) fn into_parts(self) -> RequestParts {
        RequestParts {
            method: self.method,
            url: self.url,
            headers: self.headers,
            body: self.body,
            version: self.version,
            timeout: self.timeout,
            redirect: self.redirect,
            auth: self.auth,
            auth_disabled: self.auth_disabled,
            decompress: self.decompress,
            max_decoded_body_size: self.max_decoded_body_size,
            max_decompression_ratio: self.max_decompression_ratio,
            proxy_override: self.proxy_override,
            #[cfg(feature = "logical-retry")]
            retry: self.retry,
            retry_disabled: self.retry_disabled,
            transport_hints: self.transport_hints,
            proxied_target: self.proxied_target,
            failure_context: self.failure_context,
        }
    }
}

/// Fluent builder for constructing requests.
pub struct RequestBuilder {
    client: Option<Client>,
    method: http::Method,
    url: url::Url,
    headers: Headers,
    body: RequestBody,
    timeout: Option<Timeout>,
    redirect: Option<RedirectPolicy>,
    auth: Option<AuthScheme>,
    auth_disabled: bool,
    decompress: Option<bool>,
    max_decoded_body_size: Option<usize>,
    max_decompression_ratio: Option<f64>,
    proxy_override: ProxyOverride,
    #[cfg(feature = "logical-retry")]
    retry: Option<RetryPolicy>,
    retry_disabled: bool,
    transport_hints: TransportHints,
    proxied_target: Option<ResolvedTarget>,
    error: Option<crate::Error>,
}

impl RequestBuilder {
    /// Create a new request builder associated with a client.
    pub(crate) fn new(client: Client, method: http::Method, url: url::Url) -> Self {
        Self {
            client: Some(client),
            method,
            url,
            headers: Headers::new(),
            body: RequestBody::default(),
            timeout: None,
            redirect: None,
            auth: None,
            auth_disabled: false,
            decompress: None,
            max_decoded_body_size: None,
            max_decompression_ratio: None,
            proxy_override: ProxyOverride::Inherit,
            #[cfg(feature = "logical-retry")]
            retry: None,
            retry_disabled: false,
            transport_hints: TransportHints::default(),
            proxied_target: None,
            error: None,
        }
    }

    /// Add a single header to the request.
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        if let Err(e) = self.headers.insert(name, value) {
            if self.error.is_none() {
                self.error = Some(e);
            }
        }
        self
    }

    /// Replace all headers with the provided set.
    #[must_use]
    pub fn headers(mut self, headers: Headers) -> Self {
        self.headers = headers;
        self
    }

    /// Append a query parameter to the URL.
    #[must_use]
    pub fn query(mut self, key: &str, value: &str) -> Self {
        self.url.query_pairs_mut().append_pair(key, value);
        self
    }

    /// Set the request body from any type that converts into `RequestBody`.
    #[must_use]
    pub fn body(mut self, body: impl Into<RequestBody>) -> Self {
        self.body = body.into();
        self
    }

    /// Set the request body from bytes.
    #[must_use]
    pub fn bytes(self, data: impl Into<Bytes>) -> Self {
        self.body(RequestBody::Bytes(data.into()))
    }

    /// Serialize JSON as a replayable request body.
    /// Sets `Content-Type` unless one is already present.
    ///
    /// # Errors
    /// Returns a serialization or header error.
    #[cfg(feature = "json")]
    pub fn json<T: serde::Serialize>(mut self, value: &T) -> Result<Self> {
        let bytes = serde_json::to_vec(value)
            .map_err(|_| crate::Error::JsonSerialize("failed to serialize JSON value".into()))?;
        self.body = RequestBody::Bytes(Bytes::from(bytes));
        if !self.headers.contains("content-type") {
            self.headers.insert("content-type", "application/json")?;
        }
        Ok(self)
    }

    /// Set per-field timeout overrides for this request.
    #[must_use]
    pub fn timeout(mut self, timeout: Timeout) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Override the client redirect policy for this request.
    #[must_use]
    pub fn redirect_policy(mut self, policy: RedirectPolicy) -> Self {
        self.redirect = Some(policy);
        self
    }

    /// Set authentication for this request.
    #[must_use]
    pub fn auth(mut self, auth: impl Into<AuthScheme>) -> Self {
        self.auth = Some(auth.into());
        self.auth_disabled = false;
        self
    }

    /// Disable authentication for this request, including client defaults.
    #[must_use]
    pub fn without_auth(mut self) -> Self {
        self.auth_disabled = true;
        self.auth = None;
        self
    }

    /// Override the client proxy for this request.
    #[cfg(feature = "proxy")]
    #[must_use]
    pub fn proxy(mut self, proxy: &crate::proxy::Proxy) -> Self {
        self.proxy_override = ProxyOverride::Override(proxy.config());
        self
    }

    /// Send this request directly, bypassing client proxy settings.
    #[cfg(feature = "proxy")]
    #[must_use]
    pub fn without_proxy(mut self) -> Self {
        self.proxy_override = ProxyOverride::Direct;
        self
    }

    /// Override the client decompression setting for this request.
    #[must_use]
    pub fn decompress(mut self, decompress: bool) -> Self {
        self.decompress = Some(decompress);
        self
    }

    /// Override the decoded response body size limit for this request.
    ///
    /// The limit applies to buffered and streamed decoded bodies.
    #[must_use]
    pub fn max_decoded_body_size(mut self, max: usize) -> Self {
        self.max_decoded_body_size = Some(max);
        self
    }

    /// Override the client decompression ratio limit.
    ///
    /// # Panics
    /// Panics if `ratio` is not finite or not positive.
    #[must_use]
    pub fn max_decompression_ratio(mut self, ratio: f64) -> Self {
        assert!(
            ratio.is_finite() && ratio > 0.0,
            "max_decompression_ratio must be finite and positive, got {ratio}"
        );
        self.max_decompression_ratio = Some(ratio);
        self
    }

    /// Override the client retry policy for this request.
    #[cfg(feature = "logical-retry")]
    #[must_use]
    pub fn retry(mut self, policy: RetryPolicy) -> Self {
        self.retry = Some(policy);
        self.retry_disabled = false;
        self
    }

    #[cfg(feature = "logical-retry")]
    fn disable_retry_policy(&mut self) {
        self.retry = Some(RetryPolicy::default());
    }

    #[cfg(not(feature = "logical-retry"))]
    fn disable_retry_policy(&mut self) {}

    /// Disable retries for this request, even if the client has a retry policy.
    ///
    /// A later `retry()` call re-enables retries.
    #[must_use]
    pub fn without_retry(mut self) -> Self {
        self.retry_disabled = true;
        self.disable_retry_policy();
        self
    }

    /// Set wire-level transport hints without changing logical URL semantics.
    #[must_use]
    pub fn transport_hints(mut self, hints: TransportHints) -> Self {
        self.transport_hints = hints;
        self
    }

    /// Pin this request to non-empty addresses on the URL's effective port.
    ///
    /// The logical URL remains authoritative; pinned routing is direct-only.
    #[cfg(feature = "advanced-routing")]
    #[must_use]
    pub fn resolved_addresses<I>(mut self, addresses: I) -> Self
    where
        I: IntoIterator<Item = SocketAddr>,
    {
        match ResolvedTarget::new(addresses) {
            Ok(target) => self.transport_hints.resolved_target = Some(target),
            Err(error) => {
                if self.error.is_none() {
                    self.error = Some(error);
                }
            }
        }
        self
    }

    /// Pin a proxied request to caller-supplied physical destinations.
    ///
    /// The logical URL remains authoritative. SOCKS5H and forward-proxy
    /// requests reject this option.
    #[must_use]
    pub fn proxy_target_addresses<I>(mut self, addresses: I) -> Self
    where
        I: IntoIterator<Item = SocketAddr>,
    {
        match ResolvedTarget::new(addresses) {
            Ok(target) => self.proxied_target = Some(target),
            Err(error) => {
                if self.error.is_none() {
                    self.error = Some(error);
                }
            }
        }
        self
    }

    /// Build the request without sending it.
    ///
    /// # Errors
    /// Returns an error if a builder step or request validation fails.
    pub fn build(mut self) -> Result<Request> {
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        if let Some(target) = &self.transport_hints.resolved_target {
            crate::http_origin::validate_url_effective_port(
                crate::http_origin::EffectivePortSubject::ResolvedDestination,
                &self.url,
                target.addresses(),
            )?;
        }
        if let Some(target) = &self.proxied_target {
            crate::http_origin::validate_url_effective_port(
                crate::http_origin::EffectivePortSubject::ProxiedDestination,
                &self.url,
                target.addresses(),
            )?;
        }
        let request_target = self
            .transport_hints
            .target
            .as_deref()
            .unwrap_or_else(|| self.url.as_str().as_bytes());
        self.headers
            .validate_request_size(&self.method, request_target)?;
        let mut req = Request::new(self.method, self.url);
        req.headers = self.headers;
        req.body = self.body;
        req.timeout = self.timeout;
        req.set_redirect(self.redirect);
        req.auth = self.auth;
        req.auth_disabled = self.auth_disabled;
        req.decompress = self.decompress;
        req.max_decoded_body_size = self.max_decoded_body_size;
        req.max_decompression_ratio = self.max_decompression_ratio;
        req.proxy_override = self.proxy_override;
        #[cfg(feature = "logical-retry")]
        req.set_retry(self.retry);
        req.set_retry_disabled(self.retry_disabled);
        req.transport_hints = self.transport_hints;
        req.proxied_target = self.proxied_target;
        Ok(req)
    }

    /// Build and send the request.
    ///
    /// # Errors
    ///
    /// Returns an error if the request could not be built or sent.
    pub async fn send(self) -> Result<Response> {
        let client = self.client.clone().ok_or_else(|| {
            crate::Error::RequestBuild("no client associated with request builder".into())
        })?;
        let request = self.build()?;
        Box::pin(client.send(request)).await
    }

    /// Build and send the request with structured failure classification.
    ///
    /// # Errors
    /// Returns the build or send error in a [`crate::RequestFailure`].
    pub async fn send_detailed(self) -> std::result::Result<Response, crate::RequestFailure> {
        let Some(client) = self.client.clone() else {
            return Err(crate::RequestFailure::from_error(
                crate::Error::RequestBuild("no client associated with request builder".into()),
            ));
        };
        let request = match self.build() {
            Ok(request) => request,
            Err(error) => return Err(crate::RequestFailure::from_error(error)),
        };
        client.send_detailed(request).await
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::{Request, ResolvedTarget};
    use crate::auth::AuthScheme;
    #[cfg(feature = "basic-auth")]
    use crate::auth::BasicAuth;
    use bytes::Bytes;
    use std::net::SocketAddr;

    proptest::proptest! {
        #[test]
        fn url_parse_round_trip(scheme in "https?", host in "[a-z]{2,10}\\.[a-z]{2,5}", path in "/[a-z]{0,20}") {
            let url_str = format!("{scheme}://{host}{path}");
            let parsed = url::Url::parse(&url_str).unwrap();
            let serialized = parsed.to_string();
            prop_assert_eq!(url_str, serialized);
        }

        #[test]
        fn query_pairs_round_trip(key in "[a-z]{1,10}", value in "[a-z0-9]{1,20}") {
            let mut url = url::Url::parse("http://example.com/").unwrap();
            url.query_pairs_mut().append_pair(&key, &value);
            let found = url.query_pairs().find(|(k, _)| k == &key).map(|(_, v)| v.into_owned());
            prop_assert_eq!(found, Some(value));
        }

        #[test]
        fn url_with_arbitrary_path(path in "/[a-zA-Z0-9._/-]{0,50}") {
            let url_str = format!("http://example.com{path}");
            // Must not panic
            let _ = url::Url::parse(&url_str);
        }
    }

    #[test]
    fn request_debug_redacts_secrets() {
        let url = url::Url::parse("https://example.com/submit?api_key=top-secret-key").unwrap();
        let mut req = Request::new(http::Method::POST, url);
        req.headers_mut()
            .insert("authorization", "Bearer bearer-secret-token")
            .unwrap();
        req.headers_mut()
            .insert("cookie", "session=cookie-secret")
            .unwrap();
        req.set_body(crate::body::RequestBody::Bytes(Bytes::from(
            "password=form-secret",
        )));
        #[cfg(feature = "basic-auth")]
        req.set_auth(Some(AuthScheme::Basic(
            BasicAuth::new("user", "auth-secret").unwrap(),
        )));
        #[cfg(not(feature = "basic-auth"))]
        req.set_auth(Some(AuthScheme::bearer("auth-secret").unwrap()));
        let debug = format!("{req:?}");
        for leaked in [
            "top-secret-key",
            "bearer-secret-token",
            "cookie-secret",
            "form-secret",
            "auth-secret",
        ] {
            assert!(
                !debug.contains(leaked),
                "Request Debug must not leak {leaked:?}: {debug}"
            );
        }
        // Non-secret structure is still visible for diagnostics.
        assert!(debug.contains("example.com"), "keeps the host: {debug}");
        assert!(debug.contains("POST"), "keeps the method: {debug}");
    }

    #[test]
    fn resolved_target_rejects_empty_and_hides_addresses_in_debug() {
        assert!(ResolvedTarget::new(Vec::<SocketAddr>::new()).is_err());
        let target = ResolvedTarget::new(["127.0.0.1:443".parse().unwrap()]).unwrap();
        let debug = format!("{target:?}");
        assert!(debug.contains("address_count: 1"));
        assert!(!debug.contains("127.0.0.1"));
    }

    #[test]
    fn ordinary_request_has_no_failure_context() {
        let request = Request::new(
            http::Method::GET,
            url::Url::parse("http://example.com/").expect("valid URL"),
        );
        assert!(request.failure_context.is_none());
    }

    #[cfg(feature = "advanced-routing")]
    #[test]
    fn request_builder_validates_resolved_target_port() {
        let client = crate::client::Client::new();
        let request = client
            .get("http://example.invalid/")
            .unwrap()
            .resolved_addresses(["127.0.0.1:80".parse().unwrap()])
            .build()
            .unwrap();
        assert_eq!(
            request
                .transport_hints()
                .resolved_target
                .as_ref()
                .unwrap()
                .addresses()
                .len(),
            1
        );

        let error = client
            .get("http://example.invalid/")
            .unwrap()
            .resolved_addresses(["127.0.0.1:443".parse().unwrap()])
            .build()
            .unwrap_err();
        assert_eq!(error.kind(), "invalid_resolved_target");
    }

    #[cfg(feature = "json")]
    #[test]
    fn request_json_sets_default_content_type_and_replayable_body() {
        let client = crate::client::Client::new();
        let request = client
            .post("http://example.invalid/")
            .unwrap()
            .json(&serde_json::json!({"key": "value"}))
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(
            request.headers().get("content-type").unwrap(),
            "application/json"
        );
        assert!(request.body().is_replayable());

        let request = client
            .post("http://example.invalid/")
            .unwrap()
            .header("content-type", "application/vnd.api+json")
            .json(&serde_json::json!([1, 2, 3]))
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(
            request.headers().get("content-type").unwrap(),
            "application/vnd.api+json"
        );
    }
}
