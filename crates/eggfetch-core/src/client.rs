//! Async client entry point.

use std::sync::Arc;
use std::time::Duration;

#[cfg(any(
    feature = "transport-http1",
    feature = "transport-http2",
    feature = "advanced-routing"
))]
use crate::transport::hyper_client::HyperClientPolicy;
#[cfg(feature = "advanced-routing")]
use crate::transport::hyper_client::{
    BoundedClientCache, RESOLVED_CLIENT_CACHE_MAX_ENTRIES, SNI_CLIENT_CACHE_MAX_ENTRIES,
};
#[cfg(feature = "proxy")]
use crate::transport::hyper_client::{
    CONNECT_CLIENT_CACHE_MAX_ENTRIES, FORWARD_CLIENT_CACHE_MAX_ENTRIES,
    SOCKS_CLIENT_CACHE_MAX_ENTRIES,
};
use http::Method;
#[cfg(any(feature = "advanced-routing", feature = "proxy"))]
use tokio::sync::Mutex;

use crate::error::{Error, Result};
use crate::headers::Headers;
use crate::http_version::HttpVersionPolicy;
use crate::limits::Limits;
use crate::pool::{Pool, PoolConfig, PoolMetrics};
#[cfg(feature = "proxy")]
use crate::proxy::Proxy;
#[cfg(feature = "redirects")]
use crate::redirect::RedirectPolicy;
#[cfg(feature = "high-level-url")]
use crate::request::{Request, RequestBuilder};
#[cfg(feature = "high-level-url")]
use crate::response::Response;
#[cfg(feature = "logical-retry")]
use crate::retry::RetryPolicy;
use crate::timeout::Timeout;
#[cfg(feature = "advanced-routing")]
use crate::transport::dialer::Dialer;
#[cfg(any(
    feature = "transport-http1",
    feature = "transport-http2",
    feature = "advanced-routing"
))]
use crate::transport::lifecycle::LifecycleConfig;
use crate::transport::lifecycle::{PhysicalConnectionPolicy, TransportIoTimeout};
use crate::transport_hints::NativeRequestOptions;

mod config;
use config::ClientConfig;
mod connectors;
mod routes;
#[cfg(feature = "advanced-routing")]
use connectors::build_custom_connector;
#[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
use connectors::build_standard_connector;
#[cfg(all(test, any(feature = "transport-http1", feature = "transport-http2")))]
use connectors::build_standard_connector_with_resolver;
#[cfg(feature = "tls-rustls")]
pub(crate) use connectors::configure_tls_alpn;
#[cfg(feature = "advanced-routing")]
use routes::ResolvedRouteKey;

#[cfg(feature = "cookies")]
use crate::cookie::CookieJar;

/// Async HTTP client with shared configuration and connection pooling.
#[derive(Clone)]
pub struct Client {
    inner: Arc<ClientInner>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").finish_non_exhaustive()
    }
}

pub(crate) struct ClientInner {
    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    pub(crate) hyper_client: Option<crate::transport::TimeoutHyperClient>,
    /// Hyper client backed by the caller-supplied native dialer.
    #[cfg(feature = "advanced-routing")]
    pub(crate) custom_client: Option<crate::transport::TimeoutCustomClient>,
    /// Error captured while building the configured TLS policy, if any.
    ///
    /// `ClientBuilder::build` is intentionally infallible, so HTTPS requests
    /// surface this error at dispatch time instead of falling back to a
    /// different trust policy.
    #[cfg(feature = "tls-rustls")]
    pub(crate) tls_config_error: Option<String>,
    /// Direct connector for requests with advanced socket options or local
    /// address binding. Uses a custom connector instead of the standard
    /// hyper-rustls connector path.
    #[cfg(feature = "advanced-routing")]
    pub(crate) direct_client: Option<crate::transport::TimeoutDirectClient>,
    /// Base direct-connector configuration (local address / socket options)
    /// used to construct SNI-override clients so they preserve source
    /// binding and socket tuning.
    #[cfg(feature = "advanced-routing")]
    pub(crate) direct_connector_config:
        Option<crate::transport::direct_connector::DirectConnectorConfig>,
    /// Cached direct clients keyed by TLS SNI hostname override.
    #[cfg(feature = "advanced-routing")]
    pub(crate) sni_clients:
        Mutex<BoundedClientCache<String, crate::transport::TimeoutDirectClient>>,
    /// Cached custom-dialer clients for per-request SNI overrides.
    #[cfg(feature = "advanced-routing")]
    pub(crate) sni_custom_clients:
        Mutex<BoundedClientCache<String, crate::transport::TimeoutCustomClient>>,
    /// Cached clients keyed by normalized origin, ordered addresses, and SNI.
    #[cfg(feature = "advanced-routing")]
    pub(crate) resolved_clients:
        Mutex<BoundedClientCache<ResolvedRouteKey, crate::transport::TimeoutDirectClient>>,
    /// Hyper client for Unix domain socket requests.
    #[cfg(unix)]
    #[cfg(feature = "advanced-routing")]
    pub(crate) uds_client: Option<crate::transport::TimeoutUdsClient>,
    /// Persistent Hyper clients keyed by effective SOCKS route.
    ///
    /// Bounded like [`ClientInner::sni_clients`] via the shared
    /// [`BoundedClientCache`] mechanics (see `transport::hyper_client`).
    /// SOCKS route clients share the resolved Hyper idle-pool policy with
    /// every other persistent Hyper family.
    #[cfg(feature = "proxy")]
    pub(crate) socks_clients: Mutex<
        BoundedClientCache<
            crate::transport::socks::SocksRouteKey,
            crate::transport::TimeoutSocksClient,
        >,
    >,
    /// Persistent Hyper clients for ordinary HTTP forward-proxy routes.
    /// Keys include the destination origin and every proxy-leg policy that
    /// can affect a reusable connection. The cache is bounded because
    /// request-scoped proxy overrides are allowed.
    #[cfg(feature = "proxy")]
    pub(crate) forward_clients: Mutex<
        BoundedClientCache<
            crate::transport::proxy::ForwardRouteKey,
            crate::transport::TimeoutForwardClient,
        >,
    >,
    /// Persistent Hyper clients for one HTTPS origin reached through CONNECT.
    #[cfg(feature = "proxy")]
    pub(crate) connect_clients: Mutex<
        BoundedClientCache<
            crate::transport::connect::ConnectRouteKey,
            crate::transport::TimeoutConnectClient,
        >,
    >,
    pub(crate) config: ClientConfig,
    pub(crate) pool: Pool,
    /// Transport observability counters shared by all connectors owned by
    /// this client. Distinct from [`Pool`] logical-permit metrics.
    pub(crate) transport_metrics: Arc<crate::transport::metrics::TransportMetrics>,
    /// Shared admission permits and established-I/O timeout policy.
    #[cfg(any(
        feature = "transport-http1",
        feature = "transport-http2",
        feature = "advanced-routing"
    ))]
    pub(crate) lifecycle: Arc<LifecycleConfig>,
    #[cfg(feature = "http3")]
    pub(crate) h3_connector: Option<crate::transport::http3::H3Connector>,
    /// Bounded Alt-Svc discovery state (separate from QUIC sessions).
    /// Owned here so all routes share one view. Only present with `http3`;
    /// without it there is no discovery and no state to keep.
    #[cfg(feature = "http3")]
    pub(crate) alt_svc_state: Arc<crate::transport::alt_svc::AltSvcState>,
}

impl Client {
    /// Create a new client with default settings.
    #[must_use]
    pub fn new() -> Self {
        Self::builder().build()
    }

    /// Create a [`ClientBuilder`] for configuring a client.
    #[must_use]
    pub fn builder() -> ClientBuilder {
        ClientBuilder::new()
    }

    /// Create a GET request builder for the given URL.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUrl`] if `url` cannot be parsed.
    #[cfg(feature = "high-level-url")]
    pub fn get(&self, url: &str) -> Result<RequestBuilder> {
        self.request(Method::GET, url)
    }

    /// Create a POST request builder for the given URL.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUrl`] if `url` cannot be parsed.
    #[cfg(feature = "high-level-url")]
    pub fn post(&self, url: &str) -> Result<RequestBuilder> {
        self.request(Method::POST, url)
    }

    /// Create a PUT request builder for the given URL.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUrl`] if `url` cannot be parsed.
    #[cfg(feature = "high-level-url")]
    pub fn put(&self, url: &str) -> Result<RequestBuilder> {
        self.request(Method::PUT, url)
    }

    /// Create a PATCH request builder for the given URL.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUrl`] if `url` cannot be parsed.
    #[cfg(feature = "high-level-url")]
    pub fn patch(&self, url: &str) -> Result<RequestBuilder> {
        self.request(Method::PATCH, url)
    }

    /// Create a DELETE request builder for the given URL.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUrl`] if `url` cannot be parsed.
    #[cfg(feature = "high-level-url")]
    pub fn delete(&self, url: &str) -> Result<RequestBuilder> {
        self.request(Method::DELETE, url)
    }

    /// Create a HEAD request builder for the given URL.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUrl`] if `url` cannot be parsed.
    #[cfg(feature = "high-level-url")]
    pub fn head(&self, url: &str) -> Result<RequestBuilder> {
        self.request(Method::HEAD, url)
    }

    /// Create an OPTIONS request builder for the given URL.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUrl`] if `url` cannot be parsed.
    #[cfg(feature = "high-level-url")]
    pub fn options(&self, url: &str) -> Result<RequestBuilder> {
        self.request(Method::OPTIONS, url)
    }

    /// Create a request builder for the given method and URL.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUrl`] if `url` cannot be parsed.
    #[cfg(feature = "high-level-url")]
    pub fn request(&self, method: Method, url: &str) -> Result<RequestBuilder> {
        let parsed = parse_url(url)?;
        Ok(RequestBuilder::new(self.clone(), method, parsed))
    }

    /// Create a native GET request builder for an absolute HTTP(S) URI.
    /// The caller handles IDNA conversion; native dispatch applies no
    /// redirects, retries, cookies, auth, or decompression.
    ///
    /// # Errors
    ///
    /// Returns an error if the URI has no HTTP(S) scheme or authority.
    pub fn get_uri(&self, uri: &http::Uri) -> Result<crate::native_request::NativeRequestBuilder> {
        self.request_uri(Method::GET, uri)
    }

    /// Create a native POST request builder for an absolute HTTP(S) URI.
    /// See [`Self::get_uri`] for native dispatch semantics.
    ///
    /// # Errors
    ///
    /// Returns an error if the URI has no HTTP(S) scheme or authority.
    pub fn post_uri(&self, uri: &http::Uri) -> Result<crate::native_request::NativeRequestBuilder> {
        self.request_uri(Method::POST, uri)
    }

    /// Create a native request builder for an absolute HTTP(S) URI.
    /// See [`Self::get_uri`] for native dispatch semantics.
    ///
    /// # Errors
    ///
    /// Returns an error if the URI has no HTTP(S) scheme or authority.
    pub fn request_uri(
        &self,
        method: Method,
        uri: &http::Uri,
    ) -> Result<crate::native_request::NativeRequestBuilder> {
        // Reject invalid URIs during request construction, not dispatch.
        crate::http_origin::HttpOrigin::from_uri(uri)?;
        Ok(crate::native_request::NativeRequestBuilder::new(
            self.clone(),
            method,
            uri.clone(),
        ))
    }

    /// Returns a reference to the connection pool metrics.
    ///
    /// These count logical request-permit waits/cancellations. For
    /// connector/protocol observations see [`Self::transport_metrics`].
    #[must_use]
    pub fn pool_metrics(&self) -> &PoolMetrics {
        self.inner.pool.metrics()
    }

    /// Returns a reference to the transport observability counters.
    ///
    /// Counts connector events (DNS/connect/TLS attempts) and protocol
    /// connections (H3 sessions, 101 upgrades) where observable. Hyper
    /// socket-reuse counts are intentionally absent.
    #[must_use]
    pub fn transport_metrics(&self) -> &crate::transport::metrics::TransportMetrics {
        &self.inner.transport_metrics
    }

    /// Returns a reference to the client's cookie jar.
    ///
    /// Only available when the `cookies` feature is enabled.
    #[cfg(feature = "cookies")]
    #[must_use]
    pub fn cookies(&self) -> &CookieJar {
        &self.inner.config.cookie_jar
    }

    /// Returns a reference to the shared client configuration.
    #[must_use]
    pub(crate) fn config(&self) -> &ClientConfig {
        &self.inner.config
    }

    /// Send a request, following redirects and logical retries as configured.
    /// Hyper's canceled-idle-connection retry is controlled separately by
    /// `retry_canceled_requests`.
    ///
    /// # Errors
    ///
    /// Returns an error for request, transport, protocol, or timeout failures.
    #[cfg(feature = "high-level-url")]
    pub(crate) async fn send(&self, request: Request) -> Result<Response> {
        #[cfg(feature = "logical-retry")]
        {
            Box::pin(crate::pipeline::send_with_retry(self, request)).await
        }
        #[cfg(all(not(feature = "logical-retry"), feature = "redirects"))]
        {
            Box::pin(crate::pipeline::send_with_redirects(self, request)).await
        }
        #[cfg(all(not(feature = "logical-retry"), not(feature = "redirects")))]
        {
            Box::pin(crate::pipeline::send_lean(self, request)).await
        }
    }

    /// Send a request with optional typed network-failure details.
    /// An absent classification is not a positive diagnosis.
    ///
    /// # Errors
    ///
    /// Returns the request error wrapped in [`crate::RequestFailure`].
    #[cfg(feature = "high-level-url")]
    pub async fn send_detailed(
        &self,
        mut request: Request,
    ) -> std::result::Result<Response, crate::RequestFailure> {
        let context = crate::error::RequestFailureContext::new();
        context.clear();
        request.set_failure_context(Some(context.clone()));
        #[cfg(feature = "logical-retry")]
        let result = Box::pin(crate::pipeline::send_with_retry(self, request)).await;
        #[cfg(all(not(feature = "logical-retry"), feature = "redirects"))]
        let result = Box::pin(crate::pipeline::send_with_redirects(self, request)).await;
        #[cfg(all(not(feature = "logical-retry"), not(feature = "redirects")))]
        let result = Box::pin(crate::pipeline::send_lean(self, request)).await;
        match result {
            Ok(response) => Ok(response),
            Err(error) => Err(crate::RequestFailure::from_context(error, &context)),
        }
    }

    /// Send one HTTP request and return its streaming response.
    /// Redirect handling is provided by [`Client::send`].
    #[cfg(feature = "high-level-url")]
    pub(crate) async fn send_single_request(
        &self,
        request: Request,
        timeout: &Timeout,
    ) -> Result<Response> {
        crate::pipeline::send_single_request(&self.inner, request, timeout).await
    }

    /// Execute a native `http_body::Body` without flattening DATA or trailers.
    /// The response body holds its pool lease until EOF, error, or drop.
    /// Native execution does not apply redirects, retries, cookies, auth,
    /// decompression, or decoded-body limits.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid URI, unsupported route, transport failure, or timeout.
    pub async fn execute_http_body<B>(
        &self,
        request: http::Request<B>,
        options: NativeRequestOptions,
    ) -> Result<http::Response<crate::NativeResponseBody>>
    where
        B: http_body::Body<Data = bytes::Bytes> + Send + 'static,
        B::Error: std::error::Error + Send + Sync + 'static,
    {
        crate::pipeline::send_native_http_body(&self.inner, request, options).await
    }

    /// Execute a native body request with default transport options.
    ///
    /// # Errors
    ///
    /// Returns the errors documented by [`Self::execute_http_body`].
    pub async fn execute_http_body_default<B>(
        &self,
        request: http::Request<B>,
    ) -> Result<http::Response<crate::NativeResponseBody>>
    where
        B: http_body::Body<Data = bytes::Bytes> + Send + 'static,
        B::Error: std::error::Error + Send + Sync + 'static,
    {
        self.execute_http_body(request, NativeRequestOptions::default())
            .await
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

/// Builder for configuring a [`Client`].
pub struct ClientBuilder {
    default_headers: Headers,
    user_agent: Option<String>,
    pool_config: PoolConfig,
    timeout: Option<Timeout>,
    limits: Option<Limits>,
    #[cfg(feature = "redirects")]
    redirect: RedirectPolicy,
    auth: Option<crate::auth::AuthScheme>,
    #[cfg(feature = "cookies")]
    cookie_jar: Option<CookieJar>,
    automatic_decompression: Option<bool>,
    max_decoded_body_size: Option<usize>,
    max_decompression_ratio: Option<f64>,
    #[cfg(feature = "proxy")]
    proxy: Option<Proxy>,
    #[cfg(feature = "proxy")]
    environment_proxies: Vec<Proxy>,
    #[cfg(feature = "tls-rustls")]
    tls_config: Option<crate::tls::TlsConfig>,
    #[cfg(feature = "logical-retry")]
    retry: Option<RetryPolicy>,
    retry_canceled_requests: bool,
    #[cfg(feature = "advanced-routing")]
    dialer: Option<Arc<dyn Dialer>>,
    physical_connection_policy: PhysicalConnectionPolicy,
    transport_io_timeout: TransportIoTimeout,
    http_version_policy: HttpVersionPolicy,
    http3_discovery: bool,
    /// Advanced direct-connector config for socket options / local address.
    #[cfg(feature = "advanced-routing")]
    direct_connector_config: Option<crate::transport::direct_connector::DirectConnectorConfig>,
    /// Unix domain socket path. When set, all requests use UDS transport.
    #[cfg(feature = "advanced-routing")]
    uds_path: Option<String>,
    /// Caller-owned datagram dialer for experimental HTTP/3 routing.
    #[cfg(feature = "http3")]
    datagram_dialer: Option<Arc<dyn crate::transport::datagram::DatagramDialer>>,
}

impl Default for ClientBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientBuilder {
    /// Create a new client builder with defaults.
    #[must_use]
    pub fn new() -> Self {
        Self {
            default_headers: Headers::new(),
            user_agent: None,
            pool_config: PoolConfig::default(),
            timeout: None,
            limits: None,
            #[cfg(feature = "redirects")]
            redirect: RedirectPolicy::default(),
            auth: None,
            #[cfg(feature = "cookies")]
            cookie_jar: None,
            automatic_decompression: None,
            max_decoded_body_size: None,
            max_decompression_ratio: None,
            #[cfg(feature = "proxy")]
            proxy: None,
            #[cfg(feature = "proxy")]
            environment_proxies: Vec::new(),
            #[cfg(feature = "tls-rustls")]
            tls_config: None,
            #[cfg(feature = "logical-retry")]
            retry: None,
            retry_canceled_requests: true,
            #[cfg(feature = "advanced-routing")]
            dialer: None,
            physical_connection_policy: PhysicalConnectionPolicy::default(),
            transport_io_timeout: TransportIoTimeout::default(),
            http_version_policy: HttpVersionPolicy::default(),
            http3_discovery: false,
            #[cfg(feature = "advanced-routing")]
            direct_connector_config: None,
            #[cfg(feature = "advanced-routing")]
            uds_path: None,
            #[cfg(feature = "http3")]
            datagram_dialer: None,
        }
    }

    /// Add a default header to all requests made by this client.
    ///
    /// # Errors
    ///
    /// Returns an error if `name` or `value` is not a valid header field.
    pub fn default_header(mut self, name: &str, value: &str) -> Result<Self> {
        self.default_headers.insert(name, value)?;
        Ok(self)
    }

    /// Set the default headers for all requests made by this client.
    ///
    /// This preserves valid header values containing HTTP `obs-text` bytes.
    #[must_use]
    pub fn default_headers(mut self, headers: Headers) -> Self {
        self.default_headers = headers;
        self
    }

    /// Set the default user-agent header.
    #[must_use]
    pub fn user_agent(mut self, agent: &str) -> Self {
        self.user_agent = Some(agent.to_owned());
        self
    }

    /// Set the per-host idle-connection limit.
    /// Use [`Self::max_connections`] to limit logical request concurrency.
    #[must_use]
    pub fn max_idle_connections(mut self, max: usize) -> Self {
        self.pool_config.max_idle_connections = Some(max);
        self
    }

    /// Set the maximum number of idle connections per individual host.
    #[must_use]
    pub fn max_idle_connections_per_host(mut self, max: usize) -> Self {
        self.pool_config.max_idle_connections_per_host = Some(max);
        self
    }

    /// Alias for [`Self::max_in_flight_requests`].
    /// The limit counts requests, not physical connections.
    #[must_use]
    pub fn max_connections(mut self, max: usize) -> Self {
        self.pool_config.max_connections = Some(max);
        self
    }

    /// Alias for [`Self::max_in_flight_requests_per_origin`].
    #[must_use]
    pub fn max_connections_per_host(mut self, max: usize) -> Self {
        self.pool_config.max_connections_per_host = Some(max);
        self
    }

    /// Set the maximum number of concurrent logical requests.
    /// This takes precedence over [`Self::max_connections`] when both are set.
    #[must_use]
    pub fn max_in_flight_requests(mut self, max: usize) -> Self {
        self.pool_config.max_in_flight_requests = Some(max);
        self
    }

    /// Set the per-origin limit for concurrent logical requests.
    /// This takes precedence over [`Self::max_connections_per_host`].
    #[must_use]
    pub fn max_in_flight_requests_per_origin(mut self, max: usize) -> Self {
        self.pool_config.max_in_flight_requests_per_origin = Some(max);
        self
    }

    /// Set the duration after which idle connections are closed.
    #[must_use]
    pub fn idle_timeout(mut self, timeout: Duration) -> Self {
        self.pool_config.idle_timeout = Some(timeout);
        self
    }

    /// Set the default timeout for all requests made by this client.
    #[must_use]
    pub fn timeout(mut self, timeout: Timeout) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Merge a partial timeout configuration into the current timeout.
    /// Supplied phases override their values; omitted phases keep theirs.
    #[must_use]
    pub fn merge_timeout(mut self, timeout: Timeout) -> Self {
        let merged = match self.timeout {
            Some(existing) => existing.merge(Some(timeout)),
            None => timeout,
        };
        self.timeout = Some(merged);
        self
    }

    /// Set resource limits for the connection pool.
    ///
    /// Limits control logical request concurrency (pool permits) and
    /// physical connection behavior (idle connection caps and expiry).
    /// When set, the limits are applied to the pool configuration.
    #[must_use]
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = Some(limits);
        self
    }

    /// Set whether this client follows redirects.
    #[cfg(feature = "redirects")]
    #[must_use]
    pub fn follow_redirects(mut self, follow: bool) -> Self {
        self.redirect.follow = follow;
        self
    }

    /// Set the maximum number of redirects to follow.
    #[cfg(feature = "redirects")]
    #[must_use]
    pub fn max_redirects(mut self, max: usize) -> Self {
        self.redirect.max_redirects = max;
        self
    }

    /// Set the redirect policy for this client.
    #[cfg(feature = "redirects")]
    #[must_use]
    pub fn redirect_policy(mut self, policy: RedirectPolicy) -> Self {
        self.redirect = policy;
        self
    }

    /// Set whether redirects may downgrade HTTPS to HTTP.
    /// Denied downgrades fail before the redirected request is sent.
    #[cfg(feature = "redirects")]
    #[must_use]
    pub fn redirect_downgrade_policy(
        mut self,
        policy: crate::redirect::RedirectDowngradePolicy,
    ) -> Self {
        self.redirect.downgrade = policy;
        self
    }

    /// Set the shared cookie jar used for requests and responses.
    #[cfg(feature = "cookies")]
    #[must_use]
    pub fn cookie_jar(mut self, jar: CookieJar) -> Self {
        self.cookie_jar = Some(jar);
        self
    }

    /// Set default authentication; cross-origin redirects omit client auth.
    #[must_use]
    pub fn auth(mut self, auth: impl Into<crate::auth::AuthScheme>) -> Self {
        self.auth = Some(auth.into());
        self
    }

    /// Set the default proxy; requests may override or disable it.
    #[cfg(feature = "proxy")]
    #[must_use]
    pub fn proxy(mut self, proxy: Proxy) -> Self {
        self.proxy = Some(proxy);
        self
    }

    /// Add a scheme-specific proxy used when no explicit proxy is configured.
    #[cfg(feature = "proxy")]
    #[must_use]
    pub fn environment_proxy(mut self, proxy: Proxy) -> Self {
        self.environment_proxies.push(proxy);
        self
    }

    /// Configure fallback proxies from an explicit environment snapshot.
    /// Process proxy variables are not read implicitly.
    ///
    /// # Errors
    ///
    /// Returns [`crate::error::Error::InvalidProxyUrl`] for invalid proxy settings.
    #[cfg(feature = "proxy")]
    pub fn proxy_environment(
        mut self,
        env: &crate::proxy::ProxyEnvironment,
    ) -> crate::error::Result<Self> {
        for proxy in env.client_proxies()? {
            self.environment_proxies.push(proxy);
        }
        Ok(self)
    }

    /// Set URL patterns that bypass the default proxy.
    #[cfg(feature = "proxy")]
    #[must_use]
    pub fn no_proxy(mut self, no_proxy: crate::proxy::NoProxy) -> Self {
        if let Some(proxy) = self.proxy.take() {
            self.proxy = Some(proxy.no_proxy(no_proxy));
        }
        self
    }

    /// Set the TLS configuration used for client connections.
    #[cfg(feature = "tls-rustls")]
    #[must_use]
    pub fn tls_config(mut self, config: crate::tls::TlsConfig) -> Self {
        self.tls_config = Some(config);
        self
    }

    /// Enable or disable certificate verification, retaining other TLS settings.
    #[cfg(feature = "tls-rustls")]
    #[must_use]
    pub fn danger_accept_invalid_certs(mut self, accept: bool) -> Self {
        let config = self.tls_config.take().unwrap_or_default();
        self.tls_config = Some(config.danger_accept_invalid_certs(accept));
        self
    }

    /// Enable or disable automatic response decompression.
    /// Decoded responses omit `Content-Encoding` and `Content-Length`.
    #[must_use]
    pub fn automatic_decompression(mut self, enabled: bool) -> Self {
        self.automatic_decompression = Some(enabled);
        self
    }

    /// Set the maximum decoded response body size.
    /// The limit also applies to identity and streaming bodies.
    /// Exceeding it returns [`Error::DecodedBodyTooLarge`].
    #[must_use]
    pub fn max_decoded_body_size(mut self, max: usize) -> Self {
        self.max_decoded_body_size = Some(max);
        self
    }

    /// Set the maximum decoded-to-compressed body-size ratio.
    ///
    /// # Panics
    ///
    /// Panics if `ratio` is nonfinite or not positive.
    #[must_use]
    pub fn max_decompression_ratio(mut self, ratio: f64) -> Self {
        assert!(
            ratio.is_finite() && ratio > 0.0,
            "max_decompression_ratio must be finite and positive, got {ratio}"
        );
        self.max_decompression_ratio = Some(ratio);
        self
    }

    /// Set the policy for retrying eligible failed requests.
    #[cfg(feature = "logical-retry")]
    #[must_use]
    pub fn retry(mut self, policy: RetryPolicy) -> Self {
        self.retry = Some(policy);
        self
    }

    /// Control Hyper's retry of unusable reused idle connections.
    /// This is separate from the explicit [`RetryPolicy`].
    #[must_use]
    pub fn retry_canceled_requests(mut self, enabled: bool) -> Self {
        self.retry_canceled_requests = enabled;
        self
    }

    /// Install a caller-owned raw-stream dialer.
    /// Eggfetch retains HTTP framing, TLS, redirects, retries, and body handling.
    /// Incompatible route combinations fail closed before network I/O.
    #[cfg(feature = "advanced-routing")]
    #[must_use]
    pub fn dialer<D>(mut self, dialer: D) -> Self
    where
        D: Dialer,
    {
        self.dialer = Some(Arc::new(dialer));
        self
    }

    /// Install a caller-owned datagram dialer for HTTP/3 routes.
    /// It supplies a datagram carrier; Eggfetch retains QUIC and TLS handling.
    /// Failed routes never fall back to opening a direct UDP socket.
    #[cfg(feature = "http3")]
    #[must_use]
    pub fn datagram_dialer<D>(mut self, dialer: D) -> Self
    where
        D: crate::transport::datagram::DatagramDialer,
    {
        self.datagram_dialer = Some(Arc::new(dialer));
        self
    }

    /// Set shared limits for live Hyper connections, including idle ones.
    /// This is separate from logical request limits in [`PoolConfig`].
    #[must_use]
    pub fn physical_connection_policy(mut self, policy: PhysicalConnectionPolicy) -> Self {
        self.physical_connection_policy = policy;
        self
    }

    /// Set established-transport read/write inactivity timeouts.
    /// These are separate from request [`Timeout`] settings.
    #[must_use]
    pub fn transport_io_timeout(mut self, timeout: TransportIoTimeout) -> Self {
        self.transport_io_timeout = timeout;
        self
    }

    /// Set which HTTP protocol versions the client may negotiate.
    /// Without HTTP/2 support, HTTP/2 policies use HTTP/1 only.
    #[must_use]
    pub fn http_version_policy(mut self, policy: HttpVersionPolicy) -> Self {
        self.http_version_policy = policy;
        self
    }

    /// Allow learned HTTPS Alt-Svc HTTP/3 discovery independently of TCP ALPN.
    ///
    /// Disabled by default; strict H2/H3 policies are unchanged.
    #[must_use]
    pub fn http3_discovery(mut self, enabled: bool) -> Self {
        self.http3_discovery = enabled;
        self
    }

    /// Bind direct outbound sockets to a local address before connecting.
    #[cfg(feature = "advanced-routing")]
    #[must_use]
    pub fn local_address(mut self, addr: std::net::SocketAddr) -> Self {
        let config = self.direct_connector_config.get_or_insert_with(|| {
            crate::transport::direct_connector::DirectConnectorConfig {
                local_address: None,
                socket_options: Vec::new(),
            }
        });
        config.local_address = Some(addr);
        self
    }

    /// Set TCP socket options, applied before connecting.
    /// Unrecognized options produce a connection error.
    #[cfg(feature = "advanced-routing")]
    #[must_use]
    pub fn socket_options(
        mut self,
        options: Vec<crate::transport::direct_connector::SocketOption>,
    ) -> Self {
        let config = self.direct_connector_config.get_or_insert_with(|| {
            crate::transport::direct_connector::DirectConnectorConfig {
                local_address: None,
                socket_options: Vec::new(),
            }
        });
        config.socket_options = options;
        self
    }

    /// Route requests through a Unix domain socket path.
    /// The URI retains HTTP semantics; non-Unix builds return an error.
    #[cfg(feature = "advanced-routing")]
    #[must_use]
    pub fn uds_path(mut self, path: String) -> Self {
        self.uds_path = Some(path);
        self
    }

    /// Build a client from the configured settings.
    ///
    /// Native system roots are preferred. If the platform root store is
    /// unavailable, the client falls back to the packaged Mozilla root set
    /// while retaining certificate and hostname verification.
    #[must_use]
    #[allow(
        clippy::too_many_lines,
        reason = "client assembly initializes every feature-gated transport client and cache in one place; splitting the remaining cfg-gated blocks would scatter initialization order"
    )]
    pub fn build(mut self) -> Client {
        #[cfg(any(
            feature = "transport-http1",
            feature = "transport-http2",
            feature = "advanced-routing"
        ))]
        let enabler =
            crate::http_version::HttpVersionPolicyEnabler::from_policy(self.http_version_policy);
        let transport_metrics = Arc::new(crate::transport::metrics::TransportMetrics::new());
        let pool_config =
            resolve_pool_config(std::mem::take(&mut self.pool_config), self.limits.take());
        #[cfg(any(
            feature = "transport-http1",
            feature = "transport-http2",
            feature = "advanced-routing"
        ))]
        let connect_timeout = self.timeout.as_ref().and_then(|timeout| timeout.connect);
        #[cfg(any(
            feature = "transport-http1",
            feature = "transport-http2",
            feature = "advanced-routing"
        ))]
        let lifecycle = Arc::new(LifecycleConfig::from_policy(
            self.physical_connection_policy,
            self.transport_io_timeout,
            transport_metrics.clone(),
        ));
        #[cfg(any(
            feature = "transport-http1",
            feature = "transport-http2",
            feature = "advanced-routing"
        ))]
        let persistent_policy = HyperClientPolicy::new(
            self.retry_canceled_requests,
            pool_config.idle_timeout,
            pool_config.effective_max_idle_per_host(),
            enabler,
        );

        let automatic_decompression = self.automatic_decompression.unwrap_or(true);

        #[cfg(feature = "tls-rustls")]
        let (hyper_client, tls_config_error) = build_tls_hyper_client(
            self.tls_config.as_ref(),
            self.http_version_policy,
            enabler,
            connect_timeout,
            persistent_policy,
            &lifecycle,
        );
        #[cfg(all(
            not(feature = "tls-rustls"),
            any(feature = "transport-http1", feature = "transport-http2")
        ))]
        let hyper_client = build_cleartext_hyper_client(
            self.http_version_policy,
            enabler,
            connect_timeout,
            persistent_policy,
            &lifecycle,
        );

        #[cfg(feature = "http3")]
        let h3_connector = build_h3_connector(
            self.tls_config.clone(),
            &pool_config,
            Some(transport_metrics.clone()),
            self.datagram_dialer.clone(),
            enabler,
            self.h3_discovery_enabled(),
        );

        #[cfg(feature = "advanced-routing")]
        let stored_direct_config = self.direct_connector_config.clone();
        #[cfg(feature = "advanced-routing")]
        let direct_client = build_direct_route_client(
            self.direct_connector_config.take(),
            #[cfg(feature = "tls-rustls")]
            self.tls_config.as_ref(),
            enabler,
            &transport_metrics,
            persistent_policy,
            connect_timeout,
            &lifecycle,
        );

        // Keep the configured path read on non-Unix targets.
        #[cfg(all(not(unix), feature = "advanced-routing"))]
        let _ = &self.uds_path;

        #[cfg(all(unix, feature = "advanced-routing"))]
        let uds_client = build_uds_route_client(
            self.uds_path.clone(),
            #[cfg(feature = "tls-rustls")]
            self.tls_config.as_ref(),
            enabler,
            &transport_metrics,
            persistent_policy,
            connect_timeout,
            &lifecycle,
        );

        #[cfg(feature = "advanced-routing")]
        let custom_client = build_custom_route_client(
            self.dialer.clone(),
            #[cfg(feature = "tls-rustls")]
            self.tls_config.as_ref(),
            enabler,
            persistent_policy,
            connect_timeout,
            &lifecycle,
        );

        let config = self.into_config(automatic_decompression);
        let pool = Pool::new(pool_config);

        Client {
            inner: Arc::new(ClientInner {
                #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
                hyper_client,
                #[cfg(feature = "advanced-routing")]
                custom_client,
                #[cfg(feature = "tls-rustls")]
                tls_config_error,
                #[cfg(feature = "advanced-routing")]
                direct_client,
                #[cfg(feature = "advanced-routing")]
                direct_connector_config: stored_direct_config,
                #[cfg(feature = "advanced-routing")]
                sni_clients: Mutex::new(BoundedClientCache::new(SNI_CLIENT_CACHE_MAX_ENTRIES)),
                #[cfg(feature = "advanced-routing")]
                sni_custom_clients: Mutex::new(BoundedClientCache::new(
                    SNI_CLIENT_CACHE_MAX_ENTRIES,
                )),
                #[cfg(feature = "advanced-routing")]
                resolved_clients: Mutex::new(BoundedClientCache::new(
                    RESOLVED_CLIENT_CACHE_MAX_ENTRIES,
                )),
                #[cfg(all(unix, feature = "advanced-routing"))]
                uds_client,
                #[cfg(feature = "proxy")]
                socks_clients: Mutex::new(BoundedClientCache::new(SOCKS_CLIENT_CACHE_MAX_ENTRIES)),
                #[cfg(feature = "proxy")]
                forward_clients: Mutex::new(BoundedClientCache::new(
                    FORWARD_CLIENT_CACHE_MAX_ENTRIES,
                )),
                #[cfg(feature = "proxy")]
                connect_clients: Mutex::new(BoundedClientCache::new(
                    CONNECT_CLIENT_CACHE_MAX_ENTRIES,
                )),
                config,
                pool,
                transport_metrics,
                #[cfg(any(
                    feature = "transport-http1",
                    feature = "transport-http2",
                    feature = "advanced-routing"
                ))]
                lifecycle,
                #[cfg(feature = "http3")]
                h3_connector,
                #[cfg(feature = "http3")]
                alt_svc_state: Arc::new(crate::transport::alt_svc::AltSvcState::new()),
            }),
        }
    }

    #[cfg(feature = "http3")]
    fn h3_discovery_enabled(&self) -> bool {
        matches!(
            self.http_version_policy,
            HttpVersionPolicy::Auto { allow_http3: true }
        ) || (self.http3_discovery
            && matches!(
                self.http_version_policy,
                HttpVersionPolicy::Http1Only | HttpVersionPolicy::Auto { .. }
            ))
    }

    fn into_config(self, automatic_decompression: bool) -> ClientConfig {
        #[cfg(feature = "http3")]
        let h3_discovery_enabled = self.h3_discovery_enabled();
        #[cfg(not(feature = "http3"))]
        let _ = self.http3_discovery;
        ClientConfig {
            default_headers: self.default_headers,
            user_agent: self.user_agent,
            timeout: self.timeout,
            #[cfg(feature = "redirects")]
            redirect: self.redirect,
            auth: self.auth,
            #[cfg(feature = "cookies")]
            cookie_jar: self.cookie_jar.unwrap_or_default(),
            automatic_decompression,
            max_decoded_body_size: self.max_decoded_body_size,
            max_decompression_ratio: self.max_decompression_ratio,
            #[cfg(feature = "proxy")]
            proxy: self.proxy,
            #[cfg(feature = "proxy")]
            environment_proxies: self.environment_proxies,
            #[cfg(feature = "tls-rustls")]
            tls_config: self.tls_config,
            #[cfg(feature = "logical-retry")]
            retry: self.retry,
            retry_canceled_requests: self.retry_canceled_requests,
            #[cfg(feature = "advanced-routing")]
            dialer: self.dialer,
            #[cfg(feature = "advanced-routing")]
            uds_configured: self.uds_path.is_some(),
            http_version_policy: self.http_version_policy,
            #[cfg(feature = "http3")]
            h3_discovery_enabled: if h3_discovery_enabled {
                config::H3Discovery::Enabled
            } else {
                config::H3Discovery::Disabled
            },
        }
    }
}

#[cfg(feature = "tls-rustls")]
fn build_tls_hyper_client(
    tls_config: Option<&crate::tls::TlsConfig>,
    http_version_policy: HttpVersionPolicy,
    enabler: crate::http_version::HttpVersionPolicyEnabler,
    connect_timeout: Option<Duration>,
    persistent_policy: HyperClientPolicy,
    lifecycle: &Arc<LifecycleConfig>,
) -> (Option<crate::transport::TimeoutHyperClient>, Option<String>) {
    let tls_config_result = crate::tls::rustls_config_for(tls_config);
    let tls_config_error = tls_config_result
        .as_ref()
        .err()
        .map(|error| format!("failed to build TLS config: {error}"));
    // HTTP/3-only needs no Hyper client; automatic H3 needs both routes.
    let hyper_client = if matches!(http_version_policy, crate::HttpVersionPolicy::Http3Only)
        || tls_config_error.is_some()
    {
        None
    } else if let Ok(rc) = tls_config_result {
        let https = build_standard_connector(rc, enabler);
        Some(persistent_policy.build(https, connect_timeout, lifecycle))
    } else {
        None
    };
    (hyper_client, tls_config_error)
}

#[cfg(all(
    not(feature = "tls-rustls"),
    any(feature = "transport-http1", feature = "transport-http2")
))]
fn build_cleartext_hyper_client(
    http_version_policy: HttpVersionPolicy,
    enabler: crate::http_version::HttpVersionPolicyEnabler,
    connect_timeout: Option<Duration>,
    persistent_policy: HyperClientPolicy,
    lifecycle: &Arc<LifecycleConfig>,
) -> Option<crate::transport::TimeoutHyperClient> {
    if matches!(http_version_policy, crate::HttpVersionPolicy::Http3Only) {
        return None;
    }
    let connector = build_standard_connector(enabler);
    Some(persistent_policy.build(connector, connect_timeout, lifecycle))
}

#[cfg(feature = "http3")]
fn build_h3_connector(
    tls_config: Option<crate::tls::TlsConfig>,
    pool_config: &PoolConfig,
    metrics: Option<Arc<crate::transport::metrics::TransportMetrics>>,
    datagram_dialer: Option<Arc<dyn crate::transport::datagram::DatagramDialer>>,
    enabler: crate::http_version::HttpVersionPolicyEnabler,
    discovery_enabled: bool,
) -> Option<crate::transport::http3::H3Connector> {
    if !enabler.use_http3() && !discovery_enabled {
        return None;
    }
    Some(crate::transport::http3::H3Connector::with_datagram_route(
        tls_config,
        pool_config,
        metrics,
        datagram_dialer,
    ))
}

#[cfg(feature = "advanced-routing")]
fn build_direct_route_client(
    direct_connector_config: Option<crate::transport::direct_connector::DirectConnectorConfig>,
    #[cfg(feature = "tls-rustls")] tls_config: Option<&crate::tls::TlsConfig>,
    enabler: crate::http_version::HttpVersionPolicyEnabler,
    transport_metrics: &Arc<crate::transport::metrics::TransportMetrics>,
    persistent_policy: HyperClientPolicy,
    connect_timeout: Option<Duration>,
    lifecycle: &Arc<LifecycleConfig>,
) -> Option<crate::transport::TimeoutDirectClient> {
    let dc_config = direct_connector_config?;
    #[cfg(feature = "tls-rustls")]
    let tls_connector =
        crate::tls::rustls_config_with_alpn(tls_config, enabler, "failed to build TLS config")
            .ok()
            .map(|config| tokio_rustls::TlsConnector::from(Arc::new(config)));
    #[cfg(not(feature = "tls-rustls"))]
    let tls_connector = None;

    let connector = crate::transport::direct_connector::DirectConnector::with_metrics(
        dc_config,
        tls_connector,
        transport_metrics.clone(),
    );
    Some(persistent_policy.build(connector, connect_timeout, lifecycle))
}

#[cfg(all(unix, feature = "advanced-routing"))]
fn build_uds_route_client(
    uds_path: Option<String>,
    #[cfg(feature = "tls-rustls")] tls_config: Option<&crate::tls::TlsConfig>,
    enabler: crate::http_version::HttpVersionPolicyEnabler,
    transport_metrics: &Arc<crate::transport::metrics::TransportMetrics>,
    persistent_policy: HyperClientPolicy,
    connect_timeout: Option<Duration>,
    lifecycle: &Arc<LifecycleConfig>,
) -> Option<crate::transport::TimeoutUdsClient> {
    let path = uds_path?;
    #[cfg(feature = "tls-rustls")]
    let tls_connector =
        crate::tls::rustls_config_with_alpn(tls_config, enabler, "failed to build TLS config")
            .ok()
            .map(|config| tokio_rustls::TlsConnector::from(Arc::new(config)));
    #[cfg(not(feature = "tls-rustls"))]
    let tls_connector = None;
    let connector = crate::transport::uds::UdsConnector::with_metrics(
        path,
        tls_connector,
        transport_metrics.clone(),
    );
    Some(persistent_policy.build(connector, connect_timeout, lifecycle))
}

#[cfg(feature = "advanced-routing")]
fn build_custom_route_client(
    dialer: Option<Arc<dyn Dialer>>,
    #[cfg(feature = "tls-rustls")] tls_config: Option<&crate::tls::TlsConfig>,
    enabler: crate::http_version::HttpVersionPolicyEnabler,
    persistent_policy: HyperClientPolicy,
    connect_timeout: Option<Duration>,
    lifecycle: &Arc<LifecycleConfig>,
) -> Option<crate::transport::TimeoutCustomClient> {
    let dialer = dialer?;
    #[cfg(feature = "tls-rustls")]
    let custom_config = match crate::tls::rustls_config_for(tls_config) {
        Ok(config) => Some(config),
        Err(e) => {
            #[cfg(feature = "tracing")]
            tracing::warn!("eggfetch: custom-route TLS config failed: {e}");
            #[cfg(not(feature = "tracing"))]
            let _ = &e;
            None
        }
    };
    #[cfg(not(feature = "tls-rustls"))]
    let custom_config = Some(());

    custom_config.and_then(|custom_config| {
        let connector = match build_custom_connector(custom_config, dialer, enabler, None) {
            Ok(connector) => connector,
            Err(e) => {
                #[cfg(feature = "tracing")]
                tracing::warn!("eggfetch: custom connector build failed: {e}");
                #[cfg(not(feature = "tracing"))]
                let _ = &e;
                return None;
            }
        };
        Some(persistent_policy.build(connector, connect_timeout, lifecycle))
    })
}

fn resolve_pool_config(mut pool_config: PoolConfig, limits: Option<Limits>) -> PoolConfig {
    if let Some(limits) = limits {
        let limits: PoolConfig = limits.into();
        pool_config.max_connections = limits.max_connections.or(pool_config.max_connections);
        pool_config.max_connections_per_host = limits
            .max_connections_per_host
            .or(pool_config.max_connections_per_host);
        pool_config.max_in_flight_requests = limits
            .max_in_flight_requests
            .or(pool_config.max_in_flight_requests);
        pool_config.max_in_flight_requests_per_origin = limits
            .max_in_flight_requests_per_origin
            .or(pool_config.max_in_flight_requests_per_origin);
        pool_config.max_idle_connections = limits
            .max_idle_connections
            .or(pool_config.max_idle_connections);
        pool_config.max_idle_connections_per_host = limits
            .max_idle_connections_per_host
            .or(pool_config.max_idle_connections_per_host);
        pool_config.idle_timeout = limits.idle_timeout.or(pool_config.idle_timeout);
    }
    pool_config
}

#[cfg(feature = "high-level-url")]
fn parse_url(url_str: &str) -> Result<url::Url> {
    // Avoid echoing raw URL input, which may contain credentials.
    let url = url::Url::parse(url_str).map_err(|e| Error::InvalidUrl(e.to_string()))?;
    if !url.username().is_empty() || url.password().is_some() {
        // Reject URL credentials to keep auth explicit and avoid leaks.
        return Err(Error::InvalidUrl(
            "URL userinfo is not supported; configure authentication explicitly".into(),
        ));
    }
    match url.scheme() {
        "http" | "https" => Ok(url),
        other => Err(Error::Unsupported(format!(
            "URL scheme '{other}' is not supported; use http or https"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "proxy")]
    use crate::proxy::ProxyAuth;
    use bytes::Bytes;
    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    use hyper_util::rt::TokioExecutor;
    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    use std::future::{ready, Ready};
    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    use std::net::SocketAddr;
    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    use std::task::{Context, Poll};
    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    use tower_service::Service;

    #[test]
    fn client_constructs() {
        let _client = Client::new();
    }

    #[test]
    fn client_config_debug_redacts_secrets() {
        let mut config = ClientConfig::default();
        config
            .default_headers
            .insert("authorization", "Bearer header-secret-token")
            .unwrap();
        #[cfg(feature = "cookies")]
        config
            .cookie_jar
            .set_default_cookie("session".to_owned(), "jar-secret-token".to_owned())
            .expect("valid test cookie");
        let debug = format!("{config:?}");
        assert!(
            !debug.contains("header-secret-token"),
            "ClientConfig Debug must not leak header secrets: {debug}"
        );
        #[cfg(feature = "cookies")]
        assert!(
            !debug.contains("jar-secret-token"),
            "ClientConfig Debug must not leak jar secrets: {debug}"
        );
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn client_default() {
        let _client = Client::default();
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn client_builder() {
        let _client = Client::builder().user_agent("test-agent").build();
    }

    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    #[cfg(feature = "high-level-url")]
    #[tokio::test]
    async fn standard_connector_preserves_resolver_failure_for_detailed_mapping() {
        #[derive(Clone, Copy)]
        struct FailingResolver;

        impl Service<hyper_util::client::legacy::connect::dns::Name> for FailingResolver {
            type Response = std::vec::IntoIter<SocketAddr>;
            type Error = std::io::Error;
            type Future = Ready<std::result::Result<Self::Response, Self::Error>>;

            fn poll_ready(
                &mut self,
                _: &mut Context<'_>,
            ) -> Poll<std::result::Result<(), Self::Error>> {
                Poll::Ready(Ok(()))
            }

            fn call(&mut self, _: hyper_util::client::legacy::connect::dns::Name) -> Self::Future {
                ready(Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "synthetic standard resolver failure",
                )))
            }
        }

        let enabler = crate::http_version::HttpVersionPolicyEnabler::from_policy(
            HttpVersionPolicy::Http1Only,
        );
        #[cfg(feature = "tls-rustls")]
        let connector = build_standard_connector_with_resolver(
            rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth(),
            enabler,
            FailingResolver,
        );
        #[cfg(not(feature = "tls-rustls"))]
        let connector = build_standard_connector_with_resolver(FailingResolver, enabler);

        let client =
            hyper_util::client::legacy::Client::builder(TokioExecutor::new()).build(connector);
        #[cfg(feature = "tls-rustls")]
        let uri = "https://synthetic.example/";
        #[cfg(not(feature = "tls-rustls"))]
        let uri = "http://synthetic.example/";
        let request = http::Request::get(uri)
            .body(http_body_util::Empty::<Bytes>::new())
            .expect("synthetic request is valid");
        let error = client
            .request(request)
            .await
            .expect_err("synthetic resolver should fail");
        let context = crate::error::RequestFailureContext::new();
        let mapped = crate::transport::direct::map_send_error_with_context(error, Some(&context));

        assert_eq!(mapped.kind(), "hyper_client");
        let failure = crate::error::RequestFailure::from_context(mapped, &context);
        assert_eq!(
            failure.network_failure_kind(),
            Some(crate::error::NetworkFailureKind::Dns)
        );
    }

    #[test]
    fn client_builder_merge_timeout_preserves_other_phases() {
        // Phase-specific setters must preserve omitted timeout values.
        let client = Client::builder()
            .timeout(Timeout::from_secs(30))
            .merge_timeout(
                Timeout::builder()
                    .connect(std::time::Duration::from_secs(5))
                    .build(),
            )
            .merge_timeout(
                Timeout::builder()
                    .read(std::time::Duration::from_secs(10))
                    .build(),
            )
            .build();

        let timeout = client.inner.config.timeout.expect("timeout configured");
        let d = |secs: u64| std::time::Duration::from_secs(secs);
        assert_eq!(timeout.connect, Some(d(5)), "last connect wins");
        assert_eq!(timeout.read, Some(d(10)), "last read wins");
        assert_eq!(
            timeout.write,
            Some(d(30)),
            "unset phases keep earlier values"
        );
        assert_eq!(timeout.pool, Some(d(30)));
    }

    #[test]
    fn client_builder_merge_timeout_without_prior_config() {
        let client = Client::builder()
            .merge_timeout(
                Timeout::builder()
                    .connect(std::time::Duration::from_secs(5))
                    .build(),
            )
            .build();

        let timeout = client.inner.config.timeout.expect("timeout configured");
        assert_eq!(timeout.connect, Some(std::time::Duration::from_secs(5)));
        assert_eq!(timeout.read, None);
    }

    #[cfg(any(feature = "proxy", feature = "http3"))]
    #[test]
    fn client_builder_danger_accept_invalid_certs_preserves_tls_config() {
        let client = Client::builder()
            .tls_config(crate::tls::TlsConfig::builder().sni(false).build())
            .danger_accept_invalid_certs(true)
            .build();
        let tls = client
            .inner
            .config
            .tls_config
            .as_ref()
            .expect("TLS config should be retained");
        assert!(!tls.sni_enabled());
        assert!(!tls.verify_certificate());
        assert!(!tls.verify_hostname());
    }

    #[test]
    #[cfg(feature = "tls-rustls")]
    fn tls_root_store_paths_construct() {
        let enabler =
            crate::http_version::HttpVersionPolicyEnabler::from_policy(HttpVersionPolicy::Auto {
                allow_http3: false,
            });
        let config = crate::tls::TlsConfig::default()
            .build_rustls_config()
            .expect("default TLS policy builds");
        let _ = build_standard_connector(config, enabler);
    }

    #[test]
    fn client_builder_http1_only() {
        let client = Client::builder()
            .http_version_policy(HttpVersionPolicy::Http1Only)
            .build();
        assert_eq!(
            client.inner.config.http_version_policy,
            HttpVersionPolicy::Http1Only
        );
    }

    #[test]
    fn client_builder_http2_auto() {
        let client = Client::builder()
            .http_version_policy(HttpVersionPolicy::Auto { allow_http3: false })
            .build();
        assert_eq!(
            client.inner.config.http_version_policy,
            HttpVersionPolicy::Auto { allow_http3: false }
        );
    }

    #[test]
    #[cfg(feature = "transport-http2")]
    fn client_builder_http2_only() {
        let client = Client::builder()
            .http_version_policy(HttpVersionPolicy::Http2Only)
            .build();
        assert_eq!(
            client.inner.config.http_version_policy,
            HttpVersionPolicy::Http2Only
        );
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn connector_builds_for_all_policies() {
        for policy in [
            HttpVersionPolicy::Http1Only,
            HttpVersionPolicy::Auto { allow_http3: false },
            #[cfg(feature = "transport-http2")]
            HttpVersionPolicy::Http2Only,
            #[cfg(feature = "http3")]
            HttpVersionPolicy::Http3Only,
        ] {
            let enabler = crate::http_version::HttpVersionPolicyEnabler::from_policy(policy);
            if !enabler.use_http3() {
                #[cfg(feature = "tls-rustls")]
                let config = crate::tls::TlsConfig::default()
                    .build_rustls_config()
                    .expect("default TLS policy builds");
                #[cfg(feature = "tls-rustls")]
                let _ = build_standard_connector(config, enabler);
            }
        }
    }

    #[cfg(feature = "http3")]
    #[test]
    fn independent_discovery_preserves_strict_policies_and_tcp_alpn() {
        use crate::http_version::HttpVersionPolicyEnabler;
        for (policy, discover, has_h3) in [
            (HttpVersionPolicy::Http1Only, false, false),
            (HttpVersionPolicy::Http1Only, true, true),
            (HttpVersionPolicy::Http2Only, true, false),
            (HttpVersionPolicy::Http3Only, false, true),
            (HttpVersionPolicy::Http3Only, true, true),
            (HttpVersionPolicy::Auto { allow_http3: true }, false, true),
        ] {
            let client = Client::builder()
                .http_version_policy(policy)
                .http3_discovery(discover)
                .build();
            assert_eq!(client.inner.config.http_version_policy, policy);
            assert_eq!(client.inner.h3_connector.is_some(), has_h3);
            if policy == HttpVersionPolicy::Http1Only {
                let enabler =
                    HttpVersionPolicyEnabler::from_policy(client.inner.config.http_version_policy);
                assert!(enabler.enable_http1());
                assert!(!enabler.enable_http2());
            }
        }
    }

    #[cfg(feature = "transport-http2")]
    #[cfg(feature = "high-level-url")]
    #[test]
    fn custom_connector_alpn_matches_http_version_policy() {
        let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
        let h2_only = configure_tls_alpn(
            config.clone(),
            crate::http_version::HttpVersionPolicyEnabler::from_policy(
                HttpVersionPolicy::Http2Only,
            ),
        );
        assert_eq!(h2_only.alpn_protocols, vec![b"h2".to_vec()]);

        let auto = configure_tls_alpn(
            config,
            crate::http_version::HttpVersionPolicyEnabler::from_policy(HttpVersionPolicy::Auto {
                allow_http3: false,
            }),
        );
        assert_eq!(
            auto.alpn_protocols,
            vec![b"h2".to_vec(), b"http/1.1".to_vec()]
        );
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn parse_valid_urls() {
        assert!(parse_url("https://example.com").is_ok());
        assert!(parse_url("http://localhost:8080").is_ok());
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn parse_invalid_schemes() {
        assert!(parse_url("ftp://example.com").is_err());
        assert!(parse_url("file:///tmp/test").is_err());
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn parse_invalid_urls() {
        assert!(parse_url("not a url").is_err());
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn get_request_builder() {
        let client = Client::new();
        let builder = client.get("https://example.com").unwrap();
        let req = builder.build().unwrap();
        assert_eq!(*req.method(), Method::GET);
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn hyper_canceled_request_retry_defaults_on_and_is_independently_configurable() {
        assert!(Client::new().inner.config.retry_canceled_requests);
        let strict = Client::builder().retry_canceled_requests(false).build();
        assert!(!strict.inner.config.retry_canceled_requests);
        #[cfg(feature = "logical-retry")]
        assert!(strict.inner.config.retry.is_none());
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn physical_policy_and_transport_io_timeout_are_separate_from_logical_pooling() {
        let client = Client::builder()
            .physical_connection_policy(PhysicalConnectionPolicy {
                max_live: Some(2),
                admission_timeout: Some(Duration::from_secs(1)),
            })
            .transport_io_timeout(TransportIoTimeout {
                read: Some(Duration::from_secs(2)),
                write: Some(Duration::from_secs(3)),
            })
            .build();
        assert_eq!(
            client.inner.lifecycle.admission_timeout,
            Some(Duration::from_secs(1))
        );
        assert_eq!(
            client.inner.lifecycle.io_timeout.read,
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            client.inner.lifecycle.io_timeout.write,
            Some(Duration::from_secs(3))
        );
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn apply_content_length_empty_body() {
        let headers = Headers::new();
        let body = crate::body::RequestBody::Empty;
        let out = crate::pipeline::apply_content_length(headers, &body).unwrap();
        assert_eq!(out.get("content-length").unwrap().to_str().unwrap(), "0");
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn apply_content_length_bytes_body() {
        let headers = Headers::new();
        let body = crate::body::RequestBody::from(Bytes::from("hello"));
        let out = crate::pipeline::apply_content_length(headers, &body).unwrap();
        assert_eq!(out.get("content-length").unwrap().to_str().unwrap(), "5");
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn apply_content_length_stream_known() {
        let headers = Headers::new();
        let stream = futures_util::stream::empty::<Result<Bytes>>();
        let body = crate::body::RequestBody::from_stream(stream, Some(7));
        let out = crate::pipeline::apply_content_length(headers, &body).unwrap();
        assert_eq!(out.get("content-length").unwrap().to_str().unwrap(), "7");
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn apply_content_length_stream_unknown() {
        let headers = Headers::new();
        let stream = futures_util::stream::empty::<Result<Bytes>>();
        let body = crate::body::RequestBody::from_stream(stream, None);
        let out = crate::pipeline::apply_content_length(headers, &body).unwrap();
        assert!(out.get("content-length").is_none());
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn apply_content_length_user_matches() {
        let mut headers = Headers::new();
        headers.insert("content-length", "5").unwrap();
        let body = crate::body::RequestBody::from(Bytes::from("hello"));
        let out = crate::pipeline::apply_content_length(headers, &body).unwrap();
        assert_eq!(out.get("content-length").unwrap().to_str().unwrap(), "5");
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn apply_content_length_user_mismatch_errors() {
        let mut headers = Headers::new();
        headers.insert("content-length", "10").unwrap();
        let body = crate::body::RequestBody::from(Bytes::from("hello"));
        let err = crate::pipeline::apply_content_length(headers, &body).unwrap_err();
        assert_eq!(err.kind(), "request_build");
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn apply_content_length_rejects_invalid_value() {
        let mut headers = Headers::new();
        headers.insert("content-length", "not-a-number").unwrap();
        let body = crate::body::RequestBody::from(Bytes::from("hello"));
        let err = crate::pipeline::apply_content_length(headers, &body).unwrap_err();
        assert_eq!(err.kind(), "invalid_header_value");
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn apply_content_length_rejects_unknown_stream_override() {
        let mut headers = Headers::new();
        headers.insert("content-length", "5").unwrap();
        let stream = futures_util::stream::empty::<Result<Bytes>>();
        let body = crate::body::RequestBody::from_stream(stream, None);
        let err = crate::pipeline::apply_content_length(headers, &body).unwrap_err();
        assert_eq!(err.kind(), "request_build");
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn parse_url_rejects_userinfo_without_echoing_credentials() {
        let err = parse_url("https://user:secret@example.com").unwrap_err();
        assert_eq!(err.kind(), "invalid_url");
        assert!(!err.to_string().contains("secret"));
    }

    #[cfg(feature = "proxy")]
    #[cfg(feature = "high-level-url")]
    #[tokio::test]
    async fn proxy_auth_conflict_with_header() {
        let proxy = Proxy::all("http://proxy.example:8080")
            .unwrap()
            .auth(ProxyAuth::basic("user", "pass").unwrap());
        let client = Client::builder().proxy(proxy).build();
        let request = client
            .get("http://destination.example")
            .unwrap()
            .header("proxy-authorization", "Basic dXNlcjpwYXNz")
            .build()
            .unwrap();
        let err = client.send(request).await.unwrap_err();
        assert_eq!(err.kind(), "conflicting_auth");
        assert!(err.to_string().contains("Proxy-Authorization"));
    }

    #[cfg(feature = "proxy")]
    #[cfg(feature = "high-level-url")]
    #[tokio::test]
    async fn proxy_auth_no_conflict_without_header() {
        let proxy = Proxy::all("http://proxy.example:8080")
            .unwrap()
            .auth(ProxyAuth::basic("user", "pass").unwrap());
        let client = Client::builder().proxy(proxy).build();
        let request = client
            .get("http://destination.example")
            .unwrap()
            .build()
            .unwrap();
        let err = client.send(request).await.unwrap_err();
        assert_ne!(err.kind(), "conflicting_auth");
    }

    #[cfg(feature = "proxy")]
    #[cfg(feature = "high-level-url")]
    #[tokio::test]
    async fn proxy_auth_no_conflict_with_header_only() {
        let proxy = Proxy::all("http://proxy.example:8080").unwrap();
        let client = Client::builder().proxy(proxy).build();
        let request = client
            .get("http://destination.example")
            .unwrap()
            .header("proxy-authorization", "Basic dXNlcjpwYXNz")
            .build()
            .unwrap();
        let err = client.send(request).await.unwrap_err();
        assert_ne!(err.kind(), "conflicting_auth");
    }

    #[cfg(feature = "advanced-routing")]
    #[cfg(feature = "high-level-url")]
    #[test]
    fn resolved_route_key_matrix() {
        use crate::transport_hints::ResolvedTarget;

        let origin = url::Url::parse("http://origin.example/").unwrap();
        let target: ResolvedTarget =
            ResolvedTarget::new(["127.0.0.1:80".parse::<SocketAddr>().unwrap()]).unwrap();
        let base = ResolvedRouteKey::new(&origin, &target, None);
        let same = ResolvedRouteKey::new(&origin, &target, None);
        assert!(
            base == same,
            "same origin + same ordered addresses + same SNI must reuse"
        );

        let with_path = url::Url::parse("http://origin.example/a?b=1#f").unwrap();
        let other_path = url::Url::parse("http://origin.example/other").unwrap();
        assert!(
            ResolvedRouteKey::new(&with_path, &target, None)
                == ResolvedRouteKey::new(&other_path, &target, None),
            "path/query/fragment must not fragment resolved identity"
        );
        let explicit_default = url::Url::parse("http://origin.example:80/").unwrap();
        assert!(
            ResolvedRouteKey::new(&origin, &target, None)
                == ResolvedRouteKey::new(&explicit_default, &target, None),
            "explicit default port must reuse"
        );

        let https = url::Url::parse("https://origin.example/").unwrap();
        let https_target: ResolvedTarget =
            ResolvedTarget::new(["127.0.0.1:443".parse::<SocketAddr>().unwrap()]).unwrap();
        assert!(
            base != ResolvedRouteKey::new(&https, &https_target, None),
            "scheme change must fragment resolved identity"
        );

        let other_host = url::Url::parse("http://other.example/").unwrap();
        assert!(
            base != ResolvedRouteKey::new(&other_host, &target, None),
            "host change must fragment resolved identity"
        );

        let other_port = url::Url::parse("http://origin.example:8080/").unwrap();
        let other_port_target: ResolvedTarget =
            ResolvedTarget::new(["127.0.0.1:8080".parse::<SocketAddr>().unwrap()]).unwrap();
        assert!(
            base != ResolvedRouteKey::new(&other_port, &other_port_target, None),
            "effective port change must fragment resolved identity"
        );

        let other_addr: ResolvedTarget =
            ResolvedTarget::new(["127.0.0.2:80".parse::<SocketAddr>().unwrap()]).unwrap();
        assert!(
            base != ResolvedRouteKey::new(&origin, &other_addr, None),
            "address change must fragment resolved identity"
        );

        let ordered: ResolvedTarget = ResolvedTarget::new([
            "127.0.0.1:80".parse::<SocketAddr>().unwrap(),
            "127.0.0.2:80".parse::<SocketAddr>().unwrap(),
        ])
        .unwrap();
        let reordered: ResolvedTarget = ResolvedTarget::new([
            "127.0.0.2:80".parse::<SocketAddr>().unwrap(),
            "127.0.0.1:80".parse::<SocketAddr>().unwrap(),
        ])
        .unwrap();
        assert!(
            ResolvedRouteKey::new(&origin, &ordered, None)
                != ResolvedRouteKey::new(&origin, &reordered, None),
            "address reorder must fragment resolved identity"
        );

        assert!(
            base != ResolvedRouteKey::new(&origin, &target, Some("sni.example")),
            "adding an SNI override must fragment resolved identity"
        );

        assert!(
            ResolvedRouteKey::new(&origin, &target, Some("a.example"))
                != ResolvedRouteKey::new(&origin, &target, Some("b.example")),
            "SNI override change must fragment resolved identity"
        );
        assert!(
            ResolvedRouteKey::new(&origin, &target, Some("a.example"))
                == ResolvedRouteKey::new(&origin, &target, Some("a.example")),
            "same SNI override must reuse"
        );
    }

    #[cfg(feature = "advanced-routing")]
    #[test]
    fn resolved_route_key_from_native_origin() {
        use crate::http_origin::HttpOrigin;
        use crate::transport_hints::ResolvedTarget;

        let uri: http::Uri = "http://origin.example/".parse().expect("valid URI");
        let origin = HttpOrigin::from_uri(&uri).expect("native origin parses");
        let target = ResolvedTarget::new(["127.0.0.1:80".parse::<SocketAddr>().unwrap()]).unwrap();
        let base = ResolvedRouteKey::from_origin(&origin, &target, None);
        let same = ResolvedRouteKey::from_origin(&origin, &target, None);
        assert!(
            base == same,
            "same native origin + addresses + SNI must reuse"
        );

        let explicit: http::Uri = "http://origin.example:80/a?b=1".parse().expect("valid URI");
        let explicit_origin = HttpOrigin::from_uri(&explicit).expect("origin parses");
        assert!(
            base == ResolvedRouteKey::from_origin(&explicit_origin, &target, None),
            "explicit default port must reuse"
        );

        let https: http::Uri = "https://origin.example/".parse().expect("valid URI");
        let https_origin = HttpOrigin::from_uri(&https).expect("origin parses");
        let https_target =
            ResolvedTarget::new(["127.0.0.1:443".parse::<SocketAddr>().unwrap()]).unwrap();
        assert!(
            base != ResolvedRouteKey::from_origin(&https_origin, &https_target, None),
            "scheme change must fragment resolved identity"
        );
        assert!(
            base != ResolvedRouteKey::from_origin(&origin, &target, Some("sni.example")),
            "SNI override must fragment resolved identity"
        );
    }

    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    #[cfg(feature = "high-level-url")]
    #[cfg(feature = "advanced-routing")]
    #[test]
    fn resolved_route_cache_is_bounded() {
        use crate::transport::hyper_client::{
            BoundedClientCache, RESOLVED_CLIENT_CACHE_MAX_ENTRIES,
        };
        use crate::transport_hints::ResolvedTarget;

        assert_eq!(
            RESOLVED_CLIENT_CACHE_MAX_ENTRIES, 64,
            "resolved-route cache uses the conservative 64-entry bound"
        );
        let mut cache: BoundedClientCache<ResolvedRouteKey, usize> =
            BoundedClientCache::new(RESOLVED_CLIENT_CACHE_MAX_ENTRIES);
        for index in 0..(RESOLVED_CLIENT_CACHE_MAX_ENTRIES + 16) {
            let origin =
                url::Url::parse(&format!("http://host-{index}.example/")).expect("valid URL");
            let target =
                ResolvedTarget::new(["127.0.0.1:80".parse::<SocketAddr>().expect("valid addr")])
                    .expect("non-empty");
            cache.insert(ResolvedRouteKey::new(&origin, &target, None), index);
            assert!(
                cache.len() <= RESOLVED_CLIENT_CACHE_MAX_ENTRIES,
                "insertion beyond capacity must not grow the cache"
            );
        }
        assert_eq!(cache.len(), RESOLVED_CLIENT_CACHE_MAX_ENTRIES);
    }
}
