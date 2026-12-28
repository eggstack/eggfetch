//! Content-encoding negotiation and decoder wrapping.

use bytes::Bytes;

use crate::body::ResponseBody;
use crate::compression::DecompressionLimit;
use crate::error::Result;
use crate::response::Response;

/// Decompress a response body when a content-encoding is present.
pub(crate) fn apply_decompression(
    mut response: Response,
    content_encoding: Option<&str>,
    limit: DecompressionLimit,
) -> Result<Response> {
    // Validate before choosing the buffered or streaming path.
    if content_encoding.is_some() {
        limit.validate()?;
    }
    if let Some(ce) = content_encoding {
        crate::compression::validate_content_encodings(ce)?;
    }

    let old_body = std::mem::replace(&mut response.body, ResponseBody::buffered(Bytes::new()));
    let mut decoder_applied = false;
    let new_body = match old_body {
        ResponseBody::Streaming { stream, lease } => {
            if let Some(ce) = content_encoding.filter(|value| !value.trim().is_empty()) {
                if crate::compression::parse_content_encodings(ce).is_some() {
                    // Keep the lease attached so its timeout policy covers the decoded stream.
                    decoder_applied = true;
                    if let Some(lease) = lease {
                        ResponseBody::encoded_streaming_with_lease(
                            stream,
                            lease,
                            ce.to_owned(),
                            limit,
                        )
                    } else {
                        ResponseBody::encoded_streaming(stream, ce.to_owned(), limit)
                    }
                } else {
                    ResponseBody::Streaming { stream, lease }
                }
            } else {
                ResponseBody::Streaming { stream, lease }
            }
        }
        ResponseBody::Buffered { bytes } => {
            if let Some(ce) = content_encoding {
                let decompressed = crate::compression::decompress_buffered(&bytes, ce, limit)?;
                decoder_applied = crate::compression::parse_content_encodings(ce).is_some();
                ResponseBody::buffered(decompressed)
            } else {
                ResponseBody::Buffered { bytes }
            }
        }
        ResponseBody::Consumed => ResponseBody::Consumed,
        body @ ResponseBody::EncodedStreaming { .. } => body,
    };
    response.set_body(new_body);

    if decoder_applied {
        response.headers_mut().remove("content-encoding");
        response.headers_mut().remove("content-length");
    }

    Ok(response)
}

#[cfg(all(test, feature = "compression-gzip"))]
mod tests {
    use super::*;
    use http::{HeaderMap, HeaderValue, StatusCode, Version};
    use url::Url;

    #[test]
    fn automatic_decompression_strips_visible_headers_but_keeps_wire_metadata() {
        let mut headers = HeaderMap::new();
        headers.insert("content-encoding", HeaderValue::from_static("gzip"));
        headers.insert("content-length", HeaderValue::from_static("42"));
        let response = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            headers,
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(Box::pin(futures_util::stream::empty())),
        );

        let response =
            apply_decompression(response, Some("gzip"), DecompressionLimit::default()).unwrap();

        assert!(response.headers().get("content-encoding").is_none());
        assert!(response.headers().get("content-length").is_none());
        assert_eq!(response.wire_content_encoding(), Some("gzip"));
        assert_eq!(response.wire_content_length(), Some("42"));
    }

    #[test]
    fn buffered_decompression_keeps_wire_metadata() {
        use std::io::Write;

        let mut gzip_encoder =
            flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gzip_encoder.write_all(b"body").unwrap();
        let encoded = gzip_encoder.finish().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("content-encoding", HeaderValue::from_static("gzip"));
        headers.insert(
            "content-length",
            HeaderValue::from_str(&encoded.len().to_string()).unwrap(),
        );
        let response = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            headers,
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::from(encoded)),
        );

        let response =
            apply_decompression(response, Some("gzip"), DecompressionLimit::default()).unwrap();

        assert_eq!(response.wire_content_encoding(), Some("gzip"));
        assert!(response.wire_content_length().is_some());
    }

    #[test]
    fn identity_encoding_preserves_visible_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("content-encoding", HeaderValue::from_static("identity"));
        headers.insert("content-length", HeaderValue::from_static("4"));
        let response = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            headers,
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::from_static(b"body")),
        );

        let response =
            apply_decompression(response, Some("identity"), DecompressionLimit::default()).unwrap();

        assert_eq!(
            response.headers().get("content-encoding"),
            Some(&HeaderValue::from_static("identity"))
        );
        assert_eq!(
            response.headers().get("content-length"),
            Some(&HeaderValue::from_static("4"))
        );
    }

    #[test]
    fn empty_encoded_buffered_body_uses_decompression_path() {
        let mut headers = HeaderMap::new();
        headers.insert("content-encoding", HeaderValue::from_static("gzip"));
        let response = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            headers,
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::new()),
        );

        let response =
            apply_decompression(response, Some("gzip"), DecompressionLimit::default()).unwrap();
        assert!(response.body().is_empty());
        assert!(response.headers().get("content-encoding").is_none());
    }

    #[tokio::test]
    async fn empty_encoded_streaming_response_decodes_to_empty() {
        for status in [StatusCode::OK, StatusCode::NO_CONTENT] {
            let mut headers = HeaderMap::new();
            headers.insert("content-encoding", HeaderValue::from_static("gzip"));
            let response = Response::new(
                status,
                Version::HTTP_11,
                headers,
                Url::parse("http://example.com").unwrap(),
                ResponseBody::streaming(Box::pin(futures_util::stream::empty::<Result<Bytes>>())),
            );

            let mut response =
                apply_decompression(response, Some("gzip"), DecompressionLimit::default()).unwrap();

            assert!(response.headers().get("content-encoding").is_none());
            assert!(response.body_mut().bytes().await.unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn identity_streaming_response_keeps_decoded_size_limit() {
        let mut headers = HeaderMap::new();
        headers.insert("content-encoding", HeaderValue::from_static("identity"));
        let response = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            headers,
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(Box::pin(futures_util::stream::iter(vec![
                Ok(Bytes::from_static(b"ab")),
                Ok(Bytes::from_static(b"cd")),
            ]))),
        );

        let mut response =
            apply_decompression(response, Some("identity"), DecompressionLimit::default()).unwrap();

        assert!(matches!(response.body(), ResponseBody::Streaming { .. }));
        let mut body = std::mem::replace(response.body_mut(), ResponseBody::Consumed)
            .limit_decoded_size(3)
            .unwrap();
        assert_eq!(
            body.bytes().await.unwrap_err().kind(),
            "decoded_body_too_large"
        );
    }

    #[cfg(feature = "compression-brotli")]
    #[tokio::test]
    async fn repeated_wire_content_encodings_record_and_decode() {
        use std::io::Write;

        let plain = b"stacked gzip and brotli";
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gzip.write_all(plain).unwrap();
        let gzipped = gzip.finish().unwrap();
        let params = brotli::enc::BrotliEncoderParams::default();
        let mut encoded = Vec::new();
        brotli::BrotliCompress(&mut &gzipped[..], &mut encoded, &params).unwrap();

        let mut headers = HeaderMap::new();
        headers.append("content-encoding", HeaderValue::from_static("gzip"));
        headers.append("content-encoding", HeaderValue::from_static("br"));
        let response = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            headers,
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::from(encoded)),
        );
        let encoding = response.wire_content_encoding().map(str::to_owned);
        assert_eq!(encoding.as_deref(), Some("gzip, br"));

        let mut response =
            apply_decompression(response, encoding.as_deref(), DecompressionLimit::default())
                .unwrap();
        assert_eq!(
            response.body_mut().bytes().await.unwrap(),
            Bytes::from_static(plain)
        );
    }
}
