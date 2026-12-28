//! Incoming HTTP responses with buffered or streaming body access.

use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::{Bytes, BytesMut};
use futures_core::Stream;
use http::{HeaderMap, StatusCode, Version};
use url::Url;

use crate::body::{BoxBytesStream, ResponseBody, SharedTrailers};
use crate::error::Result;
use crate::network_stream::NetworkStream;

/// Metadata snapshot of a redirect response, without its body.
#[derive(Clone)]
pub struct HistoryEntry {
    status: StatusCode,
    version: Version,
    headers: HeaderMap,
    url: Url,
    reason_phrase: String,
}

impl std::fmt::Debug for HistoryEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HistoryEntry")
            .field("status", &self.status)
            .field("version", &self.version)
            .field("headers", &redacted_headers(&self.headers))
            .field("url", &redacted_url(&self.url))
            .field("reason_phrase", &self.reason_phrase)
            .finish()
    }
}

impl HistoryEntry {
    #[cfg(feature = "redirects")]
    pub(crate) fn from_response(response: &Response) -> Self {
        let reason = response
            .wire_reason_phrase
            .clone()
            .or_else(|| response.status.canonical_reason().map(str::to_owned))
            .unwrap_or_default();
        Self {
            status: response.status,
            version: response.version,
            headers: response.headers.clone(),
            url: response.url.clone(),
            reason_phrase: reason,
        }
    }

    /// Returns the HTTP status code.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// Returns the HTTP version.
    #[must_use]
    pub fn version(&self) -> Version {
        self.version
    }

    /// Returns the response headers.
    #[must_use]
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// Returns the URL.
    #[must_use]
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// Returns the reason phrase.
    #[must_use]
    pub fn reason_phrase(&self) -> &str {
        &self.reason_phrase
    }
}

/// An HTTP response with a single-consumption body.
///
/// Trailers become available after the body reaches EOF; partial reads do
/// not report trailer state.
pub struct Response {
    status: StatusCode,
    version: Version,
    headers: HeaderMap,
    url: Url,
    wire_content_encoding: Option<String>,
    wire_content_length: Option<String>,
    wire_reason_phrase: Option<String>,
    pub(crate) body: ResponseBody,
    history: Vec<HistoryEntry>,
    trailers: SharedTrailers,
    network_stream: Option<NetworkStream>,
}

impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("version", &self.version)
            .field("headers", &redacted_headers(&self.headers))
            .field("url", &redacted_url(&self.url))
            .field("wire_content_encoding", &self.wire_content_encoding)
            .field("wire_content_length", &self.wire_content_length)
            .field("wire_reason_phrase", &self.wire_reason_phrase)
            .field("body", &self.body)
            .field("history", &self.history)
            .field(
                "trailers",
                &self.trailers.get().map(|h| redacted_headers(&h)),
            )
            .field(
                "network_stream",
                &self.network_stream.as_ref().map(|_| "..."),
            )
            .finish()
    }
}

fn redacted_headers(headers: &HeaderMap) -> HeaderMap {
    crate::redact::redact_headers(headers)
}

fn redacted_url(url: &Url) -> String {
    crate::redact::redact_url(url)
}

impl Response {
    pub(crate) fn new(
        status: StatusCode,
        version: Version,
        headers: HeaderMap,
        url: Url,
        body: ResponseBody,
    ) -> Self {
        let mut joined_encoding: Option<String> = None;
        for value in headers.get_all("content-encoding") {
            let Ok(text) = value.to_str() else {
                #[cfg(feature = "tracing")]
                tracing::debug!("eggfetch: dropped non-UTF8 content-encoding");
                continue;
            };
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            match &mut joined_encoding {
                Some(existing) => {
                    existing.push_str(", ");
                    existing.push_str(trimmed);
                }
                None => joined_encoding = Some(trimmed.to_owned()),
            }
        }
        let wire_content_encoding = joined_encoding;
        // Keep this lazy so valid values do not emit drop traces.
        #[allow(
            clippy::unnecessary_lazy_evaluations,
            reason = "the trace event must fire only when the value is dropped, so the lazy closure is not equivalent to eager evaluation"
        )]
        let wire_content_length = headers
            .get("content-length")
            .and_then(|value| {
                value.to_str().ok().or_else(|| {
                    #[cfg(feature = "tracing")]
                    tracing::debug!("eggfetch: dropped non-UTF8 content-length");
                    None
                })
            })
            .map(ToOwned::to_owned);
        Self {
            status,
            version,
            headers,
            url,
            wire_content_encoding,
            wire_content_length,
            wire_reason_phrase: None,
            body,
            history: Vec::new(),
            trailers: SharedTrailers::new(),
            network_stream: None,
        }
    }

    pub(crate) fn set_body(&mut self, body: ResponseBody) {
        self.body = body;
    }

    pub(crate) fn set_trailers(&mut self, trailers: SharedTrailers) {
        self.trailers = trailers;
    }

    /// Returns trailers after the body reaches EOF, preserving duplicates.
    ///
    /// Returns `None` before EOF, when absent, or after an earlier body error.
    #[must_use]
    pub fn trailers(&self) -> Option<HeaderMap> {
        self.trailers.get()
    }

    /// Returns the HTTP status code.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// Returns the HTTP version.
    #[must_use]
    pub fn version(&self) -> Version {
        self.version
    }

    /// Returns the response headers.
    #[must_use]
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// Returns a mutable reference to the response headers.
    pub fn headers_mut(&mut self) -> &mut HeaderMap {
        &mut self.headers
    }

    /// Returns the original wire `Content-Encoding`, even after decompression.
    #[must_use]
    pub fn wire_content_encoding(&self) -> Option<&str> {
        self.wire_content_encoding.as_deref()
    }

    /// Returns the original wire `Content-Length`, if present.
    #[must_use]
    pub fn wire_content_length(&self) -> Option<&str> {
        self.wire_content_length.as_deref()
    }

    /// Parses the original wire `Content-Length`, if valid.
    #[must_use]
    pub fn content_length(&self) -> Option<u64> {
        self.wire_content_length.as_deref()?.parse().ok()
    }

    /// Returns the original HTTP/1.x wire reason phrase, if present.
    #[must_use]
    pub fn wire_reason_phrase(&self) -> Option<&str> {
        self.wire_reason_phrase.as_deref()
    }

    #[allow(
        dead_code,
        reason = "the wire reason phrase is only set by the proxy and CONNECT transports, which are compiled out when the proxy feature is disabled"
    )]
    pub(crate) fn set_wire_reason_phrase(&mut self, reason: Option<String>) {
        self.wire_reason_phrase = reason;
    }

    /// Returns the final URL of the response (after any redirects).
    #[must_use]
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// Returns the redirect history (prior responses in order).
    #[must_use]
    pub fn history(&self) -> &[HistoryEntry] {
        &self.history
    }

    /// Returns a mutable reference to the redirect history.
    pub fn history_mut(&mut self) -> &mut Vec<HistoryEntry> {
        &mut self.history
    }

    /// Set the redirect history.
    #[cfg(feature = "redirects")]
    pub(crate) fn set_history(&mut self, history: Vec<HistoryEntry>) {
        self.history = history;
    }

    /// Returns `true` if the status code indicates success (2xx).
    #[must_use]
    pub fn is_success(&self) -> bool {
        self.status.is_success()
    }

    /// Returns a reference to the response body.
    #[must_use]
    pub fn body(&self) -> &ResponseBody {
        &self.body
    }

    /// Returns a mutable reference to the response body.
    pub fn body_mut(&mut self) -> &mut ResponseBody {
        &mut self.body
    }

    /// Consume the response and collect the body bytes.
    ///
    /// # Errors
    /// Returns an error if the body was consumed or a stream chunk fails.
    pub async fn bytes(&mut self) -> Result<Bytes> {
        self.body.bytes().await
    }

    /// Consume the response and return the body as a UTF-8 string.
    ///
    /// # Errors
    ///
    /// Returns an error if the body is not valid UTF-8 or has already
    /// been consumed.
    pub async fn text(&mut self) -> Result<String> {
        self.body.text().await
    }

    /// Consume and deserialize the response body as JSON.
    ///
    /// # Errors
    /// Returns a body error or [`crate::Error::JsonDeserialize`].
    #[cfg(feature = "json")]
    pub async fn json<T: serde::de::DeserializeOwned>(&mut self) -> Result<T> {
        let bytes = self.bytes().await?;
        serde_json::from_slice(&bytes).map_err(|error| {
            crate::Error::JsonDeserialize(format!(
                "invalid JSON at line {}, column {}",
                error.line(),
                error.column()
            ))
        })
    }

    /// Consume the response body as a stream of byte chunks.
    ///
    /// # Errors
    /// Returns an error if the body was already consumed.
    pub fn bytes_stream(&mut self) -> Result<BoxBytesStream> {
        self.body.bytes_stream()
    }

    /// Consume the response body as encoded byte chunks.
    ///
    /// Raw and decoded body access are mutually exclusive.
    ///
    /// # Errors
    /// Returns an error if the body was already consumed.
    pub fn raw_bytes_stream(&mut self) -> Result<BoxBytesStream> {
        self.body.raw_bytes_stream()
    }

    /// Consume the response body as UTF-8 lines without trailing newlines.
    ///
    /// # Errors
    /// Returns an error if consumed or if a chunk is invalid UTF-8.
    pub fn text_lines(&mut self) -> Result<impl Stream<Item = Result<String>>> {
        let byte_stream = self.bytes_stream()?;
        Ok(LineStream::new(byte_stream))
    }

    /// Returns the network stream handle, if available.
    #[must_use]
    pub fn network_stream(&self) -> Option<&NetworkStream> {
        self.network_stream.as_ref()
    }

    /// Returns a mutable reference to the network stream handle.
    pub fn network_stream_mut(&mut self) -> Option<&mut NetworkStream> {
        self.network_stream.as_mut()
    }

    /// Take the network stream, leaving the rest of the response intact.
    #[must_use]
    pub fn take_network_stream(&mut self) -> Option<NetworkStream> {
        self.network_stream.take()
    }

    /// Set the network stream handle for this response.
    pub(crate) fn set_network_stream(&mut self, stream: NetworkStream) {
        self.network_stream = Some(stream);
    }

    /// Consume the response and return its network stream, if any.
    #[must_use]
    pub fn into_network_stream(self) -> Option<NetworkStream> {
        self.network_stream
    }
}

/// Stream adapter that splits a byte stream into text lines.
struct LineStream {
    stream: BoxBytesStream,
    buffer: BytesMut,
}

const MAX_LINE_LENGTH: usize = 1024 * 1024;

impl LineStream {
    fn new(stream: BoxBytesStream) -> Self {
        Self {
            stream,
            buffer: BytesMut::new(),
        }
    }
}

fn line_too_long() -> crate::error::Error {
    crate::error::Error::Body(format!(
        "response line exceeded maximum length of {MAX_LINE_LENGTH} bytes"
    ))
}

fn finish_line(mut line: &[u8]) -> Result<String> {
    if let Some(stripped) = line.strip_suffix(b"\r") {
        line = stripped;
    }
    std::str::from_utf8(line)
        .map(str::to_owned)
        .map_err(|e| crate::error::Error::Body(e.to_string()))
}

impl Stream for LineStream {
    type Item = Result<String>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            // Enforce the cap even when one chunk contains multiple lines.
            if let Some(pos) = self.buffer.iter().position(|&b| b == b'\n') {
                if pos > MAX_LINE_LENGTH {
                    return Poll::Ready(Some(Err(line_too_long())));
                }
                let line_bytes = self.buffer.split_to(pos + 1);
                let line = finish_line(&line_bytes[..line_bytes.len() - 1])?;
                return Poll::Ready(Some(Ok(line)));
            }

            if self.buffer.len() > MAX_LINE_LENGTH {
                return Poll::Ready(Some(Err(line_too_long())));
            }

            match Pin::new(&mut self.stream).poll_next(cx) {
                Poll::Ready(Some(Ok(chunk))) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    // Reject overlong lines before extending the buffer.
                    if self.buffer.len().saturating_add(chunk.len()) > MAX_LINE_LENGTH {
                        let remaining = MAX_LINE_LENGTH.saturating_sub(self.buffer.len());
                        let prefix = &chunk[..remaining.min(chunk.len())];
                        if !prefix.contains(&b'\n') {
                            if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
                                if self.buffer.len() + pos > MAX_LINE_LENGTH {
                                    return Poll::Ready(Some(Err(line_too_long())));
                                }
                            } else {
                                return Poll::Ready(Some(Err(line_too_long())));
                            }
                        }
                    }
                    self.buffer.extend_from_slice(&chunk);
                }
                Poll::Ready(Some(Err(e))) => return Poll::Ready(Some(Err(e))),
                Poll::Ready(None) => {
                    if self.buffer.is_empty() {
                        return Poll::Ready(None);
                    }
                    let remaining = std::mem::take(&mut self.buffer);
                    if remaining.len() > MAX_LINE_LENGTH {
                        return Poll::Ready(Some(Err(line_too_long())));
                    }
                    let line = finish_line(&remaining)?;
                    return Poll::Ready(Some(Ok(line)));
                }
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    #[test]
    fn response_debug_redacts_sensitive_headers_and_url_parts() {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", HeaderValue::from_static("Bearer secret"));
        headers.insert("set-cookie", HeaderValue::from_static("session=secret"));
        let response = Response::new(
            StatusCode::FOUND,
            Version::HTTP_11,
            headers,
            Url::parse("https://user:pass@example.com/path?token=secret#fragment").unwrap(),
            ResponseBody::buffered(Bytes::new()),
        );
        let rendered = format!("{response:?}");
        assert!(!rendered.contains("secret"));
        assert!(!rendered.contains("user:pass"));
        assert!(rendered.contains("https://example.com/path"));
    }

    #[test]
    fn response_retains_wire_content_metadata_without_changing_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("content-encoding", HeaderValue::from_static("gzip"));
        headers.insert("content-length", HeaderValue::from_static("42"));
        let response = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            headers,
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::new()),
        );

        assert_eq!(response.wire_content_encoding(), Some("gzip"));
        assert_eq!(response.wire_content_length(), Some("42"));
        assert_eq!(
            response.headers().get("content-encoding"),
            Some(&HeaderValue::from_static("gzip"))
        );
        assert_eq!(
            response.headers().get("content-length"),
            Some(&HeaderValue::from_static("42"))
        );
        assert_eq!(response.content_length(), Some(42));
    }

    #[test]
    fn response_joins_repeated_wire_content_encoding_values() {
        let mut headers = HeaderMap::new();
        headers.append("content-encoding", HeaderValue::from_static("gzip"));
        headers.append("content-encoding", HeaderValue::from_static(" br "));
        headers.append("content-encoding", HeaderValue::from_static(""));
        let response = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            headers,
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::new()),
        );

        assert_eq!(response.wire_content_encoding(), Some("gzip, br"));
    }

    #[test]
    fn response_drops_non_utf8_wire_content_encoding_values() {
        let mut headers = HeaderMap::new();
        headers.append(
            "content-encoding",
            HeaderValue::from_bytes(&[0xff]).unwrap(),
        );
        headers.append("content-encoding", HeaderValue::from_static("gzip"));
        let response = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            headers,
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::new()),
        );

        assert_eq!(response.wire_content_encoding(), Some("gzip"));
    }

    #[test]
    fn invalid_wire_content_length_is_not_inferred() {
        let mut headers = HeaderMap::new();
        headers.insert("content-length", HeaderValue::from_static("not-a-number"));
        let response = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            headers,
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::from_static(b"1234")),
        );
        assert_eq!(response.content_length(), None);
    }

    #[cfg(feature = "json")]
    #[tokio::test]
    async fn response_json_deserializes_once_and_classifies_parse_errors() {
        let mut response = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::from_static(br#"{"key":"value"}"#)),
        );
        let value: serde_json::Value = response.json().await.unwrap();
        assert_eq!(value["key"], "value");
        assert!(matches!(response.bytes().await, Err(crate::Error::Body(_))));

        let mut invalid = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::from_static(b"{not-json")),
        );
        let error = invalid.json::<serde_json::Value>().await.unwrap_err();
        assert_eq!(error.kind(), "json_deserialize");
        assert!(!error.to_string().contains("not-json"));
    }
    use futures_util::StreamExt;

    #[tokio::test]
    async fn response_bytes_and_text() {
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::from("hello")),
        );
        assert!(resp.is_success());
        let text = resp.text().await.unwrap();
        assert_eq!(text, "hello");
    }

    #[tokio::test]
    async fn response_streaming_bytes_collect() {
        let chunks = vec![Ok(Bytes::from("hello ")), Ok(Bytes::from("world"))];
        let stream = Box::pin(futures_util::stream::iter(chunks));
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(stream),
        );
        let bytes = resp.bytes().await.unwrap();
        assert_eq!(bytes, "hello world");
    }

    #[tokio::test]
    async fn response_text_lines_rejects_unbounded_line() {
        let stream = Box::pin(futures_util::stream::iter(vec![Ok(Bytes::from(vec![
            b'a'; MAX_LINE_LENGTH + 1
        ]))]));
        let mut response = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(stream),
        );
        let mut lines = response.text_lines().unwrap();
        let error = lines.next().await.unwrap().unwrap_err();
        assert!(matches!(error, crate::error::Error::Body(_)));
    }

    #[tokio::test]
    async fn response_text_lines_rejects_overlong_line_after_valid_line() {
        // The length cap also applies to a second line in the same chunk.
        let mut payload = b"ok\n".to_vec();
        payload.extend_from_slice(&vec![b'a'; MAX_LINE_LENGTH + 1]);
        payload.push(b'\n');
        let stream = Box::pin(futures_util::stream::iter(vec![Ok(Bytes::from(payload))]));
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(stream),
        );
        let mut lines = resp.text_lines().unwrap();
        assert_eq!(lines.next().await.unwrap().unwrap(), "ok");
        let error = lines.next().await.unwrap().unwrap_err();
        assert!(matches!(error, crate::error::Error::Body(_)));
    }

    #[tokio::test]
    async fn response_text_lines_rejects_unbounded_terminal_line() {
        // Enforce the line cap on the unterminated final line too.
        let stream = Box::pin(futures_util::stream::iter(vec![Ok(Bytes::from(vec![
            b'a'; MAX_LINE_LENGTH + 1
        ]))]));
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(stream),
        );
        let mut lines = resp.text_lines().unwrap();
        let error = lines.next().await.unwrap().unwrap_err();
        assert!(matches!(error, crate::error::Error::Body(_)));
    }

    #[tokio::test]
    async fn response_bytes_stream_yields_chunks() {
        let chunks = vec![Ok(Bytes::from("a")), Ok(Bytes::from("b"))];
        let stream = Box::pin(futures_util::stream::iter(chunks));
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(stream),
        );
        let mut stream = resp.bytes_stream().unwrap();
        assert_eq!(stream.next().await.unwrap().unwrap(), "a");
        assert_eq!(stream.next().await.unwrap().unwrap(), "b");
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn response_text_lines_basic() {
        let chunks = vec![Ok(Bytes::from("line1\nline2\nline3\n"))];
        let stream = Box::pin(futures_util::stream::iter(chunks));
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(stream),
        );
        let mut lines = resp.text_lines().unwrap();
        assert_eq!(lines.next().await.unwrap().unwrap(), "line1");
        assert_eq!(lines.next().await.unwrap().unwrap(), "line2");
        assert_eq!(lines.next().await.unwrap().unwrap(), "line3");
        assert!(lines.next().await.is_none());
    }

    #[tokio::test]
    async fn response_text_lines_crlf() {
        let chunks = vec![Ok(Bytes::from("line1\r\nline2\r\n"))];
        let stream = Box::pin(futures_util::stream::iter(chunks));
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(stream),
        );
        let mut lines = resp.text_lines().unwrap();
        assert_eq!(lines.next().await.unwrap().unwrap(), "line1");
        assert_eq!(lines.next().await.unwrap().unwrap(), "line2");
        assert!(lines.next().await.is_none());
    }

    #[tokio::test]
    async fn response_text_lines_across_chunks() {
        let chunks = vec![
            Ok(Bytes::from("hel")),
            Ok(Bytes::from("lo\nwor")),
            Ok(Bytes::from("ld\n")),
        ];
        let stream = Box::pin(futures_util::stream::iter(chunks));
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(stream),
        );
        let mut lines = resp.text_lines().unwrap();
        assert_eq!(lines.next().await.unwrap().unwrap(), "hello");
        assert_eq!(lines.next().await.unwrap().unwrap(), "world");
        assert!(lines.next().await.is_none());
    }

    #[tokio::test]
    async fn response_text_lines_no_trailing_newline() {
        let chunks = vec![Ok(Bytes::from("hello"))];
        let stream = Box::pin(futures_util::stream::iter(chunks));
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(stream),
        );
        let mut lines = resp.text_lines().unwrap();
        assert_eq!(lines.next().await.unwrap().unwrap(), "hello");
        assert!(lines.next().await.is_none());
    }

    #[test]
    fn trailers_absent_initially() {
        let resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::new()),
        );
        assert!(resp.trailers().is_none());
    }

    #[test]
    fn trailers_preserve_duplicate_multi_value() {
        use crate::body::SharedTrailers;
        let shared = SharedTrailers::new();
        let mut map = HeaderMap::new();
        map.append("x-trailer", HeaderValue::from_static("a"));
        map.append("x-trailer", HeaderValue::from_static("b"));
        map.insert("x-single", HeaderValue::from_static("v"));
        shared.store(map);
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::buffered(Bytes::new()),
        );
        resp.set_trailers(shared);
        let trailers = resp.trailers().expect("trailers present");
        let values: Vec<_> = trailers
            .get_all("x-trailer")
            .iter()
            .map(|v| v.to_str().unwrap().to_owned())
            .collect();
        assert_eq!(values, vec!["a", "b"]);
        assert_eq!(trailers.get("x-single").unwrap(), "v");
    }

    #[tokio::test]
    async fn trailers_available_after_bytes_collection() {
        use crate::body::SharedTrailers;

        let shared = SharedTrailers::new();
        let shared_for_stream = shared.clone();
        let stream = Box::pin(futures_util::stream::unfold(0, move |step| {
            let shared_for_stream = shared_for_stream.clone();
            async move {
                if step == 0 {
                    Some((Ok(Bytes::from("hello")), 1))
                } else if step == 1 {
                    let mut map = HeaderMap::new();
                    map.insert("x-done", HeaderValue::from_static("yes"));
                    shared_for_stream.store(map);
                    None
                } else {
                    None
                }
            }
        }));
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(stream),
        );
        resp.set_trailers(shared);
        assert!(
            resp.trailers().is_none(),
            "partial consumption reports None"
        );
        let bytes = resp.bytes().await.unwrap();
        assert_eq!(bytes, "hello");
        assert_eq!(
            resp.trailers().unwrap().get("x-done").unwrap(),
            "yes",
            "trailers available after body completion"
        );
    }

    #[tokio::test]
    async fn partial_consumption_does_not_falsely_report_trailers() {
        let stream = Box::pin(futures_util::stream::iter(vec![Ok(Bytes::from("a"))]));
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(stream),
        );
        let mut s = resp.bytes_stream().unwrap();
        assert_eq!(s.next().await.unwrap().unwrap(), "a");
        assert!(resp.trailers().is_none());
    }

    #[tokio::test]
    async fn body_error_before_trailers_leaves_no_trailers() {
        use crate::body::SharedTrailers;
        let shared = SharedTrailers::new();
        let stream = Box::pin(futures_util::stream::iter(vec![
            Ok(Bytes::from("a")),
            Err(crate::error::Error::Body("boom".into())),
        ]));
        let mut resp = Response::new(
            StatusCode::OK,
            Version::HTTP_11,
            HeaderMap::new(),
            Url::parse("http://example.com").unwrap(),
            ResponseBody::streaming(stream),
        );
        resp.set_trailers(shared);
        let err = resp.bytes().await.unwrap_err();
        assert!(matches!(err, crate::error::Error::Body(_)));
        assert!(
            resp.trailers().is_none(),
            "body errors must not fabricate trailer state"
        );
    }
}
