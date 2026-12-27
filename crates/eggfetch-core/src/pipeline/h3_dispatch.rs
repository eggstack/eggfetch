//! HTTP/3 dispatch, discovery, fallback, and metrics.

use super::hyper_dispatch::send_hyper_request;
use crate::body::RequestBody;
use crate::client::ClientInner;
use crate::error::{Error, Result};
use crate::transport::http3::H3AltTarget;

/// Resolve an Alt-Svc-discovered H3 target for `Auto` discovery.
pub(super) fn h3_discovered_target(
    inner: &ClientInner,
    url: &url::Url,
) -> Option<crate::transport::http3::H3AltTarget> {
    if url.scheme() != "https" {
        return None;
    }
    let origin = crate::transport::alt_svc::AltSvcOrigin::from_url(url)?;
    let now = std::time::Instant::now();
    let (fresh, expired) = inner.alt_svc_state.cache().get_fresh_counted(&origin, now);
    if expired {
        inner.transport_metrics.record_altsvc_expired();
    }
    let entry = fresh?;
    // Suppression skips a broken alternative without changing retry policy.
    if inner
        .alt_svc_state
        .suppressor()
        .is_suppressed(&origin, entry.generation, now)
    {
        inner.transport_metrics.record_h3_suppressed();
        return None;
    }
    Some(crate::transport::http3::H3AltTarget {
        alt_host: entry.alt_host,
        alt_port: entry.alt_port,
        sni_host: origin.host().to_owned(),
        generation: Some(entry.generation),
    })
}

/// Learn Alt-Svc advertisements from a response when trustworthy.
pub(super) fn learn_altsvc_from_response(
    inner: &ClientInner,
    url: &url::Url,
    headers: &http::HeaderMap,
    via_proxy: bool,
    route_learnable: bool,
) {
    if url.scheme() != "https" || via_proxy || !route_learnable {
        return;
    }
    // Alt-Svc learning requires verified certificate and hostname policy.
    let tls_authenticated = match inner.config.tls_config.as_ref() {
        Some(cfg) => cfg.verify_certificate() && cfg.verify_hostname(),
        None => true,
    };
    if inner.tls_config_error.is_some() {
        inner.transport_metrics.record_altsvc_rejected();
        return;
    }
    let ctx = crate::transport::alt_svc::AltSvcLearnContext {
        is_https: true,
        tls_authenticated,
        via_proxy: false,
        origin_matches_hop: true,
    };
    if !ctx.trustworthy() {
        inner.transport_metrics.record_altsvc_rejected();
        return;
    }
    let Some(origin) = crate::transport::alt_svc::AltSvcOrigin::from_url(url) else {
        inner.transport_metrics.record_altsvc_rejected();
        return;
    };
    let values: Vec<String> = headers
        .get_all("alt-svc")
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    if values.is_empty() {
        return;
    }
    let now = std::time::Instant::now();
    let (outcome, had_cleared) = inner
        .alt_svc_state
        .cache()
        .learn_counted(&origin, &values, now);
    match outcome {
        crate::transport::alt_svc::AltSvcLearnOutcome::Learned => {
            inner.transport_metrics.record_altsvc_learned();
            if let Some(entry) = inner.alt_svc_state.cache().get_fresh(&origin, now) {
                inner
                    .alt_svc_state
                    .suppressor()
                    .note_new_advertisement(&origin, entry.generation);
            }
        }
        crate::transport::alt_svc::AltSvcLearnOutcome::Cleared => {
            if had_cleared {
                inner.transport_metrics.record_altsvc_cleared();
            }
        }
        crate::transport::alt_svc::AltSvcLearnOutcome::Rejected => {
            inner.transport_metrics.record_altsvc_rejected();
        }
        crate::transport::alt_svc::AltSvcLearnOutcome::Absent => {}
    }
}

/// Decide whether the H3 route applies and resolve discovery state.
#[allow(
    clippy::fn_params_excessive_bools,
    reason = "H3 discovery gating mirrors the route-selection flag vector so precedence stays directly testable"
)]
pub(super) fn decide_h3_use(
    inner: &ClientInner,
    url: &url::Url,
    has_uds: bool,
    has_proxy: bool,
    has_sni: bool,
    has_custom: bool,
    has_direct_no_proxy: bool,
) -> (bool, Option<H3AltTarget>) {
    use crate::HttpVersionPolicy;
    match inner.config.http_version_policy {
        HttpVersionPolicy::Http3Only => (true, None),
        _ if inner.config.h3_discovery_enabled.is_enabled() => {
            if has_uds || has_proxy || has_sni || has_custom || has_direct_no_proxy {
                (false, None)
            } else if let Some(target) = h3_discovered_target(inner, url) {
                (true, Some(target))
            } else {
                (false, None)
            }
        }
        _ => (false, None),
    }
}

/// H3 route: attempt QUIC dispatch with suppression and safe fallback.
#[allow(
    clippy::too_many_lines,
    reason = "H3 attempt keeps suppression/fallback accounting in one place so the orchestration match arm stays a single call"
)]
pub(super) async fn send_h3_route(
    inner: &ClientInner,
    prepared: super::prepare::PreparedRequest,
    h3_alt: Option<H3AltTarget>,
) -> Result<crate::response::Response> {
    let super::prepare::PreparedRequest {
        method,
        url,
        uri,
        headers,
        body,
        version,
        transport_hints,
        proxied_target,
        #[cfg(feature = "proxy")]
        effective_proxy,
        decompression_enabled,
        max_decoded_body_size,
        max_decompression_ratio,
        timeout: hop_timeout,
        remaining_total,
        deadline,
        failure_context,
    } = prepared;
    let h3_connector = inner.h3_connector.as_ref().ok_or_else(|| {
        Error::Unsupported("HTTP/3 connector not available; ensure http3 feature is enabled".into())
    })?;
    let is_explicit = h3_alt.is_none();
    let fallback_body: Option<RequestBody> = if is_explicit {
        None
    } else {
        match &body {
            RequestBody::Empty => Some(RequestBody::Empty),
            RequestBody::Bytes(b) => Some(RequestBody::Bytes(b.clone())),
            RequestBody::Stream { .. } => None,
        }
    };
    let mut builder = http::Request::builder()
        .method(method.clone())
        .uri(uri.clone())
        .version(version);
    for (name, value) in headers.iter() {
        builder = builder.header(name, value);
    }
    let h3_request = builder
        .body(body)
        .map_err(|e| Error::RequestBuild(e.to_string()))?;
    // Boxing keeps the QUIC handshake state out of the shared dispatch future.
    let h3_alt_clone = h3_alt.clone();
    let connect_budget = hop_timeout.connect;
    let h3_future = Box::pin(h3_connector.send_request_with_alt(
        h3_request,
        url.clone(),
        h3_alt_clone.clone(),
        connect_budget,
    ));
    // The outer total deadline is monotonic; expiry is not a route failure.
    let h3_outcome: std::result::Result<
        crate::response::Response,
        crate::transport::http3::H3DispatchError,
    > = match remaining_total {
        Some(dur) => {
            let started = std::time::Instant::now();
            match tokio::time::timeout(dur, h3_future).await {
                Ok(r) => r,
                Err(_) => Err(crate::transport::http3::H3DispatchError::for_total_timeout(
                    started.elapsed(),
                )),
            }
        }
        None => h3_future.await,
    };
    match h3_outcome {
        Ok(resp) => {
            if let Some(origin) = crate::transport::alt_svc::AltSvcOrigin::from_url(&url) {
                inner.alt_svc_state.suppressor().record_success(&origin);
            }
            Ok(resp)
        }
        Err(dispatch) => {
            let suppressible = !is_explicit
                && !dispatch.draining
                && !matches!(
                    dispatch.failure_class,
                    crate::transport::alt_svc::H3FailureClass::Other
                );
            if suppressible {
                if let Some(origin) = crate::transport::alt_svc::AltSvcOrigin::from_url(&url) {
                    let generation = h3_alt_clone
                        .as_ref()
                        .and_then(|a| a.generation)
                        .unwrap_or(0);
                    inner.alt_svc_state.suppressor().record_failure(
                        &origin,
                        generation,
                        std::time::Instant::now(),
                        dispatch.failure_class,
                    );
                }
            }
            if is_explicit {
                return Err(dispatch.error);
            }
            // Fallback requires a pre-commit route failure and a replayable body.
            let can_fallback = dispatch.safe_for_fallback()
                && fallback_body.is_some()
                && !matches!(
                    dispatch.failure_class,
                    crate::transport::alt_svc::H3FailureClass::Other
                );
            if can_fallback {
                inner.transport_metrics.record_h3_fallback();
                if let Some(context) = failure_context.as_ref() {
                    context.clear();
                }
                let Some(fb_body) = fallback_body else {
                    return Err(dispatch.error);
                };
                let fallback = super::prepare::PreparedRequest {
                    method,
                    url,
                    uri,
                    headers,
                    body: fb_body,
                    version,
                    transport_hints,
                    proxied_target,
                    #[cfg(feature = "proxy")]
                    effective_proxy,
                    decompression_enabled,
                    max_decoded_body_size,
                    max_decompression_ratio,
                    timeout: hop_timeout,
                    remaining_total,
                    deadline,
                    failure_context,
                };
                send_hyper_request(inner, fallback).await
            } else {
                Err(dispatch.error)
            }
        }
    }
}
