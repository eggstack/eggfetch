//! Shared post-transport policy for successful responses.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;

use super::route::TransportRoute;
use crate::body::ResponseBody;
use crate::client::ClientInner;
use crate::error::Result;
use crate::pool::PoolGuard;
use crate::response::Response;
use crate::timeout::ResponseDeadline;

/// Attach response timeouts and the pool lease to the body.
/// The deadline is checked at the stream boundary without a Tokio timer.
pub(super) fn apply_timeouts_and_lease(
    response: &mut Response,
    mut guard: PoolGuard,
    read_timeout: Option<Duration>,
    total_deadline: Option<ResponseDeadline>,
) {
    // Keep timeout state in the private lease, not public `ResponseBody` variants.
    // The final raw or decoded stream reads it during consumption.
    guard.set_response_timeouts(read_timeout, total_deadline);
    if !guard.has_response_state() {
        drop(guard);
        return;
    }
    let body = std::mem::replace(&mut response.body, ResponseBody::buffered(Bytes::new()));
    let new_body = body.attach_lease(Arc::new(guard));
    response.set_body(new_body);
}

/// Joins every `Content-Encoding` field in wire order.
fn joined_content_encoding(headers: &http::HeaderMap) -> Result<Option<String>> {
    let mut joined: Option<String> = None;
    for value in headers.get_all("content-encoding") {
        let text = value.to_str().map_err(|_| {
            crate::error::Error::Decompression("non-UTF-8 content-encoding header".into())
        })?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        match &mut joined {
            Some(existing) => {
                existing.push_str(", ");
                existing.push_str(trimmed);
            }
            None => joined = Some(trimmed.to_owned()),
        }
    }
    Ok(joined)
}

/// Apply common metadata, decoding, size, timeout, and lease policy.
#[allow(
    clippy::too_many_arguments,
    reason = "the post-transport policy takes the response, the route facts and the limit inputs explicitly so one function owns the whole finalization sequence"
)]
pub(super) fn finalize_response(
    inner: &ClientInner,
    mut response: Response,
    route: TransportRoute,
    via_proxy: bool,
    decompression_enabled: bool,
    max_decoded_body_size: Option<usize>,
    max_decompression_ratio: Option<f64>,
    guard: PoolGuard,
    read_timeout: Option<Duration>,
    total_deadline: Option<ResponseDeadline>,
) -> Result<Response> {
    // Learn Alt-Svc only from verified HTTPS direct/standard/H3 routes.
    // Proxy, UDS, and SNI routes cannot install alternatives; logical origin stays authoritative.
    #[cfg(feature = "http3")]
    {
        let learnable = matches!(
            route,
            TransportRoute::Standard | TransportRoute::Direct | TransportRoute::H3
        );
        if learnable {
            super::h3_dispatch::learn_altsvc_from_response(
                inner,
                response.url(),
                response.headers(),
                via_proxy,
                true,
            );
        }
    }
    #[cfg(not(feature = "http3"))]
    let _ = (route, via_proxy);

    // Count captured 101 upgrades here; pooled logical requests use `PoolMetrics`.
    if response
        .network_stream()
        .is_some_and(crate::network_stream::NetworkStream::is_upgraded)
    {
        inner.transport_metrics.record_upgraded();
    }

    if decompression_enabled {
        let content_encoding = joined_content_encoding(response.headers())?;

        let limit = crate::compression::DecompressionLimit {
            max_decoded_body_size,
            max_decompression_ratio,
        };

        response = crate::response_decode::apply_decompression(
            response,
            content_encoding.as_deref(),
            limit,
        )?;
    }

    if let Some(max) = max_decoded_body_size {
        // Encoded streams merge this limit; only unencoded streams need a wrapper.
        // Avoid adding a second decoded-size layer.
        response.body = response.body.limit_decoded_size(max)?;
    }

    apply_timeouts_and_lease(&mut response, guard, read_timeout, total_deadline);

    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::{HeaderMap, HeaderValue};

    #[test]
    fn joined_content_encoding_preserves_all_fields_in_order() {
        let mut headers = HeaderMap::new();
        headers.append("content-encoding", HeaderValue::from_static("gzip"));
        headers.append("content-encoding", HeaderValue::from_static(" br "));
        assert_eq!(
            joined_content_encoding(&headers).unwrap().as_deref(),
            Some("gzip, br")
        );
    }

    #[test]
    fn joined_content_encoding_skips_empty_and_rejects_non_utf8() {
        let mut headers = HeaderMap::new();
        headers.append("content-encoding", HeaderValue::from_static(" "));
        headers.append("content-encoding", HeaderValue::from_static("gzip"));
        assert_eq!(
            joined_content_encoding(&headers).unwrap().as_deref(),
            Some("gzip")
        );

        let mut invalid = HeaderMap::new();
        invalid.append(
            "content-encoding",
            HeaderValue::from_bytes(&[0xff]).unwrap(),
        );
        let err = joined_content_encoding(&invalid).unwrap_err();
        assert_eq!(err.kind(), "decompression");
    }
}
