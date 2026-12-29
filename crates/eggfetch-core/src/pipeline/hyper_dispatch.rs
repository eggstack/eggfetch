//! Ordinary Hyper request dispatch for direct, custom-dialer, UDS, and SNI routes.

#[cfg(feature = "high-level-url")]
use super::prepare::resolve_request_uri;
use crate::body::RequestBody;
use crate::client::ClientInner;
use crate::error::{Error, Result};
use crate::headers::Headers;
#[cfg(feature = "high-level-url")]
use crate::response::Response;

/// Build a Hyper request from prepared parts.
///
/// # Errors
/// Returns [`Error::RequestBuild`] if construction fails.
pub(super) fn build_hyper_request(
    method: http::Method,
    uri: http::Uri,
    version: http::Version,
    headers: Headers,
    body: RequestBody,
) -> Result<http::Request<crate::transport::HyperRequestBody>> {
    build_http_request_owned(
        method,
        uri,
        version,
        headers,
        crate::transport::HyperRequestBody::new(body.into_http_body()),
    )
}

/// Build a request by moving an already-owned header map into the request.
pub(super) fn build_http_request_owned<B>(
    method: http::Method,
    uri: http::Uri,
    version: http::Version,
    headers: Headers,
    body: B,
) -> Result<http::Request<B>> {
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .version(version)
        .body(body)
        .map_err(|e| Error::RequestBuild(e.to_string()))?;
    *request.headers_mut() = headers.into_inner();
    Ok(request)
}

/// UDS route: configured Unix-domain-socket client.
#[cfg(all(feature = "high-level-url", feature = "advanced-routing"))]
pub(super) async fn send_uds_route(
    inner: &ClientInner,
    prepared: super::prepare::PreparedRequest,
) -> Result<Response> {
    #[cfg(all(unix, feature = "advanced-routing"))]
    {
        let super::prepare::PreparedRequest {
            method,
            uri,
            headers,
            body,
            version,
            url,
            transport_hints,
            timeout,
            remaining_total,
            ..
        } = prepared;
        let uds_client = inner
            .uds_client
            .as_ref()
            .ok_or_else(|| Error::Unsupported("UDS client not available".into()))?;
        let hyper_request = build_hyper_request(method, uri, version, headers, body)?;
        let send_future = crate::transport::uds::send_request(
            uds_client,
            hyper_request,
            url,
            transport_hints.trace.as_deref(),
            timeout.read,
            remaining_total,
        );
        super::send_with_total_timeout(send_future, remaining_total).await
    }
    #[cfg(not(unix))]
    {
        let _ = (inner, prepared);
        Err(Error::Unsupported(
            "Unix domain sockets are not supported on this platform".into(),
        ))
    }
}

/// Custom-dialer route: caller-supplied raw-stream client, with per-request
/// SNI override support.
#[cfg(all(feature = "high-level-url", feature = "advanced-routing"))]
pub(super) async fn send_custom_route(
    inner: &ClientInner,
    prepared: super::prepare::PreparedRequest,
) -> Result<Response> {
    let super::prepare::PreparedRequest {
        method,
        uri,
        headers,
        body,
        version,
        url,
        transport_hints,
        failure_context,
        timeout,
        remaining_total,
        ..
    } = prepared;
    let custom_client = if let Some(sni_hostname) = transport_hints.sni_hostname.as_deref() {
        inner.sni_custom_client(sni_hostname).await?
    } else {
        inner
            .custom_client
            .as_ref()
            .ok_or_else(|| Error::Unsupported("custom dialer client not available".into()))?
            .clone()
    };
    let hyper_request = build_hyper_request(method, uri, version, headers, body)?;
    let send_future = crate::transport::direct::send_request(
        &custom_client,
        hyper_request,
        url,
        transport_hints.trace.as_deref(),
        failure_context.as_deref(),
        timeout.read,
        remaining_total,
    );
    super::send_with_total_timeout(send_future, remaining_total).await
}

/// Specialized-direct route: static resolved destination or configured
/// direct connector (socket options / local address).
#[cfg(all(feature = "high-level-url", feature = "advanced-routing"))]
pub(super) async fn send_direct_route(
    inner: &ClientInner,
    prepared: super::prepare::PreparedRequest,
) -> Result<Response> {
    let super::prepare::PreparedRequest {
        method,
        uri,
        headers,
        body,
        version,
        url,
        transport_hints,
        failure_context,
        timeout,
        remaining_total,
        ..
    } = prepared;
    let resolved_client;
    let direct_client = if let Some(target) = transport_hints.resolved_target.as_ref() {
        let http_origin = crate::http_origin::HttpOrigin::from_url(&url).ok_or_else(|| {
            crate::http_origin::EffectivePortSubject::ResolvedDestination.requires_http_url()
        })?;
        resolved_client = inner
            .resolved_client(
                &http_origin,
                target,
                transport_hints.sni_hostname.as_deref(),
            )
            .await?;
        &resolved_client
    } else {
        inner
            .direct_client
            .as_ref()
            .ok_or_else(|| Error::Unsupported("direct client not available".into()))?
    };
    let hyper_request = build_hyper_request(method, uri, version, headers, body)?;
    let send_future = crate::transport::direct::send_direct_request(
        direct_client,
        hyper_request,
        url,
        transport_hints.trace.as_deref(),
        failure_context.as_deref(),
        timeout.read,
        remaining_total,
    );
    super::send_with_total_timeout(send_future, remaining_total).await
}

/// SNI-direct route: cached override client separating DNS/TCP from TLS.
#[cfg(all(feature = "high-level-url", feature = "advanced-routing"))]
pub(super) async fn send_sni_route(
    inner: &ClientInner,
    prepared: super::prepare::PreparedRequest,
) -> Result<Response> {
    let super::prepare::PreparedRequest {
        method,
        uri,
        headers,
        body,
        version,
        url,
        transport_hints,
        failure_context,
        timeout,
        remaining_total,
        ..
    } = prepared;
    let sni_hostname = transport_hints
        .sni_hostname
        .clone()
        .ok_or_else(|| Error::RequestBuild("SNI route selected without sni_hostname".into()))?;
    let sni_client = inner.sni_client(&sni_hostname).await?;
    let hyper_request = build_hyper_request(method, uri, version, headers, body)?;
    let send_future = crate::transport::direct::send_direct_request(
        &sni_client,
        hyper_request,
        url,
        transport_hints.trace.as_deref(),
        failure_context.as_deref(),
        timeout.read,
        remaining_total,
    );
    super::send_with_total_timeout(send_future, remaining_total).await
}

/// Send a request through the standard Hyper client.
#[cfg(feature = "high-level-url")]
pub(super) async fn send_hyper_request(
    inner: &ClientInner,
    prepared: super::prepare::PreparedRequest,
) -> Result<Response> {
    let super::prepare::PreparedRequest {
        method,
        url,
        headers,
        body,
        version,
        remaining_total,
        transport_hints,
        failure_context,
        timeout,
        ..
    } = prepared;
    let hyper_client = inner.hyper_client.as_ref().ok_or_else(|| {
        crate::http_version::missing_client_error(inner.config.http_version_policy)
    })?;

    let uri = resolve_request_uri(&url, &transport_hints)?;
    let hyper_request = build_hyper_request(method, uri, version, headers, body)?;

    let send_future = crate::transport::direct::send_request(
        hyper_client,
        hyper_request,
        url,
        transport_hints.trace.as_deref(),
        failure_context.as_deref(),
        timeout.read,
        remaining_total,
    );

    super::send_with_total_timeout(send_future, remaining_total).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_hyper_request_carries_method_uri_version_headers() {
        let mut headers = Headers::new();
        headers.insert("x-custom", "keep").unwrap();
        let uri: http::Uri = "https://example.com/path".parse().unwrap();
        let req = build_hyper_request(
            http::Method::GET,
            uri.clone(),
            http::Version::HTTP_11,
            headers,
            RequestBody::Empty,
        )
        .expect("hyper request builds");
        assert_eq!(req.method(), &http::Method::GET);
        assert_eq!(req.uri(), &uri);
        assert_eq!(req.version(), http::Version::HTTP_11);
        assert_eq!(req.headers().get("x-custom").unwrap(), "keep");
    }
}
