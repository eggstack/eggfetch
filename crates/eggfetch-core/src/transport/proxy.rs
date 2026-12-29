//! Proxy request handling for HTTP and HTTPS destinations.

use bytes::Bytes;

use crate::body::{BoxBytesStream, RequestBody, ResponseBody};
use crate::error::{Error, Result};
use crate::headers::Headers;
use crate::http_origin::url_origin_string;
use crate::proxy::ProxyConfig;
use crate::response::Response;
use crate::timeout::TimeoutPhase;

/// Cache identity for a Hyper forward-proxy client.
/// Credential-bearing data is never formatted.
#[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct ForwardRouteKey {
    identity: Vec<u8>,
    origin: String,
    connect_timeout: Option<std::time::Duration>,
    proxy_tls_timeout: Option<std::time::Duration>,
}

#[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
impl ForwardRouteKey {
    pub(crate) fn new(
        proxy: &ProxyConfig,
        origin: &url::Url,
        connect_timeout: Option<std::time::Duration>,
        proxy_tls_timeout: Option<std::time::Duration>,
    ) -> Self {
        Self {
            identity: proxy.connection_identity(),
            origin: url_origin_string(origin),
            connect_timeout,
            proxy_tls_timeout,
        }
    }
}

/// Combines a phase timeout with the remaining request deadline.
pub(crate) fn effective_timeout(
    deadline: Option<std::time::Instant>,
    configured: Option<std::time::Duration>,
) -> Result<Option<std::time::Duration>> {
    let now = std::time::Instant::now();
    let total = match deadline {
        Some(deadline) if deadline > now => Some(deadline.duration_since(now)),
        Some(deadline) => {
            // Preserve the actual overshoot in the total-timeout error.
            return Err(Error::Timeout {
                phase: TimeoutPhase::Total,
                elapsed: now.saturating_duration_since(deadline),
            });
        }
        None => None,
    };

    Ok(match (configured, total) {
        (Some(phase), Some(total)) => Some(phase.min(total)),
        (Some(phase), None) => Some(phase),
        (None, Some(total)) => Some(total),
        (None, None) => None,
    })
}

pub(crate) struct ProxyRequestContext<'a> {
    pub(crate) remaining_total: Option<std::time::Duration>,
    pub(crate) deadline: Option<std::time::Instant>,
    pub(crate) connect_timeout: Option<std::time::Duration>,
    pub(crate) proxy_connect_timeout: Option<std::time::Duration>,
    pub(crate) proxy_tls_timeout: Option<std::time::Duration>,
    pub(crate) write_timeout: Option<std::time::Duration>,
    pub(crate) read_timeout: Option<std::time::Duration>,
    /// Client HTTP version policy, checked before unsupported proxy I/O.
    pub(crate) http_version_policy: crate::http_version::HttpVersionPolicy,
    /// Origin TLS configuration used after CONNECT establishes a tunnel.
    pub(crate) origin_tls_config: Option<&'a crate::tls::TlsConfig>,
    /// TLS configuration for an HTTPS proxy endpoint.
    /// Origin TLS settings are never reused for the proxy handshake.
    pub(crate) proxy_tls_config: Option<&'a crate::tls::TlsConfig>,
    /// Caller-pinned physical destinations; the logical URL remains authoritative.
    pub(crate) proxied_target: Option<&'a crate::transport_hints::ResolvedTarget>,
    pub(crate) socks_client: Option<crate::transport::TimeoutSocksClient>,
    /// Reusable Hyper client for ordinary HTTP forwarding, when compatible.
    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    pub(crate) forward_client: Option<crate::transport::TimeoutForwardClient>,
    /// Hyper client for a compatible HTTPS CONNECT route.
    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    pub(crate) connect_client: Option<crate::transport::TimeoutConnectClient>,
    pub(crate) failure_context: Option<&'a crate::error::RequestFailureContext>,
    /// Shared transport observability counters. `None` disables metering.
    pub(crate) transport_metrics:
        Option<std::sync::Arc<crate::transport::metrics::TransportMetrics>>,
}

/// Client-to-proxy stream, optionally protected by TLS.
pub(crate) enum ProxyIo {
    /// Plain proxy TCP connection.
    Tcp(tokio::net::TcpStream),
    /// TLS-protected proxy connection.
    Tls(Box<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>),
}

/// Hyper-compatible connection to an HTTP proxy.
/// The buffer preserves bytes read ahead during proxy setup.
#[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
pub(crate) struct ForwardProxyConnection {
    inner: tokio::io::BufReader<ProxyIo>,
}

#[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
impl ForwardProxyConnection {
    fn new(inner: tokio::io::BufReader<ProxyIo>) -> Self {
        Self { inner }
    }
}

#[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
impl tokio::io::AsyncRead for ForwardProxyConnection {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

#[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
impl tokio::io::AsyncWrite for ForwardProxyConnection {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(cx, bytes)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
impl hyper_util::client::legacy::connect::Connection for ForwardProxyConnection {
    fn connected(&self) -> hyper_util::client::legacy::connect::Connected {
        hyper_util::client::legacy::connect::Connected::new().proxy(true)
    }
}

/// Connector used by Hyper's reusable HTTP forward-proxy client.
#[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
#[derive(Clone)]
pub(crate) struct ForwardProxyConnector {
    proxy: ProxyConfig,
    proxy_connect_timeout: Option<std::time::Duration>,
    proxy_tls_timeout: Option<std::time::Duration>,
    proxy_tls_config: Option<crate::tls::TlsConfig>,
    metrics: std::sync::Arc<crate::transport::metrics::TransportMetrics>,
}

#[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
impl ForwardProxyConnector {
    pub(crate) fn new(
        proxy: ProxyConfig,
        proxy_connect_timeout: Option<std::time::Duration>,
        proxy_tls_timeout: Option<std::time::Duration>,
        metrics: std::sync::Arc<crate::transport::metrics::TransportMetrics>,
    ) -> Self {
        let proxy_tls_config = proxy.proxy_tls_config.clone();
        Self {
            proxy,
            proxy_connect_timeout,
            proxy_tls_timeout,
            proxy_tls_config,
            metrics,
        }
    }
}

#[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
impl tower_service::Service<http::Uri> for ForwardProxyConnector {
    type Response = hyper_util::rt::TokioIo<ForwardProxyConnection>;
    type Error = Box<dyn std::error::Error + Send + Sync>;
    type Future = std::pin::Pin<
        Box<
            dyn std::future::Future<Output = std::result::Result<Self::Response, Self::Error>>
                + Send,
        >,
    >;

    fn poll_ready(
        &mut self,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::result::Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, _dst: http::Uri) -> Self::Future {
        let proxy = self.proxy.clone();
        let proxy_connect_timeout = self.proxy_connect_timeout;
        let proxy_tls_timeout = self.proxy_tls_timeout;
        let proxy_tls_config = self.proxy_tls_config.clone();
        let metrics = self.metrics.clone();
        Box::pin(async move {
            // Cached connectors leave request deadlines to Hyper dispatch.
            let stream = connect_to_proxy(
                &proxy,
                proxy_connect_timeout,
                proxy_tls_timeout,
                None,
                proxy_tls_config.as_ref(),
                Some(&metrics),
            )
            .await
            .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
            Ok(hyper_util::rt::TokioIo::new(ForwardProxyConnection::new(
                stream,
            )))
        })
    }
}

impl tokio::io::AsyncRead for ProxyIo {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_read(cx, buf),
            Self::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_read(cx, buf),
        }
    }
}

impl tokio::io::AsyncWrite for ProxyIo {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match &mut *self {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_write(cx, bytes),
            Self::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_write(cx, bytes),
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_flush(cx),
            Self::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_shutdown(cx),
            Self::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Sends a request through HTTP forwarding, CONNECT, or SOCKS5.
#[allow(
    clippy::too_many_arguments,
    reason = "the destination, request line, body, proxy config and transport hints are forwarded unchanged to the SOCKS5, HTTP-forward and CONNECT arms"
)] // Transport hints added as a typed parameter.
pub(crate) async fn send_proxy_request(
    dest_url: &url::Url,
    method: &http::Method,
    headers: Headers,
    body: RequestBody,
    version: http::Version,
    proxy_config: &ProxyConfig,
    transport_hints: &crate::transport_hints::TransportHints,
    ctx: &ProxyRequestContext<'_>,
) -> Result<Response> {
    if proxy_config.is_socks() {
        return send_socks_request(
            dest_url,
            method,
            headers,
            body,
            version,
            transport_hints,
            ctx,
        )
        .await;
    }

    match dest_url.scheme() {
        "http" => {
            send_http_proxy_request(
                dest_url,
                method,
                &headers,
                body,
                version,
                proxy_config,
                transport_hints,
                ctx,
            )
            .await
        }
        "https" => {
            super::connect::send_https_connect_request(
                dest_url,
                method,
                &headers,
                body,
                version,
                proxy_config,
                transport_hints,
                ctx,
            )
            .await
        }
        other => Err(Error::Unsupported(format!(
            "unsupported destination scheme '{other}' through proxy"
        ))),
    }
}

/// Connect to the proxy, returning a buffered TCP stream.
#[allow(
    clippy::too_many_lines,
    reason = "proxy connect sequences TCP/DNS/TLS phases with metrics; splitting would obscure the ordered handshake"
)]
pub(crate) async fn connect_to_proxy(
    proxy_config: &ProxyConfig,
    proxy_connect_timeout: Option<std::time::Duration>,
    proxy_tls_timeout: Option<std::time::Duration>,
    deadline: Option<std::time::Instant>,
    proxy_tls_config: Option<&crate::tls::TlsConfig>,
    metrics: Option<&std::sync::Arc<crate::transport::metrics::TransportMetrics>>,
) -> Result<tokio::io::BufReader<ProxyIo>> {
    if let Some(m) = metrics {
        m.record_proxy_attempt();
    }
    let proxy_host = proxy_config
        .host()
        .ok_or_else(|| Error::ProxyConnect("proxy URI has no host".into()))?
        .to_owned();
    let proxy_port = proxy_config.port()?;

    let connect_future = async {
        let addrs: Vec<std::net::SocketAddr> =
            if let Some(addresses) = proxy_config.resolved_addresses() {
                addresses.to_vec()
            } else {
                tokio::net::lookup_host(format!("{proxy_host}:{proxy_port}"))
                    .await
                    .map_err(|e| {
                        Error::ProxyConnect(format!(
                            "DNS resolution failed for proxy {proxy_host}:{proxy_port}: {e}"
                        ))
                    })?
                    .collect()
            };
        let mut last_error: Option<String> = None;
        let mut connected: Option<tokio::net::TcpStream> = None;
        for addr in addrs {
            match tokio::net::TcpStream::connect(addr).await {
                Ok(stream) => {
                    stream
                        .set_nodelay(true)
                        .map_err(|e| Error::ProxyConnect(format!("failed to set nodelay: {e}")))?;
                    connected = Some(stream);
                    break;
                }
                Err(e) => last_error = Some(e.to_string()),
            }
        }
        connected.ok_or_else(|| {
            Error::ProxyConnect(format!(
                "TCP connect to proxy {proxy_host}:{proxy_port} failed: {}",
                last_error.unwrap_or_else(|| "no addresses resolved".into())
            ))
        })
    };

    let connect_timeout = effective_timeout(deadline, proxy_connect_timeout)?;
    let stream = match connect_timeout {
        Some(dur) => {
            let start = std::time::Instant::now();
            match tokio::time::timeout(dur, connect_future).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    if let Some(m) = metrics {
                        m.record_proxy_failure();
                    }
                    return Err(e);
                }
                Err(_) => {
                    if let Some(m) = metrics {
                        m.record_proxy_failure();
                    }
                    return Err(Error::Timeout {
                        phase: TimeoutPhase::ProxyConnect,
                        elapsed: start.elapsed(),
                    });
                }
            }
        }
        None => match connect_future.await {
            Ok(s) => s,
            Err(e) => {
                if let Some(m) = metrics {
                    m.record_proxy_failure();
                }
                return Err(e);
            }
        },
    };

    let stream = if proxy_config.scheme() == "https" {
        if let Some(m) = metrics {
            m.record_proxy_tls_attempt();
        }
        let rustls_config = build_proxy_tls_config(proxy_tls_config)?;
        let connector = tokio_rustls::TlsConnector::from(std::sync::Arc::new(rustls_config));
        let domain = proxy_server_name(&proxy_host)?;
        let handshake = connector.connect(domain, stream);
        let tls_timeout = effective_timeout(deadline, proxy_tls_timeout)?;
        let tls_stream = match tls_timeout {
            Some(dur) => {
                let start = std::time::Instant::now();
                match tokio::time::timeout(dur, handshake).await {
                    Ok(Ok(stream)) => stream,
                    Ok(Err(e)) => {
                        if let Some(m) = metrics {
                            m.record_proxy_tls_failure();
                        }
                        return Err(Error::Tls(format!("proxy TLS handshake failed: {e}")));
                    }
                    Err(_) => {
                        if let Some(m) = metrics {
                            m.record_proxy_tls_failure();
                        }
                        return Err(Error::Timeout {
                            phase: TimeoutPhase::ProxyTls,
                            elapsed: start.elapsed(),
                        });
                    }
                }
            }
            None => match handshake.await {
                Ok(s) => s,
                Err(e) => {
                    if let Some(m) = metrics {
                        m.record_proxy_tls_failure();
                    }
                    return Err(Error::Tls(format!("proxy TLS handshake failed: {e}")));
                }
            },
        };
        ProxyIo::Tls(Box::new(tls_stream))
    } else {
        ProxyIo::Tcp(stream)
    };

    Ok(tokio::io::BufReader::new(stream))
}

/// Builds TLS configuration for an HTTPS proxy, which negotiates HTTP/1.1 only.
pub(crate) fn build_proxy_tls_config(
    proxy_tls_config: Option<&crate::tls::TlsConfig>,
) -> Result<rustls::ClientConfig> {
    let http1_only = crate::http_version::HttpVersionPolicyEnabler::from_policy(
        crate::http_version::HttpVersionPolicy::Http1Only,
    );
    crate::tls::rustls_config_with_alpn(
        proxy_tls_config,
        http1_only,
        "failed to build proxy TLS config",
    )
}

/// Builds a proxy TLS server name, including rustls's IP-literal variant.
fn proxy_server_name(proxy_host: &str) -> Result<rustls::pki_types::ServerName<'static>> {
    crate::transport::direct_connector::tls_server_name(proxy_host)
        .map_err(|e| Error::Tls(format!("invalid proxy TLS server name: {e}")))
}

#[allow(
    clippy::too_many_lines,
    reason = "the legacy fallback remains a bounded compatibility path for unsupported Hyper targets"
)]
#[allow(
    clippy::too_many_arguments,
    reason = "the forward-proxy path needs the destination, the request line, the body, the proxy config, the transport hints and the phase context together"
)] // Forwarding needs the request and phase-specific proxy context.
async fn send_http_proxy_request(
    dest_url: &url::Url,
    method: &http::Method,
    headers: &Headers,
    body: RequestBody,
    version: http::Version,
    proxy_config: &ProxyConfig,
    transport_hints: &crate::transport_hints::TransportHints,
    ctx: &ProxyRequestContext<'_>,
) -> Result<Response> {
    // Absolute-form proxy requests use HTTP/1.1; reject HTTP/2-only rather than downgrade.
    if matches!(
        ctx.http_version_policy,
        crate::http_version::HttpVersionPolicy::Http2Only
    ) {
        return Err(Error::Unsupported(
            "HTTP/2-only policy is not supported through an HTTP forward proxy".into(),
        ));
    }

    // Forward proxies require an absolute-form target before opening a connection.
    if let Some(ref target) = transport_hints.target {
        crate::pipeline::validate_target(target)?;
        let uri = crate::transport_hints::target_extension_str(target)?;
        if !(uri.starts_with("http://") || uri.starts_with("https://")) {
            return Err(Error::RequestBuild(
                "target extension must be absolute-form (http:// or https://) for forward-proxy requests".into(),
            ));
        }
    }

    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    if let Some(forward_client) = ctx.forward_client.as_ref() {
        return send_http_proxy_request_hyper(
            dest_url,
            method,
            headers,
            body,
            version,
            proxy_config,
            transport_hints,
            forward_client,
            ctx.failure_context,
            ctx.read_timeout,
            ctx.remaining_total,
        )
        .await;
    }

    let mut stream = connect_to_proxy(
        proxy_config,
        ctx.proxy_connect_timeout,
        ctx.proxy_tls_timeout,
        ctx.deadline,
        ctx.proxy_tls_config,
        ctx.transport_metrics.as_ref(),
    )
    .await?;

    let absolute_uri = if let Some(ref target) = transport_hints.target {
        crate::transport_hints::target_extension_str(target)?
    } else {
        dest_url.as_str()
    };
    let proxy_authorization = resolve_proxy_authorization(Some(headers), proxy_config);
    let write = write_proxy_request(
        &mut stream,
        method,
        absolute_uri,
        version,
        headers,
        proxy_authorization.as_deref(),
        proxy_config.proxy_headers(),
        body,
        None,
    );
    match effective_timeout(ctx.deadline, ctx.write_timeout)? {
        Some(duration) => {
            tokio::time::timeout(duration, write)
                .await
                .map_err(|_| Error::Timeout {
                    phase: TimeoutPhase::Write,
                    elapsed: duration,
                })??;
        }
        None => write.await?,
    }

    let read = read_proxy_response(&mut stream);
    let head = match effective_timeout(ctx.deadline, ctx.read_timeout)? {
        Some(duration) => {
            tokio::time::timeout(duration, read)
                .await
                .map_err(|_| Error::Timeout {
                    phase: TimeoutPhase::Read,
                    elapsed: duration,
                })??
        }
        None => read.await?,
    };

    let url = dest_url.clone();
    let status = http::StatusCode::from_u16(head.status)
        .map_err(|e| Error::MalformedProxyResponse(format!("invalid status code: {e}")))?;
    let resp_headers_map = build_response_header_map(&head.headers)?;

    let stream_reader = stream.into_inner();
    let trailers = crate::body::SharedTrailers::new();
    let body_stream = manual_response_body(
        head.initial_buf,
        stream_reader,
        method,
        status,
        &head.headers,
        &trailers,
    )?;
    let body = ResponseBody::streaming(body_stream);

    let mut response = Response::new(status, head.version, resp_headers_map, url, body);
    response.set_wire_reason_phrase(head.reason_phrase);
    response.set_trailers(trailers);
    Ok(response)
}

#[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
#[allow(
    clippy::too_many_arguments,
    reason = "the reusable forward client needs the absolute-form destination, the request line, the body, the proxy auth and headers, the transport hints and the failure context"
)]
async fn send_http_proxy_request_hyper(
    dest_url: &url::Url,
    method: &http::Method,
    headers: &Headers,
    body: RequestBody,
    version: http::Version,
    proxy_config: &ProxyConfig,
    transport_hints: &crate::transport_hints::TransportHints,
    client: &crate::transport::TimeoutForwardClient,
    failure_context: Option<&crate::error::RequestFailureContext>,
    read_timeout: Option<std::time::Duration>,
    remaining_total: Option<std::time::Duration>,
) -> Result<Response> {
    let absolute_uri = transport_hints
        .target
        .as_deref()
        .map(|target| crate::transport_hints::target_extension_str(target).map(str::to_owned))
        .transpose()?
        .unwrap_or_else(|| dest_url.as_str().to_owned());
    let uri = absolute_uri
        .parse::<http::Uri>()
        .map_err(|error| Error::RequestBuild(format!("invalid forward-proxy target: {error}")))?;

    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .version(version);
    let proxy_authorization = resolve_proxy_authorization(Some(headers), proxy_config);
    for (name, value) in headers.iter() {
        if name.as_str().eq_ignore_ascii_case("proxy-authorization") {
            continue;
        }
        request = request.header(name, value);
    }
    if let Some(value) = proxy_authorization.as_deref() {
        let value = http::HeaderValue::from_bytes(value).map_err(|error| {
            Error::RequestBuild(format!("invalid proxy-authorization header: {error}"))
        })?;
        request = request.header("proxy-authorization", value);
    }
    for (name, value) in proxy_config.proxy_headers().iter() {
        if name.as_str().eq_ignore_ascii_case("proxy-authorization") {
            continue;
        }
        if headers.contains(name.as_str()) {
            continue;
        }
        request = request.header(name, value);
    }
    let request = request
        .body(crate::transport::HyperRequestBody::new(
            body.into_http_body(),
        ))
        .map_err(|error| Error::RequestBuild(error.to_string()))?;
    crate::transport::direct::send_proxy_request(
        client,
        request,
        dest_url.clone(),
        transport_hints.trace.as_deref(),
        failure_context,
        read_timeout,
        remaining_total,
    )
    .await
}

/// Appends a header line while preserving raw value bytes.
fn push_header_line(out: &mut Vec<u8>, name: &str, value: &[u8]) {
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(b": ");
    out.extend_from_slice(value);
    out.extend_from_slice(b"\r\n");
}

/// Resolves the single proxy-authorization value for a proxy leg.
///
/// Configured proxy auth wins over a request header, which wins over a
/// proxy-only header entry.
pub(crate) fn resolve_proxy_authorization(
    headers: Option<&Headers>,
    proxy_config: &ProxyConfig,
) -> Option<Vec<u8>> {
    if let Some(auth) = proxy_config.auth() {
        return Some(auth.header_value().into_bytes());
    }
    if let Some(headers) = headers {
        if let Some(value) = headers.get("proxy-authorization") {
            return Some(value.as_bytes().to_vec());
        }
    }
    proxy_config
        .proxy_headers()
        .get("proxy-authorization")
        .map(|value| value.as_bytes().to_vec())
}

/// Formats the `Host` header authority for a URL.
pub(crate) fn host_header_for_url(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or("");
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// Write an HTTP request to a stream.
#[allow(
    clippy::too_many_arguments,
    reason = "the request line, the body, the origin headers, the resolved proxy authorization, the proxy-only header channel and the Host fallback are all needed to assemble the manual proxy request head"
)] // Proxy headers channel added as a typed parameter.
pub(crate) async fn write_proxy_request<S: tokio::io::AsyncWrite + Unpin>(
    stream: &mut S,
    method: &http::Method,
    uri: &str,
    version: http::Version,
    headers: &Headers,
    proxy_authorization: Option<&[u8]>,
    proxy_headers: &Headers,
    body: RequestBody,
    host_fallback: Option<&str>,
) -> Result<()> {
    use tokio::io::AsyncWriteExt;

    let chunked_body = matches!(&body, RequestBody::Stream { length: None, .. });
    if chunked_body && version != http::Version::HTTP_11 {
        return Err(Error::RequestBuild(
            "unknown-length proxy request bodies require HTTP/1.1".into(),
        ));
    }

    let version_str = match version {
        http::Version::HTTP_10 => "HTTP/1.0",
        _ => "HTTP/1.1",
    };

    // Preserve valid HTTP/1.1 obs-text bytes, matching Hyper's direct path.
    let mut request = Vec::new();
    request.extend_from_slice(format!("{method} {uri} {version_str}\r\n").as_bytes());

    if !headers.contains("host") {
        let host = url::Url::parse(uri)
            .ok()
            .map(|parsed| host_header_for_url(&parsed))
            .or_else(|| host_fallback.map(str::to_owned));
        if let Some(host) = host {
            request.extend_from_slice(format!("Host: {host}\r\n").as_bytes());
        }
    }

    for (name, value) in headers.iter() {
        if name.as_str().eq_ignore_ascii_case("proxy-authorization") {
            continue;
        }
        push_header_line(&mut request, name.as_str(), value.as_bytes());
    }

    // Origin headers take precedence over proxy-only headers with the same name.
    for (name, value) in proxy_headers.iter() {
        if name.as_str().eq_ignore_ascii_case("proxy-authorization") {
            continue;
        }
        if headers.contains(name.as_str()) {
            continue;
        }
        push_header_line(&mut request, name.as_str(), value.as_bytes());
    }

    if chunked_body {
        let transfer_encoding = headers
            .get("transfer-encoding")
            .or_else(|| proxy_headers.get("transfer-encoding"));
        if let Some(value) = transfer_encoding {
            if !value.as_bytes().eq_ignore_ascii_case(b"chunked") {
                return Err(Error::RequestBuild(
                    "unknown-length proxy request bodies require chunked transfer encoding".into(),
                ));
            }
        } else {
            request.extend_from_slice(b"Transfer-Encoding: chunked\r\n");
        }
    }

    if let Some(auth) = proxy_authorization {
        request.extend_from_slice(b"Proxy-Authorization: ");
        request.extend_from_slice(auth);
        request.extend_from_slice(b"\r\n");
    }

    request.extend_from_slice(b"\r\n");

    if request.len() > crate::headers::MAX_REQUEST_HEADER_BYTES {
        return Err(Error::RequestBuild(format!(
            "request headers exceed maximum size of {} bytes",
            crate::headers::MAX_REQUEST_HEADER_BYTES
        )));
    }

    stream
        .write_all(&request)
        .await
        .map_err(|e| Error::ProxyConnect(format!("failed to write request: {e}")))?;

    write_proxy_body(stream, body, chunked_body).await?;

    stream
        .flush()
        .await
        .map_err(|e| Error::ProxyConnect(format!("failed to flush: {e}")))?;

    Ok(())
}

async fn write_proxy_body<S: tokio::io::AsyncWrite + Unpin>(
    stream: &mut S,
    body: RequestBody,
    chunked: bool,
) -> Result<()> {
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;

    match body {
        RequestBody::Empty => {}
        RequestBody::Bytes(bytes) => {
            stream
                .write_all(&bytes)
                .await
                .map_err(|e| Error::ProxyConnect(format!("failed to write body: {e}")))?;
        }
        RequestBody::Stream {
            stream: mut body_stream,
            ..
        } => {
            while let Some(chunk) = body_stream.next().await {
                let chunk = chunk.map_err(|e| Error::Body(e.to_string()))?;
                if chunked {
                    if chunk.is_empty() {
                        continue;
                    }
                    stream
                        .write_all(format!("{:X}\r\n", chunk.len()).as_bytes())
                        .await
                        .map_err(|e| Error::ProxyConnect(format!("failed to write body: {e}")))?;
                    stream
                        .write_all(&chunk)
                        .await
                        .map_err(|e| Error::ProxyConnect(format!("failed to write body: {e}")))?;
                    stream
                        .write_all(b"\r\n")
                        .await
                        .map_err(|e| Error::ProxyConnect(format!("failed to write body: {e}")))?;
                } else {
                    stream
                        .write_all(&chunk)
                        .await
                        .map_err(|e| Error::ProxyConnect(format!("failed to write body: {e}")))?;
                }
            }
            if chunked {
                stream
                    .write_all(b"0\r\n\r\n")
                    .await
                    .map_err(|e| Error::ProxyConnect(format!("failed to write body: {e}")))?;
            }
        }
    }
    Ok(())
}

async fn read_bounded_line<S: tokio::io::AsyncRead + Unpin>(
    stream: &mut tokio::io::BufReader<S>,
    max_len: usize,
) -> Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;

    let mut buf = Vec::with_capacity(256.min(max_len.saturating_add(1)));
    let mut byte = [0u8; 1];
    loop {
        let n = stream
            .read(&mut byte)
            .await
            .map_err(|e| Error::ProxyConnect(format!("failed to read proxy response: {e}")))?;
        if n == 0 {
            return Err(Error::MalformedProxyResponse(
                "proxy closed connection before end of line".into(),
            ));
        }
        match byte[0] {
            b'\r' => {
                let n = stream.read(&mut byte).await.map_err(|e| {
                    Error::ProxyConnect(format!("failed to read proxy response: {e}"))
                })?;
                if n == 0 {
                    return Err(Error::MalformedProxyResponse(
                        "proxy closed connection before end of line".into(),
                    ));
                }
                if byte[0] != b'\n' {
                    return Err(Error::MalformedProxyResponse(
                        "proxy response line did not end with CRLF".into(),
                    ));
                }
                return Ok(buf);
            }
            b'\n' => {
                return Err(Error::MalformedProxyResponse(
                    "proxy response line did not end with CRLF".into(),
                ));
            }
            other => {
                buf.push(other);
                if buf.len() > max_len {
                    return Err(Error::MalformedProxyResponse(format!(
                        "proxy response line exceeded maximum length of {max_len} bytes"
                    )));
                }
            }
        }
    }
}

fn trim_ows(value: &[u8]) -> &[u8] {
    let start = value
        .iter()
        .position(|byte| !matches!(byte, b' ' | b'\t'))
        .unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|byte| !matches!(byte, b' ' | b'\t'))
        .map_or(start, |index| index + 1);
    &value[start..end]
}

/// Returns a bounded, sanitized preview so errors do not echo arbitrary proxy bytes.
fn truncate_preview(bytes: &[u8]) -> String {
    const MAX_PREVIEW_CHARS: usize = 200;
    let preview = String::from_utf8_lossy(bytes);
    let mut truncated: String = preview.chars().take(MAX_PREVIEW_CHARS).collect();
    if preview.chars().count() > MAX_PREVIEW_CHARS {
        truncated.push('…');
    }
    truncated
}

/// Parsed manual proxy or tunneled-origin response head.
#[derive(Debug)]
pub(crate) struct ProxyResponseHead {
    pub(crate) version: http::Version,
    pub(crate) status: u16,
    pub(crate) headers: Vec<(String, Vec<u8>)>,
    pub(crate) initial_buf: Vec<u8>,
    pub(crate) reason_phrase: Option<String>,
}

fn parse_manual_status_line(status_line: &[u8]) -> Result<(http::Version, u16, Option<String>)> {
    let invalid = || {
        Error::MalformedProxyResponse(format!(
            "invalid status line: {}",
            truncate_preview(status_line)
        ))
    };
    if status_line.is_empty() {
        return Err(invalid());
    }
    let space = status_line
        .iter()
        .position(|byte| *byte == b' ')
        .ok_or_else(invalid)?;
    let version = match &status_line[..space] {
        b"HTTP/1.0" => http::Version::HTTP_10,
        b"HTTP/1.1" => http::Version::HTTP_11,
        _ => return Err(invalid()),
    };
    let rest = &status_line[space + 1..];
    if rest.len() < 3 || !rest[..3].iter().all(u8::is_ascii_digit) {
        return Err(invalid());
    }
    if rest.len() > 3 && rest[3] != b' ' {
        return Err(invalid());
    }
    let status = std::str::from_utf8(&rest[..3])
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(invalid)?;
    let reason_phrase = if rest.len() > 4 {
        Some(String::from_utf8_lossy(&rest[4..]).into_owned())
    } else {
        None
    };
    Ok((version, status, reason_phrase))
}

/// Reads a proxy response head, skipping bounded interim 1xx responses.
pub(crate) async fn read_proxy_response<S: tokio::io::AsyncRead + Unpin>(
    stream: &mut tokio::io::BufReader<S>,
) -> Result<ProxyResponseHead> {
    use tokio::io::AsyncBufReadExt;

    const MAX_STATUS_LINE_LEN: usize = 4096;
    const MAX_HEADER_COUNT: usize = 100;
    const MAX_HEADER_LINE_LEN: usize = 8192;
    const MAX_TOTAL_HEADER_BYTES: usize = 65536;
    const MAX_RESPONSE_HEADS: usize = 8;

    for _ in 0..=MAX_RESPONSE_HEADS {
        let status_line = read_bounded_line(stream, MAX_STATUS_LINE_LEN).await?;
        if status_line.is_empty() {
            return Err(Error::MalformedProxyResponse(
                "proxy closed connection before response".into(),
            ));
        }
        let (version, status_code, reason_phrase) = parse_manual_status_line(&status_line)?;

        let mut headers = Vec::new();
        let mut total_header_bytes: usize = 0;
        loop {
            let line = read_bounded_line(stream, MAX_HEADER_LINE_LEN).await?;
            if line.is_empty() {
                break;
            }
            total_header_bytes = total_header_bytes.checked_add(line.len()).ok_or_else(|| {
                Error::MalformedProxyResponse(format!(
                    "proxy response headers exceeded maximum total size of {MAX_TOTAL_HEADER_BYTES} bytes"
                ))
            })?;
            if total_header_bytes > MAX_TOTAL_HEADER_BYTES {
                return Err(Error::MalformedProxyResponse(format!(
                    "proxy response headers exceeded maximum total size of {MAX_TOTAL_HEADER_BYTES} bytes"
                )));
            }
            if headers.len() >= MAX_HEADER_COUNT {
                return Err(Error::MalformedProxyResponse(format!(
                    "proxy response exceeded maximum header count of {MAX_HEADER_COUNT}"
                )));
            }
            let colon = line.iter().position(|byte| *byte == b':').ok_or_else(|| {
                Error::MalformedProxyResponse(format!(
                    "invalid header line: {}",
                    truncate_preview(&line)
                ))
            })?;
            let name = std::str::from_utf8(trim_ows(&line[..colon])).map_err(|_| {
                Error::MalformedProxyResponse("proxy response header name is not ASCII".into())
            })?;
            headers.push((name.to_owned(), trim_ows(&line[colon + 1..]).to_vec()));
        }

        if (100..=199).contains(&status_code) && status_code != 101 {
            continue;
        }

        let mut initial_buf = Vec::new();
        let buf_ref = stream.buffer();
        if !buf_ref.is_empty() {
            initial_buf.extend_from_slice(buf_ref);
            let consumed = buf_ref.len();
            stream.consume(consumed);
        }
        return Ok(ProxyResponseHead {
            version,
            status: status_code,
            headers,
            initial_buf,
            reason_phrase,
        });
    }

    Err(Error::MalformedProxyResponse(
        "proxy sent too many interim responses".into(),
    ))
}

/// Converts raw response header pairs into a validated header map.
pub(crate) fn build_response_header_map(headers: &[(String, Vec<u8>)]) -> Result<http::HeaderMap> {
    let mut map = http::HeaderMap::new();
    for (name, value) in headers {
        let name = http::HeaderName::from_bytes(name.as_bytes())
            .map_err(|e| Error::MalformedProxyResponse(format!("invalid header name: {e}")))?;
        let value = http::HeaderValue::from_bytes(value)
            .map_err(|e| Error::MalformedProxyResponse(format!("invalid header value: {e}")))?;
        map.append(name, value);
    }
    Ok(map)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyFraming {
    Empty,
    ContentLength(u64),
    Chunked,
    CloseDelimited,
}

/// Determines HTTP/1.1 response body framing from method, status, and headers.
pub(crate) fn response_body_framing(
    method: &http::Method,
    status: http::StatusCode,
    headers: &[(String, Vec<u8>)],
) -> Result<BodyFraming> {
    let code = status.as_u16();
    if method == http::Method::HEAD
        || (100..=199).contains(&code)
        || matches!(code, 204 | 205 | 304)
    {
        return Ok(BodyFraming::Empty);
    }

    let mut has_transfer_encoding = false;
    let mut transfer_tokens: Vec<String> = Vec::new();
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("transfer-encoding") {
            continue;
        }
        has_transfer_encoding = true;
        let text = std::str::from_utf8(value).map_err(|_| {
            Error::MalformedProxyResponse("proxy transfer-encoding header is not ASCII".into())
        })?;
        for token in text.split(',') {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                transfer_tokens.push(trimmed.to_ascii_lowercase());
            }
        }
    }
    if has_transfer_encoding {
        if transfer_tokens.is_empty() {
            return Err(Error::MalformedProxyResponse(
                "proxy sent an empty transfer-encoding header".into(),
            ));
        }
        let chunked_positions: Vec<usize> = transfer_tokens
            .iter()
            .enumerate()
            .filter(|(_, token)| token.as_str() == "chunked")
            .map(|(index, _)| index)
            .collect();
        if chunked_positions.is_empty() {
            return Ok(BodyFraming::CloseDelimited);
        }
        if chunked_positions.len() > 1
            || chunked_positions.last() != Some(&(transfer_tokens.len() - 1))
        {
            return Err(Error::MalformedProxyResponse(
                "proxy transfer-encoding must end with a single chunked coding".into(),
            ));
        }
        return Ok(BodyFraming::Chunked);
    }

    let mut content_length: Option<u64> = None;
    let mut saw_content_length = false;
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("content-length") {
            continue;
        }
        saw_content_length = true;
        let text = std::str::from_utf8(value).map_err(|_| {
            Error::MalformedProxyResponse("proxy content-length header is not ASCII".into())
        })?;
        for part in text.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(Error::MalformedProxyResponse(
                    "proxy sent an invalid content-length header".into(),
                ));
            }
            let parsed: u64 = trimmed.parse().map_err(|_| {
                Error::MalformedProxyResponse("proxy content-length header overflows".into())
            })?;
            match content_length {
                None => content_length = Some(parsed),
                Some(existing) if existing == parsed => {}
                Some(_) => {
                    return Err(Error::MalformedProxyResponse(
                        "proxy sent conflicting content-length headers".into(),
                    ));
                }
            }
        }
    }
    if saw_content_length {
        return Ok(BodyFraming::ContentLength(content_length.unwrap_or(0)));
    }
    Ok(BodyFraming::CloseDelimited)
}

fn map_socks_send_error(err: hyper_util::client::legacy::Error) -> Error {
    let mapped = super::direct::map_send_error(err);
    if mapped.kind() == "hyper_client" {
        Error::ProxyConnect("proxy connection failed".into())
    } else {
        mapped
    }
}

async fn send_socks_request(
    dest_url: &url::Url,
    method: &http::Method,
    headers: Headers,
    body: RequestBody,
    version: http::Version,
    transport_hints: &crate::transport_hints::TransportHints,
    ctx: &ProxyRequestContext<'_>,
) -> Result<Response> {
    let client = ctx
        .socks_client
        .as_ref()
        .ok_or_else(|| Error::ProxyConnect("persistent SOCKS client was not initialized".into()))?;
    let uri: http::Uri = if let Some(ref target) = transport_hints.target {
        crate::pipeline::validate_target(target)?;
        crate::transport_hints::target_extension_str(target)?
            .parse()
            .map_err(|e| Error::InvalidUrl(format!("failed to convert target to URI: {e}")))?
    } else {
        dest_url
            .as_str()
            .parse()
            .map_err(|e| Error::InvalidUrl(format!("failed to convert url to URI: {e}")))?
    };
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .version(version);
    let request = request
        .body(crate::transport::HyperRequestBody::new(
            body.into_http_body(),
        ))
        .map_err(|e| Error::RequestBuild(e.to_string()))?;
    let mut request = request;
    let mut request_headers = headers.into_inner();
    request_headers.remove(http::header::PROXY_AUTHORIZATION);
    *request.headers_mut() = request_headers;
    let completion = request.body_mut().take_completion_receiver();
    let send = async { client.request(request).await.map_err(map_socks_send_error) };
    let send = super::direct::send_with_read_timeout(
        send,
        completion,
        ctx.read_timeout,
        ctx.remaining_total,
    );
    let response = match ctx.remaining_total {
        Some(duration) => {
            tokio::time::timeout(duration, send)
                .await
                .map_err(|_| Error::Timeout {
                    phase: TimeoutPhase::Total,
                    elapsed: duration,
                })??
        }
        None => send.await?,
    };
    let (response_parts, incoming) = response.into_parts();
    let trailers = crate::body::SharedTrailers::new();
    let stream = super::direct::wrap_incoming(incoming, trailers.clone());
    let mut core_response = Response::new(
        response_parts.status,
        response_parts.version,
        response_parts.headers,
        dest_url.clone(),
        ResponseBody::streaming(stream),
    );
    core_response.set_trailers(trailers);
    Ok(core_response)
}

struct PrefixedReader<S> {
    prefix: std::io::Cursor<Vec<u8>>,
    inner: S,
}

impl<S> PrefixedReader<S> {
    fn new(prefix: Vec<u8>, inner: S) -> Self {
        Self {
            prefix: std::io::Cursor::new(prefix),
            inner,
        }
    }
}

impl<S: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for PrefixedReader<S> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let pos = self.prefix.position();
        let total = self.prefix.get_ref().len() as u64;
        if pos < total {
            let Ok(pos_usize) = usize::try_from(pos) else {
                return std::task::Poll::Ready(Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "initial buffer position exceeds usize",
                )));
            };
            let remaining = &self.prefix.get_ref()[pos_usize..];
            let unfilled = buf.initialize_unfilled();
            let n = std::cmp::min(remaining.len(), unfilled.len());
            unfilled[..n].copy_from_slice(&remaining[..n]);
            self.prefix.set_position(pos + n as u64);
            buf.advance(n);
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

const MAX_CHUNK_SIZE_LINE: usize = 4096;
const MAX_TRAILER_LINE_LEN: usize = 8192;
const MAX_TRAILER_TOTAL_BYTES: usize = 65536;
const MAX_TRAILER_COUNT: usize = 100;

fn map_body_io_error(error: &std::io::Error) -> Error {
    if error.kind() == std::io::ErrorKind::UnexpectedEof {
        Error::MalformedProxyResponse(format!("proxy closed connection unexpectedly: {error}"))
    } else {
        Error::Body(format!("proxy stream read error: {error}"))
    }
}

async fn read_body_line<S: tokio::io::AsyncRead + Unpin>(
    stream: &mut tokio::io::BufReader<S>,
    max_len: usize,
) -> Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;

    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = stream
            .read(&mut byte)
            .await
            .map_err(|error| map_body_io_error(&error))?;
        if n == 0 {
            return Err(Error::MalformedProxyResponse(
                "proxy closed connection before end of line".into(),
            ));
        }
        match byte[0] {
            b'\r' => {
                let n = stream
                    .read(&mut byte)
                    .await
                    .map_err(|error| map_body_io_error(&error))?;
                if n == 0 {
                    return Err(Error::MalformedProxyResponse(
                        "proxy closed connection before end of line".into(),
                    ));
                }
                if byte[0] != b'\n' {
                    return Err(Error::MalformedProxyResponse(
                        "proxy response line did not end with CRLF".into(),
                    ));
                }
                return Ok(buf);
            }
            b'\n' => {
                return Err(Error::MalformedProxyResponse(
                    "proxy response line did not end with CRLF".into(),
                ));
            }
            other => {
                buf.push(other);
                if buf.len() > max_len {
                    return Err(Error::MalformedProxyResponse(format!(
                        "proxy response line exceeded maximum length of {max_len} bytes"
                    )));
                }
            }
        }
    }
}

enum BodyDecoder {
    Empty,
    CloseDelimited,
    ContentLength { remaining: u64 },
    Chunked(ChunkedDecoder),
}

struct ChunkedDecoder {
    phase: ChunkPhase,
    trailers: http::HeaderMap,
}

enum ChunkPhase {
    Size,
    Data { remaining: u64 },
    DataCrlf,
    Trailers { bytes: usize, count: usize },
}

struct ManualResponseBody<S> {
    reader: tokio::io::BufReader<PrefixedReader<S>>,
    decoder: BodyDecoder,
    trailers: crate::body::SharedTrailers,
}

impl<S: tokio::io::AsyncRead + Unpin> ManualResponseBody<S> {
    fn new(
        initial_buf: Vec<u8>,
        inner: S,
        framing: BodyFraming,
        trailers: crate::body::SharedTrailers,
    ) -> Self {
        let decoder = match framing {
            BodyFraming::Empty => BodyDecoder::Empty,
            BodyFraming::ContentLength(remaining) => BodyDecoder::ContentLength { remaining },
            BodyFraming::Chunked => BodyDecoder::Chunked(ChunkedDecoder {
                phase: ChunkPhase::Size,
                trailers: http::HeaderMap::new(),
            }),
            BodyFraming::CloseDelimited => BodyDecoder::CloseDelimited,
        };
        Self {
            reader: tokio::io::BufReader::new(PrefixedReader::new(initial_buf, inner)),
            decoder,
            trailers,
        }
    }

    async fn next_chunk(&mut self) -> Result<Option<Bytes>> {
        match &mut self.decoder {
            BodyDecoder::Empty => Ok(None),
            BodyDecoder::CloseDelimited => read_close_delimited(&mut self.reader).await,
            BodyDecoder::ContentLength { remaining } => {
                read_content_length(&mut self.reader, remaining).await
            }
            BodyDecoder::Chunked(chunked) => {
                read_chunked(&mut self.reader, &self.trailers, chunked).await
            }
        }
    }
}

async fn read_close_delimited<S>(
    reader: &mut tokio::io::BufReader<PrefixedReader<S>>,
) -> Result<Option<Bytes>>
where
    S: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncBufReadExt;

    match reader.fill_buf().await {
        Ok([]) => Ok(None),
        Ok(buf) => {
            let chunk = Bytes::copy_from_slice(buf);
            let len = buf.len();
            reader.consume(len);
            Ok(Some(chunk))
        }
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(Error::Body(format!("proxy stream read error: {error}"))),
    }
}

async fn read_content_length<S>(
    reader: &mut tokio::io::BufReader<PrefixedReader<S>>,
    remaining: &mut u64,
) -> Result<Option<Bytes>>
where
    S: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncBufReadExt;

    if *remaining == 0 {
        return Ok(None);
    }
    match reader.fill_buf().await {
        Ok([]) => Err(Error::MalformedProxyResponse(
            "proxy closed connection unexpectedly: truncated response body".into(),
        )),
        Ok(buf) => {
            let take =
                usize::try_from(*remaining).map_or(buf.len(), |remaining| remaining.min(buf.len()));
            let chunk = Bytes::copy_from_slice(&buf[..take]);
            reader.consume(take);
            *remaining -= take as u64;
            Ok(Some(chunk))
        }
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Err(
            Error::MalformedProxyResponse(format!("proxy closed connection unexpectedly: {error}")),
        ),
        Err(error) => Err(Error::Body(format!("proxy stream read error: {error}"))),
    }
}

async fn read_chunked<S>(
    reader: &mut tokio::io::BufReader<PrefixedReader<S>>,
    trailers: &crate::body::SharedTrailers,
    chunked: &mut ChunkedDecoder,
) -> Result<Option<Bytes>>
where
    S: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncBufReadExt;

    loop {
        let phase = std::mem::replace(&mut chunked.phase, ChunkPhase::Size);
        match phase {
            ChunkPhase::Size => {
                let line = read_body_line(reader, MAX_CHUNK_SIZE_LINE).await?;
                let size = parse_chunk_size(&line)?;
                chunked.phase = if size == 0 {
                    ChunkPhase::Trailers { bytes: 0, count: 0 }
                } else {
                    ChunkPhase::Data { remaining: size }
                };
            }
            ChunkPhase::Data { mut remaining } => {
                if remaining == 0 {
                    chunked.phase = ChunkPhase::DataCrlf;
                    continue;
                }
                match reader.fill_buf().await {
                    Ok([]) => {
                        return Err(Error::MalformedProxyResponse(
                            "proxy closed connection unexpectedly while reading chunked body"
                                .into(),
                        ));
                    }
                    Ok(buf) => {
                        let take = usize::try_from(remaining)
                            .map_or(buf.len(), |remaining| remaining.min(buf.len()));
                        let chunk = Bytes::copy_from_slice(&buf[..take]);
                        reader.consume(take);
                        remaining -= take as u64;
                        chunked.phase = ChunkPhase::Data { remaining };
                        return Ok(Some(chunk));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                        return Err(Error::MalformedProxyResponse(format!(
                            "proxy closed connection unexpectedly: {error}"
                        )));
                    }
                    Err(error) => {
                        return Err(Error::Body(format!("proxy stream read error: {error}")));
                    }
                }
            }
            ChunkPhase::DataCrlf => {
                let line = read_body_line(reader, 2).await?;
                if !line.is_empty() {
                    return Err(Error::MalformedProxyResponse(
                        "proxy chunk data was not followed by CRLF".into(),
                    ));
                }
                chunked.phase = ChunkPhase::Size;
            }
            ChunkPhase::Trailers { bytes, count } => {
                let Some(next) = read_trailer_line(reader, trailers, chunked, bytes, count).await?
                else {
                    return Ok(None);
                };
                chunked.phase = next;
            }
        }
    }
}

async fn read_trailer_line<S>(
    reader: &mut tokio::io::BufReader<PrefixedReader<S>>,
    trailers: &crate::body::SharedTrailers,
    chunked: &mut ChunkedDecoder,
    bytes: usize,
    count: usize,
) -> Result<Option<ChunkPhase>>
where
    S: tokio::io::AsyncRead + Unpin,
{
    let line = read_body_line(reader, MAX_TRAILER_LINE_LEN).await?;
    if line.is_empty() {
        if !chunked.trailers.is_empty() {
            let pending = std::mem::take(&mut chunked.trailers);
            trailers.store(pending);
        }
        return Ok(None);
    }
    let bytes = bytes.checked_add(line.len()).ok_or_else(|| {
        Error::MalformedProxyResponse("proxy trailers exceeded maximum size".into())
    })?;
    if bytes > MAX_TRAILER_TOTAL_BYTES {
        return Err(Error::MalformedProxyResponse(format!(
            "proxy trailers exceeded maximum size of {MAX_TRAILER_TOTAL_BYTES} bytes"
        )));
    }
    let count = count + 1;
    if count > MAX_TRAILER_COUNT {
        return Err(Error::MalformedProxyResponse(format!(
            "proxy response exceeded maximum trailer count of {MAX_TRAILER_COUNT}"
        )));
    }
    append_trailer_line(&mut chunked.trailers, &line)?;
    Ok(Some(ChunkPhase::Trailers { bytes, count }))
}

fn parse_chunk_size(line: &[u8]) -> Result<u64> {
    let size_bytes = line.split(|byte| *byte == b';').next().unwrap_or(&[]);
    let size_text = std::str::from_utf8(size_bytes)
        .map_err(|_| Error::MalformedProxyResponse("proxy chunk size is not ASCII".into()))?;
    let size_text = size_text.trim();
    if size_text.is_empty() || !size_text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::MalformedProxyResponse(
            "proxy sent an invalid chunk size".into(),
        ));
    }
    u64::from_str_radix(size_text, 16)
        .map_err(|_| Error::MalformedProxyResponse("proxy chunk size overflows".into()))
}

fn append_trailer_line(trailers: &mut http::HeaderMap, line: &[u8]) -> Result<()> {
    let colon = line.iter().position(|byte| *byte == b':').ok_or_else(|| {
        Error::MalformedProxyResponse(format!("invalid trailer line: {}", truncate_preview(line)))
    })?;
    let name = http::HeaderName::from_bytes(trim_ows(&line[..colon]))
        .map_err(|e| Error::MalformedProxyResponse(format!("invalid trailer name: {e}")))?;
    let value = http::HeaderValue::from_bytes(trim_ows(&line[colon + 1..]))
        .map_err(|e| Error::MalformedProxyResponse(format!("invalid trailer value: {e}")))?;
    trailers.append(name, value);
    Ok(())
}

/// Builds a streaming body that decodes bounded HTTP/1.1 response framing.
pub(crate) fn manual_response_body<S>(
    initial_buf: Vec<u8>,
    inner: S,
    method: &http::Method,
    status: http::StatusCode,
    headers: &[(String, Vec<u8>)],
    trailers: &crate::body::SharedTrailers,
) -> Result<BoxBytesStream>
where
    S: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let framing = response_body_framing(method, status, headers)?;
    let state = ManualResponseBody::new(initial_buf, inner, framing, trailers.clone());
    let stream = futures_util::stream::unfold(Some(state), |state| async move {
        let mut state = state?;
        match state.next_chunk().await {
            Ok(Some(chunk)) => Some((Ok(chunk), Some(state))),
            Ok(None) => None,
            Err(error) => Some((Err(error), None)),
        }
    });
    Ok(Box::pin(stream))
}

#[cfg(test)]
mod tests {
    use super::{
        build_proxy_tls_config, effective_timeout, host_header_for_url, manual_response_body,
        proxy_server_name, read_proxy_response, resolve_proxy_authorization, response_body_framing,
        write_proxy_request, BodyFraming,
    };
    use crate::body::SharedTrailers;
    use crate::error::Error;
    use crate::headers::Headers;
    use crate::timeout::TimeoutPhase;
    use std::time::{Duration, Instant};

    /// Simulates a peer that sends `data` then closes abruptly (no TLS
    /// `close_notify`), surfacing `UnexpectedEof` like rustls does.
    struct AbruptReader {
        data: std::io::Cursor<Vec<u8>>,
    }

    impl AbruptReader {
        fn new(data: &[u8]) -> Self {
            Self {
                data: std::io::Cursor::new(data.to_vec()),
            }
        }
    }

    impl tokio::io::AsyncRead for AbruptReader {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            use std::io::Read as _;
            let mut tmp = [0u8; 1024];
            match self.data.read(&mut tmp) {
                Ok(0) => std::task::Poll::Ready(Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "peer closed connection without sending TLS close_notify",
                ))),
                Ok(n) => {
                    buf.put_slice(&tmp[..n]);
                    std::task::Poll::Ready(Ok(()))
                }
                Err(e) => std::task::Poll::Ready(Err(e)),
            }
        }
    }

    #[test]
    fn response_body_framing_parses_declared_length() {
        let headers = vec![("Content-Length".to_owned(), b"42".to_vec())];
        assert_eq!(
            response_body_framing(&http::Method::GET, http::StatusCode::OK, &headers).unwrap(),
            BodyFraming::ContentLength(42)
        );
    }

    #[test]
    fn response_body_framing_prefers_chunked_over_content_length() {
        let headers = vec![
            ("Content-Length".to_owned(), b"42".to_vec()),
            ("Transfer-Encoding".to_owned(), b"chunked".to_vec()),
        ];
        assert_eq!(
            response_body_framing(&http::Method::GET, http::StatusCode::OK, &headers).unwrap(),
            BodyFraming::Chunked
        );
    }

    #[test]
    fn response_body_framing_is_close_delimited_without_length() {
        let headers = vec![("Content-Type".to_owned(), b"text/plain".to_vec())];
        assert_eq!(
            response_body_framing(&http::Method::GET, http::StatusCode::OK, &headers).unwrap(),
            BodyFraming::CloseDelimited
        );
    }

    #[test]
    fn response_body_framing_enforces_no_body_rules() {
        let headers = vec![("Content-Length".to_owned(), b"42".to_vec())];
        assert_eq!(
            response_body_framing(&http::Method::HEAD, http::StatusCode::OK, &headers).unwrap(),
            BodyFraming::Empty
        );
        for status in [101, 204, 205, 304] {
            let status = http::StatusCode::from_u16(status).unwrap();
            assert_eq!(
                response_body_framing(&http::Method::GET, status, &headers).unwrap(),
                BodyFraming::Empty,
                "status {status} must not carry a body"
            );
        }
    }

    #[test]
    fn response_body_framing_rejects_conflicting_or_invalid_lengths() {
        let conflicting = vec![
            ("Content-Length".to_owned(), b"1".to_vec()),
            ("Content-Length".to_owned(), b"2".to_vec()),
        ];
        assert!(
            response_body_framing(&http::Method::GET, http::StatusCode::OK, &conflicting).is_err()
        );
        let invalid = vec![("Content-Length".to_owned(), b"abc".to_vec())];
        assert!(response_body_framing(&http::Method::GET, http::StatusCode::OK, &invalid).is_err());
    }

    #[test]
    fn response_body_framing_requires_chunked_last() {
        let bad_order = vec![("Transfer-Encoding".to_owned(), b"chunked, gzip".to_vec())];
        assert!(
            response_body_framing(&http::Method::GET, http::StatusCode::OK, &bad_order).is_err()
        );
        let close_delimited = vec![("Transfer-Encoding".to_owned(), b"gzip".to_vec())];
        assert_eq!(
            response_body_framing(&http::Method::GET, http::StatusCode::OK, &close_delimited)
                .unwrap(),
            BodyFraming::CloseDelimited
        );
    }

    #[tokio::test]
    async fn proxy_body_stream_complete_body_survives_abrupt_close() {
        use futures_util::StreamExt as _;
        let headers = vec![("Content-Length".to_owned(), b"2".to_vec())];
        let trailers = SharedTrailers::new();
        let mut stream = manual_response_body(
            b"ok".to_vec(),
            AbruptReader::new(b""),
            &http::Method::GET,
            http::StatusCode::OK,
            &headers,
            &trailers,
        )
        .unwrap();
        let first = stream.next().await.expect("body chunk").expect("no error");
        assert_eq!(first.as_ref(), b"ok");
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn proxy_body_stream_truncated_body_still_errors() {
        use futures_util::StreamExt as _;
        let headers = vec![("Content-Length".to_owned(), b"2".to_vec())];
        let trailers = SharedTrailers::new();
        let mut stream = manual_response_body(
            Vec::new(),
            AbruptReader::new(b"o"),
            &http::Method::GET,
            http::StatusCode::OK,
            &headers,
            &trailers,
        )
        .unwrap();
        let first = stream.next().await.expect("body chunk").expect("no error");
        assert_eq!(first.as_ref(), b"o");
        let err = stream.next().await.expect("stream item").unwrap_err();
        assert!(
            matches!(err, Error::MalformedProxyResponse(_)),
            "truncation must stay an error, got: {err:?}"
        );
    }

    #[tokio::test]
    async fn proxy_body_stream_close_delimited_ends_at_eof() {
        use futures_util::StreamExt as _;
        let headers = vec![("Content-Type".to_owned(), b"text/plain".to_vec())];
        let trailers = SharedTrailers::new();
        let mut stream = manual_response_body(
            Vec::new(),
            AbruptReader::new(b"data"),
            &http::Method::GET,
            http::StatusCode::OK,
            &headers,
            &trailers,
        )
        .unwrap();
        let first = stream.next().await.expect("body chunk").expect("no error");
        assert_eq!(first.as_ref(), b"data");
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn manual_body_decodes_chunked_and_stores_trailers() {
        use futures_util::StreamExt as _;
        let headers = vec![("Transfer-Encoding".to_owned(), b"chunked".to_vec())];
        let trailers = SharedTrailers::new();
        let mut stream = manual_response_body(
            b"5\r\nhello\r\n0\r\nX-Trailer: yes\r\n\r\n".to_vec(),
            AbruptReader::new(b""),
            &http::Method::GET,
            http::StatusCode::OK,
            &headers,
            &trailers,
        )
        .unwrap();
        let mut body = Vec::new();
        while let Some(chunk) = stream.next().await {
            body.extend_from_slice(&chunk.expect("valid chunk"));
        }
        assert_eq!(body, b"hello");
        let trailers = trailers.get().expect("trailers arrive at EOF");
        assert_eq!(trailers.get("x-trailer").unwrap(), "yes");
    }

    #[tokio::test]
    async fn manual_body_omits_trailers_when_absent() {
        use futures_util::StreamExt as _;
        let headers = vec![("Transfer-Encoding".to_owned(), b"chunked".to_vec())];
        let trailers = SharedTrailers::new();
        let mut stream = manual_response_body(
            b"0\r\n\r\n".to_vec(),
            AbruptReader::new(b""),
            &http::Method::GET,
            http::StatusCode::OK,
            &headers,
            &trailers,
        )
        .unwrap();
        while stream.next().await.is_some() {}
        assert!(trailers.get().is_none());
    }

    #[test]
    fn effective_timeout_uses_the_smaller_phase_or_total_budget() {
        let deadline = Instant::now() + Duration::from_secs(2);
        let timeout = effective_timeout(Some(deadline), Some(Duration::from_secs(5)))
            .expect("deadline is in the future");
        assert!(timeout.is_some_and(|value| value <= Duration::from_secs(2)));
    }

    #[test]
    fn effective_timeout_uses_phase_budget_without_total() {
        assert_eq!(
            effective_timeout(None, Some(Duration::from_secs(3))).expect("phase budget is valid"),
            Some(Duration::from_secs(3))
        );
    }

    #[test]
    fn proxy_tls_server_name_accepts_ip_literals() {
        assert!(proxy_server_name("127.0.0.1").is_ok());
        assert!(proxy_server_name("proxy.example").is_ok());
    }

    #[test]
    fn expired_total_budget_is_classified_as_total() {
        let error = effective_timeout(
            Some(
                Instant::now()
                    .checked_sub(Duration::from_millis(1))
                    .expect("a millisecond is representable before now"),
            ),
            Some(Duration::from_secs(3)),
        )
        .expect_err("expired total must fail before the phase starts");
        assert!(matches!(
            error,
            Error::Timeout {
                phase: TimeoutPhase::Total,
                ..
            }
        ));
    }

    #[test]
    fn effective_timeout_rejects_deadline_at_now() {
        let error =
            effective_timeout(Some(Instant::now()), Some(Duration::from_secs(3))).unwrap_err();
        assert!(matches!(
            error,
            Error::Timeout {
                phase: TimeoutPhase::Total,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn read_proxy_response_returns_buffered_body_bytes() {
        let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(
            b"HTTP/1.1 200 OK\r\n\r\nbody".to_vec(),
        ));
        let head = read_proxy_response(&mut reader).await.unwrap();
        assert_eq!(head.version, http::Version::HTTP_11);
        assert_eq!(head.initial_buf, b"body");
        assert_eq!(head.reason_phrase.as_deref(), Some("OK"));
    }

    #[tokio::test]
    async fn read_proxy_response_preserves_obs_text_header_values() {
        let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(
            b"HTTP/1.1 200 OK\r\nX-Note: hi\x80\xff\r\n\r\nbody".to_vec(),
        ));
        let head = read_proxy_response(&mut reader).await.unwrap();
        assert_eq!(
            head.headers,
            vec![("X-Note".to_owned(), b"hi\x80\xff".to_vec())]
        );
        assert_eq!(head.initial_buf, b"body");
    }

    #[tokio::test]
    async fn write_proxy_request_chunks_unknown_length_streams() {
        use crate::body::RequestBody;
        use crate::headers::Headers;
        use bytes::Bytes;
        use futures_util::stream;
        use tokio::io::AsyncReadExt;

        let (mut client_io, mut server_io) = tokio::io::duplex(1024);
        write_proxy_request(
            &mut client_io,
            &http::Method::POST,
            "http://origin.example/upload",
            http::Version::HTTP_11,
            &Headers::new(),
            None,
            &Headers::new(),
            RequestBody::from_stream(
                stream::iter(vec![Ok(Bytes::from_static(b"ab")), Ok(Bytes::new())]),
                None,
            ),
            None,
        )
        .await
        .unwrap();
        drop(client_io);

        let mut wire = Vec::new();
        server_io.read_to_end(&mut wire).await.unwrap();
        assert!(wire
            .windows(b"Transfer-Encoding: chunked\r\n".len())
            .any(|w| { w == b"Transfer-Encoding: chunked\r\n" }));
        assert!(wire.ends_with(b"\r\n\r\n2\r\nab\r\n0\r\n\r\n"));
    }

    #[tokio::test]
    async fn truncated_status_line_is_rejected() {
        let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(b"HTTP/1.1 200".to_vec()));
        let error = read_proxy_response(&mut reader).await.unwrap_err();
        assert!(matches!(error, Error::MalformedProxyResponse(_)));
    }

    #[tokio::test]
    async fn truncated_header_section_is_rejected() {
        let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(
            b"HTTP/1.1 200 OK\r\nX-Only: one".to_vec(),
        ));
        let error = read_proxy_response(&mut reader).await.unwrap_err();
        assert!(matches!(error, Error::MalformedProxyResponse(_)));
    }

    #[tokio::test]
    async fn header_count_limit_admits_exactly_max() {
        use std::fmt::Write as _;

        const MAX_HEADER_COUNT: usize = 100;
        let mut wire = String::from("HTTP/1.1 200 OK\r\n");
        for i in 0..MAX_HEADER_COUNT {
            let _ = write!(wire, "X-H{i}: v\r\n");
        }
        wire.push_str("\r\n");
        let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(wire.into_bytes()));
        let head = read_proxy_response(&mut reader).await.unwrap();
        assert_eq!(head.headers.len(), MAX_HEADER_COUNT);

        let mut wire = String::from("HTTP/1.1 200 OK\r\n");
        for i in 0..=MAX_HEADER_COUNT {
            let _ = write!(wire, "X-H{i}: v\r\n");
        }
        wire.push_str("\r\n");
        let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(wire.into_bytes()));
        let error = read_proxy_response(&mut reader).await.unwrap_err();
        assert!(
            matches!(error, Error::MalformedProxyResponse(ref msg) if msg.contains("header count")),
            "unexpected error: {error}"
        );
    }

    #[tokio::test]
    async fn read_proxy_response_extracts_reason_phrase() {
        let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(
            b"HTTP/1.1 404 Not Found\r\n\r\n".to_vec(),
        ));
        let head = read_proxy_response(&mut reader).await.unwrap();
        assert_eq!(head.status, 404);
        assert_eq!(head.reason_phrase.as_deref(), Some("Not Found"));
    }

    #[tokio::test]
    async fn write_proxy_request_preserves_obs_text_header_values() {
        use crate::body::RequestBody;
        use crate::headers::Headers;
        use tokio::io::AsyncReadExt;

        // Valid obs-text header bytes must survive manual serialization.
        let mut map = http::HeaderMap::new();
        map.insert(
            http::HeaderName::from_static("x-note"),
            http::HeaderValue::from_bytes(&[b'h', b'i', 0x80]).expect("obs-text is a valid value"),
        );
        let headers = Headers::from(map);

        let (mut client_io, mut server_io) = tokio::io::duplex(1024);
        super::write_proxy_request(
            &mut client_io,
            &http::Method::GET,
            "http://origin.example/path",
            http::Version::HTTP_11,
            &headers,
            None,
            &Headers::new(),
            RequestBody::Empty,
            None,
        )
        .await
        .unwrap();
        drop(client_io);

        let mut wire = Vec::new();
        server_io.read_to_end(&mut wire).await.unwrap();
        let needle: &[u8] = b"x-note: hi\x80\r\n";
        assert!(
            wire.windows(needle.len()).any(|w| w == needle),
            "raw obs-text value must reach the wire, got: {:?}",
            String::from_utf8_lossy(&wire)
        );
    }

    #[tokio::test]
    async fn read_proxy_response_skips_bounded_interim_responses() {
        let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: </x>\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec(),
        ));
        let head = read_proxy_response(&mut reader).await.unwrap();
        assert_eq!(head.status, 200);
        assert_eq!(head.initial_buf, b"ok");

        let mut wire = Vec::new();
        for _ in 0..9 {
            wire.extend_from_slice(b"HTTP/1.1 100 Continue\r\n\r\n");
        }
        let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(wire));
        let error = read_proxy_response(&mut reader).await.unwrap_err();
        assert!(
            matches!(error, Error::MalformedProxyResponse(ref msg) if msg.contains("interim")),
            "unexpected error: {error}"
        );
    }

    #[tokio::test]
    async fn read_proxy_response_requires_strict_crlf_and_status_shape() {
        for malformed in [
            b"HTTP/1.1 200 OK\n\n".as_slice(),
            b"HTTP/2.0 200 OK\r\n\r\n".as_slice(),
            b"HTTP/1.1 +200 OK\r\n\r\n".as_slice(),
            b"HTTP/1.1 2000 OK\r\n\r\n".as_slice(),
            b"HTTP/1.1 20 OK\r\n\r\n".as_slice(),
            b"HTTP/1.1 200 OK\r\nX: a\rb\r\n\r\n".as_slice(),
        ] {
            let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(malformed.to_vec()));
            let error = read_proxy_response(&mut reader).await.unwrap_err();
            assert!(
                matches!(error, Error::MalformedProxyResponse(_)),
                "expected malformed proxy response, got: {error:?}"
            );
        }

        let mut reader =
            tokio::io::BufReader::new(std::io::Cursor::new(b"HTTP/1.0 200\r\n\r\n".to_vec()));
        let head = read_proxy_response(&mut reader).await.unwrap();
        assert_eq!(head.version, http::Version::HTTP_10);
        assert_eq!(head.status, 200);
        assert!(head.reason_phrase.is_none());
    }

    #[test]
    fn host_header_for_url_formats_authority() {
        assert_eq!(
            host_header_for_url(&url::Url::parse("http://[::1]:8080/").unwrap()),
            "[::1]:8080"
        );
        assert_eq!(
            host_header_for_url(&url::Url::parse("https://example.com/").unwrap()),
            "example.com"
        );
        assert_eq!(
            host_header_for_url(&url::Url::parse("https://example.com:8443/").unwrap()),
            "example.com:8443"
        );
    }

    #[tokio::test]
    async fn write_proxy_request_derives_host_for_origin_form() {
        use crate::body::RequestBody;
        use tokio::io::AsyncReadExt;

        let (mut client_io, mut server_io) = tokio::io::duplex(1024);
        write_proxy_request(
            &mut client_io,
            &http::Method::GET,
            "/path",
            http::Version::HTTP_11,
            &Headers::new(),
            None,
            &Headers::new(),
            RequestBody::Empty,
            Some("origin.example:8443"),
        )
        .await
        .unwrap();
        drop(client_io);
        let mut wire = Vec::new();
        server_io.read_to_end(&mut wire).await.unwrap();
        let text = String::from_utf8(wire).unwrap();
        assert!(text.starts_with("GET /path HTTP/1.1\r\n"), "got: {text}");
        assert!(
            text.contains("Host: origin.example:8443\r\n"),
            "got: {text}"
        );
    }

    #[test]
    fn resolve_proxy_authorization_prefers_configured_then_request_then_proxy_headers() {
        let mut proxy_headers = Headers::new();
        proxy_headers
            .insert("proxy-authorization", "Basic prox")
            .unwrap();
        let config = crate::proxy::Proxy::all("http://proxy.example:8080")
            .unwrap()
            .proxy_headers(proxy_headers.clone())
            .config()
            .clone();
        assert_eq!(
            resolve_proxy_authorization(None, &config).unwrap(),
            b"Basic prox"
        );
        let mut request_headers = Headers::new();
        request_headers
            .insert("proxy-authorization", "Basic req")
            .unwrap();
        assert_eq!(
            resolve_proxy_authorization(Some(&request_headers), &config).unwrap(),
            b"Basic req"
        );

        let authed = crate::proxy::Proxy::all("http://proxy.example:8080")
            .unwrap()
            .auth(crate::proxy::ProxyAuth::basic("user", "pass").unwrap())
            .proxy_headers(proxy_headers)
            .config()
            .clone();
        assert_eq!(
            resolve_proxy_authorization(Some(&request_headers), &authed).unwrap(),
            crate::proxy::ProxyAuth::basic("user", "pass")
                .unwrap()
                .header_value()
                .into_bytes()
        );
    }

    #[tokio::test]
    async fn write_proxy_request_emits_one_proxy_authorization() {
        use crate::body::RequestBody;
        use tokio::io::AsyncReadExt;

        let mut headers = Headers::new();
        headers.insert("Proxy-Authorization", "Basic req").unwrap();
        headers.insert("X-Origin", "1").unwrap();
        let mut proxy_headers = Headers::new();
        proxy_headers
            .insert("Proxy-Authorization", "Basic prox")
            .unwrap();
        proxy_headers.insert("X-Proxy", "1").unwrap();

        let (mut client_io, mut server_io) = tokio::io::duplex(1024);
        write_proxy_request(
            &mut client_io,
            &http::Method::GET,
            "http://origin.example/",
            http::Version::HTTP_11,
            &headers,
            Some(b"Basic resolved"),
            &proxy_headers,
            RequestBody::Empty,
            None,
        )
        .await
        .unwrap();
        drop(client_io);
        let mut wire = Vec::new();
        server_io.read_to_end(&mut wire).await.unwrap();
        let text = String::from_utf8(wire).unwrap();
        assert_eq!(
            text.matches("Proxy-Authorization:").count(),
            1,
            "got: {text}"
        );
        assert!(
            text.contains("Proxy-Authorization: Basic resolved\r\n"),
            "got: {text}"
        );
        assert!(text.contains("x-origin: 1\r\n"), "got: {text}");
        assert!(text.contains("x-proxy: 1\r\n"), "got: {text}");
        assert!(!text.contains("Basic req"), "got: {text}");
        assert!(!text.contains("Basic prox"), "got: {text}");
    }

    #[test]
    fn proxy_tls_config_clamps_alpn_to_http1_only() {
        // The proxy leg advertises HTTP/1.1 even with custom TLS settings.
        let custom = crate::tls::TlsConfig::builder().build();
        let with_custom =
            build_proxy_tls_config(Some(&custom)).expect("custom proxy TLS config builds");
        assert_eq!(with_custom.alpn_protocols, vec![b"http/1.1".to_vec()]);
    }

    #[test]
    fn proxy_tls_fallback_advertises_http1_only_with_roots() {
        let fallback = build_proxy_tls_config(None).expect("fallback proxy TLS config builds");
        assert_eq!(fallback.alpn_protocols, vec![b"http/1.1".to_vec()]);
    }

    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    #[test]
    fn forward_route_key_isolates_tls_policy_and_reuses_compatible() {
        use super::ForwardRouteKey;
        use crate::proxy::Proxy;
        use crate::tls::TlsConfig;

        let base = TlsConfig::builder().build();
        let strict_proxy = Proxy::all("http://proxy.example:8080")
            .unwrap()
            .with_proxy_tls_config(base.clone())
            .config()
            .clone();
        let weak_proxy = Proxy::all("http://proxy.example:8080")
            .unwrap()
            .with_proxy_tls_config(base.clone().danger_accept_invalid_certs(true))
            .config()
            .clone();
        let origin = url::Url::parse("http://origin.example/").unwrap();
        let strict_key = ForwardRouteKey::new(&strict_proxy, &origin, None, None);
        let strict_again = ForwardRouteKey::new(&strict_proxy, &origin, None, None);
        let weak_key = ForwardRouteKey::new(&weak_proxy, &origin, None, None);
        assert!(
            strict_key == strict_again,
            "compatible proxy TLS must reuse"
        );
        assert!(
            strict_key != weak_key,
            "weak proxy TLS must not alias strict route"
        );

        let key_a = ForwardRouteKey::new(&strict_proxy, &origin, None, None);
        let key_b = ForwardRouteKey::new(&strict_proxy, &origin, None, None);
        assert!(key_a == key_b);
    }

    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    #[test]
    fn forward_route_key_fragments_on_connection_policy() {
        use super::ForwardRouteKey;
        use crate::proxy::Proxy;
        use std::time::Duration;

        let origin = url::Url::parse("http://origin.example/").unwrap();
        let base = Proxy::all("http://proxy.example:8080").unwrap();
        let base_config = base.config();
        let base_key = ForwardRouteKey::new(&base_config, &origin, None, None);

        let other_origin = url::Url::parse("http://other.example/").unwrap();
        let authed = Proxy::all("http://proxy.example:8080")
            .unwrap()
            .auth(crate::proxy::ProxyAuth::basic("user", "pass").unwrap());
        let authed_config = authed.config();
        let other_proxy = Proxy::all("http://proxy2.example:8080").unwrap();
        let other_config = other_proxy.config();
        let mut headers = crate::headers::Headers::new();
        headers.insert("x-proxy-test", "1").unwrap();
        let with_headers = Proxy::all("http://proxy.example:8080")
            .unwrap()
            .proxy_headers(headers);
        let headers_config = with_headers.config();
        let pinned = Proxy::all("http://proxy.example:8080")
            .unwrap()
            .resolved_addresses(["127.0.0.1:8080".parse().unwrap()])
            .unwrap();
        let pinned_config = pinned.config();

        assert!(
            base_key != ForwardRouteKey::new(&base_config, &other_origin, None, None),
            "origin change must fragment forward identity"
        );
        assert!(
            base_key != ForwardRouteKey::new(&authed_config, &origin, None, None),
            "proxy auth change must fragment forward identity"
        );
        assert!(
            base_key != ForwardRouteKey::new(&other_config, &origin, None, None),
            "proxy endpoint change must fragment forward identity"
        );
        assert!(
            base_key != ForwardRouteKey::new(&headers_config, &origin, None, None),
            "proxy-only header change must fragment forward identity"
        );
        assert!(
            base_key != ForwardRouteKey::new(&pinned_config, &origin, None, None),
            "pinned proxy peer change must fragment forward identity"
        );
        assert!(
            base_key
                != ForwardRouteKey::new(
                    &base_config,
                    &origin,
                    Some(Duration::from_millis(100)),
                    None,
                ),
            "connect timeout change must fragment forward identity"
        );
        assert!(
            base_key
                != ForwardRouteKey::new(
                    &base_config,
                    &origin,
                    None,
                    Some(Duration::from_millis(100)),
                ),
            "proxy TLS timeout change must fragment forward identity"
        );

        let key_a = ForwardRouteKey::new(&base_config, &origin, None, None);
        let key_b = ForwardRouteKey::new(&base_config, &origin, None, None);
        assert!(key_a == key_b, "request-only mutations must not fragment");
    }
}
