//! Streaming and buffered response-body decompression for supported content codings.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::sync::OnceLock;

use crate::body::BoxBytesStream;
use crate::error::{Error, Result};

/// Limits applied during response body decompression.
#[derive(Debug, Clone, Copy, Default)]
pub struct DecompressionLimit {
    /// Hard limit on total decoded bytes.
    pub(crate) max_decoded_body_size: Option<usize>,
    /// Ratio of decoded bytes to compressed bytes after which
    /// decompression is rejected.
    pub(crate) max_decompression_ratio: Option<f64>,
}

impl DecompressionLimit {
    /// Create a new limit with both fields set to `None` (unlimited).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            max_decoded_body_size: None,
            max_decompression_ratio: None,
        }
    }

    /// Returns `true` if neither limit is set.
    #[must_use]
    pub fn is_unlimited(&self) -> bool {
        self.max_decoded_body_size.is_none() && self.max_decompression_ratio.is_none()
    }

    /// Returns the configured maximum decoded body size, if any.
    #[must_use]
    pub fn max_decoded_body_size(&self) -> Option<usize> {
        self.max_decoded_body_size
    }

    /// Returns the configured maximum decompression ratio, if any.
    #[must_use]
    pub fn max_decompression_ratio(&self) -> Option<f64> {
        self.max_decompression_ratio
    }

    /// Validate the decompression ratio.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Decompression`] if `max_decompression_ratio` is not
    /// finite and positive. This is the runtime counterpart to
    /// [`Self::try_new`] for limits constructed via struct literal.
    pub fn validate(&self) -> Result<()> {
        if let Some(ratio) = self.max_decompression_ratio {
            if !ratio.is_finite() || ratio <= 0.0 {
                return Err(Error::Decompression(
                    "invalid max_decompression_ratio: must be finite and positive".into(),
                ));
            }
        }
        Ok(())
    }

    /// Create a limit with validation for the decompression ratio.
    ///
    /// # Errors
    ///
    /// Returns an error if `max_decompression_ratio` is not finite and
    /// positive.
    pub fn try_new(
        max_decoded_body_size: Option<usize>,
        max_decompression_ratio: Option<f64>,
    ) -> crate::error::Result<Self> {
        if let Some(ratio) = max_decompression_ratio {
            if !ratio.is_finite() || ratio <= 0.0 {
                return Err(crate::error::Error::RequestBuild(
                    "max_decompression_ratio must be finite and positive".into(),
                ));
            }
        }
        Ok(Self {
            max_decoded_body_size,
            max_decompression_ratio,
        })
    }
}

/// Maximum nested content-encoding depth.
const MAX_NESTING_DEPTH: usize = 4;

/// A content coding identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentCoding {
    /// gzip (RFC 1952)
    Gzip,
    /// deflate (RFC 9110 §8.4.1.2: the zlib wrapper, RFC 1950; raw
    /// deflate streams, RFC 1951, are accepted as a lenient fallback)
    Deflate,
    /// brotli (RFC 7932)
    Brotli,
    /// zstd (RFC 8478)
    Zstd,
}

impl ContentCoding {
    /// Return the wire identifier for this encoding.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gzip => "gzip",
            Self::Deflate => "deflate",
            Self::Brotli => "br",
            Self::Zstd => "zstd",
        }
    }

    /// Parse a wire identifier into a `ContentCoding`.
    fn from_wire(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "gzip" | "x-gzip" => Some(Self::Gzip),
            "deflate" => Some(Self::Deflate),
            "br" => Some(Self::Brotli),
            "zstd" => Some(Self::Zstd),
            _ => None,
        }
    }

    /// Returns `true` when the token is the RFC 9110 §8.4 `identity`
    /// content-coding, which means "no encoding" and decodes to itself.
    fn is_identity(token: &str) -> bool {
        token.trim().eq_ignore_ascii_case("identity")
    }
}

/// Generate the `Accept-Encoding` header value for the compiled-in
/// features. Returns `None` if no compression features are enabled.
#[must_use]
pub fn accept_encoding_value() -> Option<&'static str> {
    static VALUE: OnceLock<Option<Box<str>>> = OnceLock::new();

    VALUE
        .get_or_init(|| {
            // Advertise only compiled-in decoders; otherwise a compliant server
            // may send a response this client cannot decode.
            #[allow(
                clippy::vec_init_then_push,
                reason = "the advertised codings are pushed under per-codec feature gates, so a vec! literal cannot express the compiled-in subset"
            )]
            {
                #[allow(
                    unused_mut,
                    reason = "only the feature-gated codec pushes mutate this binding, so it is immutable when no codec is compiled in"
                )]
                let mut parts: Vec<&str> = Vec::new();

                #[cfg(feature = "compression-gzip")]
                parts.push("gzip");
                #[cfg(feature = "compression-deflate")]
                parts.push("deflate");
                #[cfg(feature = "compression-brotli")]
                parts.push("br");
                #[cfg(feature = "compression-zstd")]
                parts.push("zstd");

                (!parts.is_empty()).then(|| parts.join(", ").into_boxed_str())
            }
        })
        .as_deref()
}

/// Parse validated `Content-Encoding` values in wire order (outermost first).
/// Skips `identity`; call [`validate_content_encodings`] first because unknown
/// tokens are ignored here. Returns `None` when no decoding is needed.
pub(crate) fn parse_content_encodings(header: &str) -> Option<Vec<ContentCoding>> {
    let encodings: Vec<ContentCoding> = header
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty() && !ContentCoding::is_identity(s))
        .filter_map(ContentCoding::from_wire)
        .collect();

    if encodings.is_empty() {
        None
    } else {
        Some(encodings)
    }
}

/// Check whether all `Content-Encoding` tokens are supported; `identity` is valid.
///
/// # Errors
///
/// Returns [`Error::UnsupportedContentEncoding`] for an unsupported token.
pub fn validate_content_encodings(header_value: &str) -> Result<()> {
    for token in header_value.split(',') {
        let token = token.trim();
        if token.is_empty() || ContentCoding::is_identity(token) {
            continue;
        }
        if ContentCoding::from_wire(token).is_none() {
            return Err(Error::UnsupportedContentEncoding(token.to_string()));
        }
    }
    Ok(())
}

/// Wrap a stream with decoders for its `Content-Encoding` values.
/// Decoders run in reverse wire order; disabled or empty coding returns the stream.
///
/// # Errors
///
/// Returns an error for unsupported codings, decoder failures, excessive nesting,
/// or configured decoded-size and ratio limits.
pub fn decompress_stream(
    stream: BoxBytesStream,
    content_encoding: Option<&str>,
    decompression_enabled: bool,
    limit: DecompressionLimit,
) -> Result<BoxBytesStream> {
    if !decompression_enabled {
        return Ok(stream);
    }

    let header = match content_encoding {
        Some(h) if !h.trim().is_empty() => h,
        _ => return Ok(stream),
    };

    // Validate limits before decoding so buffered and streaming paths agree.
    limit.validate()?;

    // Validate the full header before parsing so both paths reject unsupported
    // codings before checking nesting depth.
    validate_content_encodings(header)?;

    let Some(encodings) = parse_content_encodings(header) else {
        return Ok(stream);
    };

    if encodings.len() > MAX_NESTING_DEPTH {
        return Err(Error::Decompression(format!(
            "content encoding nesting depth {} exceeds maximum {}",
            encodings.len(),
            MAX_NESTING_DEPTH
        )));
    }

    // Per-layer limits catch intermediate expansion; the final limit catches
    // cumulative expansion against wire size. Both are needed for stacked codings.
    let mut current = stream;
    let mut outer_counter = None;
    for encoding in encodings.into_iter().rev() {
        let counting = CountingStream::new(current);
        let counter = counting.counter();
        current = Box::pin(EmptyDecoderGuard::new(
            make_decoder(Box::pin(counting), encoding)?,
            Arc::clone(&counter),
        ));
        if outer_counter.is_none() {
            outer_counter = Some(Arc::clone(&counter));
        }

        // Check each layer against its own input to catch hidden intermediate expansion.
        if let Some(max_ratio) = limit.max_decompression_ratio {
            current = Box::pin(LimitingStream::new(
                current,
                DecompressionLimit {
                    max_decoded_body_size: None,
                    max_decompression_ratio: Some(max_ratio),
                },
                counter,
            ));
        }
    }

    if limit.is_unlimited() {
        return Ok(current);
    }

    let Some(outer_counter) = outer_counter else {
        return Ok(current);
    };
    Ok(Box::pin(LimitingStream::new(current, limit, outer_counter)))
}

/// Decompress a buffered body synchronously.
///
/// # Errors
///
/// Returns an error for unsupported codings, decode failures, or exceeded limits.
#[allow(
    clippy::too_many_lines,
    reason = "the buffered decoder keeps the limit validation, the per-coding decode branches and the final size/ratio verdicts in one linear pass"
)]
pub fn decompress_buffered(
    data: &[u8],
    content_encoding: &str,
    limit: DecompressionLimit,
) -> Result<bytes::Bytes> {
    // Validate limits before decoding so buffered and streaming paths agree.
    limit.validate()?;
    // Validate before the pass-through so unsupported codings still fail.
    validate_content_encodings(content_encoding)?;

    let encodings = parse_content_encodings(content_encoding);
    let Some(encodings) = encodings else {
        return Ok(bytes::Bytes::copy_from_slice(data));
    };

    if encodings.len() > MAX_NESTING_DEPTH {
        return Err(Error::Decompression(format!(
            "content encoding nesting depth {} exceeds maximum {}",
            encodings.len(),
            MAX_NESTING_DEPTH
        )));
    }

    if data.is_empty() {
        return Ok(bytes::Bytes::new());
    }

    let compressed_len = data.len();
    let wire_ratio_limit = ratio_output_limit(compressed_len, limit.max_decompression_ratio);
    let wire_ratio_is_tighter = match (limit.max_decoded_body_size, wire_ratio_limit) {
        (Some(size), Some(ratio)) => ratio <= size,
        (None, Some(_)) => true,
        _ => false,
    };
    let total_layers = encodings.len();

    #[allow(
        unused_mut,
        reason = "the buffer is reassigned only by the feature-gated decode branches, so it stays immutable when no codec is compiled in"
    )]
    let mut current = bytes::Bytes::copy_from_slice(data);
    #[allow(
        clippy::never_loop,
        reason = "every coding in the list is decoded in order and the body aborts through `?`/`return` instead of an explicit break"
    )]
    for (layer_index, encoding) in encodings.into_iter().rev().enumerate() {
        #[allow(
            unused_variables,
            reason = "the per-layer final flag is only consumed by compiled-in codec branches, so lean builds without compression features leave it unused"
        )]
        let is_final = layer_index + 1 == total_layers;
        match encoding {
            ContentCoding::Gzip | ContentCoding::Deflate => {
                #[cfg(any(feature = "compression-gzip", feature = "compression-deflate"))]
                {
                    let layer_input_len = current.len();
                    let (output_limit, ratio_is_tighter) = layer_output_limit(
                        is_final,
                        limit.max_decoded_body_size,
                        ratio_output_limit(layer_input_len, limit.max_decompression_ratio),
                    );
                    current =
                        sync_decode_flate2(&current, encoding, output_limit, ratio_is_tighter)?;
                    check_layer_ratio(
                        current.len(),
                        layer_input_len,
                        limit.max_decompression_ratio,
                    )?;
                }
                #[cfg(not(any(feature = "compression-gzip", feature = "compression-deflate")))]
                {
                    return Err(Error::UnsupportedContentEncoding(encoding.as_str().into()));
                }
            }
            ContentCoding::Brotli => {
                #[cfg(feature = "compression-brotli")]
                {
                    let layer_input_len = current.len();
                    let (output_limit, ratio_is_tighter) = layer_output_limit(
                        is_final,
                        limit.max_decoded_body_size,
                        ratio_output_limit(layer_input_len, limit.max_decompression_ratio),
                    );
                    current = sync_decode_brotli(&current, output_limit, ratio_is_tighter)?;
                    check_layer_ratio(
                        current.len(),
                        layer_input_len,
                        limit.max_decompression_ratio,
                    )?;
                }
                #[cfg(not(feature = "compression-brotli"))]
                {
                    return Err(Error::UnsupportedContentEncoding(encoding.as_str().into()));
                }
            }
            ContentCoding::Zstd => {
                #[cfg(feature = "compression-zstd")]
                {
                    let layer_input_len = current.len();
                    let (output_limit, ratio_is_tighter) = layer_output_limit(
                        is_final,
                        limit.max_decoded_body_size,
                        ratio_output_limit(layer_input_len, limit.max_decompression_ratio),
                    );
                    current = sync_decode_zstd(&current, output_limit, ratio_is_tighter)?;
                    check_layer_ratio(
                        current.len(),
                        layer_input_len,
                        limit.max_decompression_ratio,
                    )?;
                }
                #[cfg(not(feature = "compression-zstd"))]
                {
                    return Err(Error::UnsupportedContentEncoding(encoding.as_str().into()));
                }
            }
        }
    }

    // Keep the final wire-size checks separate so a ratio violation retains
    // its error kind when the size limit is also tight.
    let size_violated = limit
        .max_decoded_body_size
        .is_some_and(|max| current.len() > max);
    let ratio_violated = limit.max_decompression_ratio.is_some_and(|max_ratio| {
        compressed_len > 0 && {
            #[allow(
                clippy::cast_precision_loss,
                reason = "the final ratio only compares decoded against wire bytes, where f64 rounding above 2^53 cannot flip the threshold"
            )]
            let ratio = current.len() as f64 / compressed_len as f64;
            ratio > max_ratio
        }
    });
    if size_violated && ratio_violated {
        if wire_ratio_is_tighter {
            return Err(Error::DecompressionRatioExceeded);
        }
        return Err(Error::DecodedBodyTooLarge);
    }
    if size_violated {
        return Err(Error::DecodedBodyTooLarge);
    }
    if ratio_violated {
        return Err(Error::DecompressionRatioExceeded);
    }

    Ok(current)
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "byte counts only feed a ratio budget and the finite non-negative result is clamped to usize"
)]
fn ratio_output_limit(input_len: usize, max_ratio: Option<f64>) -> Option<usize> {
    let ratio = max_ratio?;
    if !ratio.is_finite() || ratio <= 0.0 {
        return None;
    }
    let limit = (input_len as f64 * ratio).ceil();
    Some(if limit >= usize::MAX as f64 {
        usize::MAX
    } else {
        limit.min(usize::MAX as f64) as usize
    })
}

#[cfg(any(
    feature = "compression-gzip",
    feature = "compression-deflate",
    feature = "compression-brotli",
    feature = "compression-zstd"
))]
fn layer_output_limit(
    is_final: bool,
    max_size: Option<usize>,
    ratio_limit: Option<usize>,
) -> (Option<usize>, bool) {
    if is_final {
        let output_limit = match (max_size, ratio_limit) {
            (Some(size), Some(ratio)) => Some(size.min(ratio)),
            (Some(size), None) | (None, Some(size)) => Some(size),
            (None, None) => None,
        };
        (
            output_limit,
            ratio_limit.is_some_and(|ratio| Some(ratio) == output_limit),
        )
    } else {
        (ratio_limit, ratio_limit.is_some())
    }
}

#[cfg(any(
    feature = "compression-gzip",
    feature = "compression-deflate",
    feature = "compression-brotli",
    feature = "compression-zstd"
))]
fn check_layer_ratio(decoded_len: usize, input_len: usize, max_ratio: Option<f64>) -> Result<()> {
    if let Some(max_ratio) = max_ratio {
        if input_len > 0 {
            #[allow(
                clippy::cast_precision_loss,
                reason = "layer ratio compares decoded against compressed bytes; f64 rounding above 2^53 cannot flip the threshold"
            )]
            let ratio = decoded_len as f64 / input_len as f64;
            if ratio > max_ratio {
                return Err(Error::DecompressionRatioExceeded);
            }
        }
    }
    Ok(())
}

/// Drain a synchronous decoder in fixed-size chunks up to `output_limit`.
#[cfg(any(
    feature = "compression-gzip",
    feature = "compression-deflate",
    feature = "compression-brotli",
    feature = "compression-zstd"
))]
fn sync_read_limited<R: std::io::Read>(
    mut reader: R,
    output_limit: Option<usize>,
    ratio_is_tighter: bool,
) -> Result<bytes::Bytes> {
    let mut output = Vec::new();
    let mut buf = [0u8; 8 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| Error::Decompression(e.to_string()))?;
        if n == 0 {
            break;
        }
        output.extend_from_slice(&buf[..n]);
        if output_limit.is_some_and(|limit| output.len() > limit) {
            return Err(if ratio_is_tighter {
                Error::DecompressionRatioExceeded
            } else {
                Error::DecodedBodyTooLarge
            });
        }
    }
    Ok(bytes::Bytes::from(output))
}

/// Synchronously decode a single layer of gzip or deflate compression using flate2.
#[cfg(any(feature = "compression-gzip", feature = "compression-deflate"))]
fn sync_decode_flate2(
    data: &bytes::Bytes,
    encoding: ContentCoding,
    output_limit: Option<usize>,
    ratio_is_tighter: bool,
) -> Result<bytes::Bytes> {
    match encoding {
        ContentCoding::Gzip => {
            let decoder = flate2::read::MultiGzDecoder::new(&data[..]);
            sync_read_limited(decoder, output_limit, ratio_is_tighter)
        }
        ContentCoding::Deflate => {
            // HTTP `deflate` is zlib-wrapped (RFC 9110 §8.4.1.2), but some servers
            // send raw deflate; try the standard wrapper before the lenient fallback.
            let zlib = flate2::read::ZlibDecoder::new(&data[..]);
            match sync_read_limited(zlib, output_limit, ratio_is_tighter) {
                Ok(ok) => Ok(ok),
                Err(Error::Decompression(_)) => {
                    let raw = flate2::read::DeflateDecoder::new(&data[..]);
                    sync_read_limited(raw, output_limit, ratio_is_tighter)
                }
                Err(err) => Err(err),
            }
        }
        _ => Err(Error::UnsupportedContentEncoding(
            encoding.as_str().to_owned(),
        )),
    }
}

#[cfg(feature = "compression-brotli")]
fn sync_decode_brotli(
    data: &bytes::Bytes,
    output_limit: Option<usize>,
    ratio_is_tighter: bool,
) -> Result<bytes::Bytes> {
    let decoder = brotli::Decompressor::new(&data[..], 4096);
    sync_read_limited(decoder, output_limit, ratio_is_tighter)
}

#[cfg(feature = "compression-zstd")]
fn sync_decode_zstd(
    data: &bytes::Bytes,
    output_limit: Option<usize>,
    ratio_is_tighter: bool,
) -> Result<bytes::Bytes> {
    let decoder = zstd::stream::read::Decoder::new(&data[..])
        .map_err(|e| Error::Decompression(e.to_string()))?;
    sync_read_limited(decoder, output_limit, ratio_is_tighter)
}

#[cfg(any(
    feature = "compression-gzip",
    feature = "compression-deflate",
    feature = "compression-brotli",
    feature = "compression-zstd"
))]
#[derive(Debug)]
struct TypedError(Error);

#[cfg(any(
    feature = "compression-gzip",
    feature = "compression-deflate",
    feature = "compression-brotli",
    feature = "compression-zstd"
))]
impl std::fmt::Display for TypedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(any(
    feature = "compression-gzip",
    feature = "compression-deflate",
    feature = "compression-brotli",
    feature = "compression-zstd"
))]
impl std::error::Error for TypedError {}

#[cfg(any(
    feature = "compression-gzip",
    feature = "compression-deflate",
    feature = "compression-brotli",
    feature = "compression-zstd"
))]
fn wrap_io_error(error: Error) -> std::io::Error {
    std::io::Error::other(TypedError(error))
}

#[cfg(any(
    feature = "compression-gzip",
    feature = "compression-deflate",
    feature = "compression-brotli",
    feature = "compression-zstd"
))]
fn map_io_error(error: &std::io::Error) -> Error {
    if let Some(inner) = error.get_ref() {
        if let Some(typed) = inner.downcast_ref::<TypedError>() {
            return typed.0.clone();
        }
    }
    Error::Decompression(error.to_string())
}

/// Suppresses decoder EOF errors when the encoder received no wire bytes.
struct EmptyDecoderGuard {
    inner: BoxBytesStream,
    input_count: Arc<AtomicUsize>,
    emitted: bool,
    done: bool,
}

impl EmptyDecoderGuard {
    fn new(inner: BoxBytesStream, input_count: Arc<AtomicUsize>) -> Self {
        Self {
            inner,
            input_count,
            emitted: false,
            done: false,
        }
    }
}

impl futures_core::Stream for EmptyDecoderGuard {
    type Item = Result<bytes::Bytes>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        use std::pin::Pin;
        use std::task::Poll;

        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        match Pin::new(&mut this.inner).poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                if !chunk.is_empty() {
                    this.emitted = true;
                }
                Poll::Ready(Some(Ok(chunk)))
            }
            Poll::Ready(Some(Err(error))) => {
                if !this.emitted
                    && this.input_count.load(Ordering::Acquire) == 0
                    && matches!(error, Error::Decompression(_))
                {
                    this.done = true;
                    Poll::Ready(None)
                } else {
                    this.done = true;
                    Poll::Ready(Some(Err(error)))
                }
            }
            Poll::Ready(None) => {
                this.done = true;
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Checks for the RFC 1950 zlib wrapper header; raw deflate can match by chance.
#[cfg(all(test, feature = "compression-deflate"))]
fn is_zlib_header(prefix: &[u8]) -> bool {
    let [cmf, flg, ..] = prefix else {
        return false;
    };
    let cmf = u16::from(*cmf);
    let flg = u16::from(*flg);
    cmf & 0x0F == 8 && (cmf * 256 + flg) % 31 == 0
}

// Once the probe budget is exhausted, keep decoding zlib without fallback.
#[cfg(feature = "compression-deflate")]
const DEFLATE_REPLAY_LIMIT: usize = 64 * 1024;

#[cfg(feature = "compression-deflate")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum DeflateInputMode {
    Probe,
    Replay,
    Committed,
}

#[cfg(feature = "compression-deflate")]
struct DeflateInput {
    stream: Option<BoxBytesStream>,
    recorded: Vec<u8>,
    pending: bytes::Bytes,
    mode: DeflateInputMode,
    eof: bool,
}

#[cfg(feature = "compression-deflate")]
impl DeflateInput {
    fn new(stream: BoxBytesStream) -> Self {
        Self {
            stream: Some(stream),
            recorded: Vec::new(),
            pending: bytes::Bytes::new(),
            mode: DeflateInputMode::Probe,
            eof: false,
        }
    }

    fn commit(&mut self) {
        self.mode = DeflateInputMode::Committed;
        self.recorded = Vec::new();
    }

    fn begin_replay(&mut self) -> bool {
        if self.mode != DeflateInputMode::Probe {
            return false;
        }
        self.mode = DeflateInputMode::Replay;
        true
    }

    fn record(&mut self, bytes: &[u8]) {
        if self.mode != DeflateInputMode::Probe {
            return;
        }
        if bytes.len() > DEFLATE_REPLAY_LIMIT - self.recorded.len() {
            self.commit();
        } else {
            // Do not retain a whole upstream chunk solely for fallback.
            let required = self.recorded.len() + bytes.len();
            if required > self.recorded.capacity() {
                let target = self
                    .recorded
                    .capacity()
                    .saturating_mul(2)
                    .max(required)
                    .clamp(4096, DEFLATE_REPLAY_LIMIT);
                self.recorded.reserve_exact(target - self.recorded.len());
            }
            self.recorded.extend_from_slice(bytes);
        }
    }

    fn finish(&mut self) {
        self.commit();
        self.pending = bytes::Bytes::new();
        self.stream = None;
        self.eof = true;
    }
}

#[cfg(feature = "compression-deflate")]
struct DeflateReplayReader {
    shared: Arc<std::sync::Mutex<DeflateInput>>,
    pos: usize,
}

#[cfg(feature = "compression-deflate")]
impl DeflateReplayReader {
    fn new(shared: Arc<std::sync::Mutex<DeflateInput>>) -> Self {
        Self { shared, pos: 0 }
    }
}

#[cfg(feature = "compression-deflate")]
impl tokio::io::AsyncRead for DeflateReplayReader {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        use std::task::Poll;

        let this = self.get_mut();
        loop {
            if buf.remaining() == 0 {
                return Poll::Ready(Ok(()));
            }
            let mut input = this
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if input.mode == DeflateInputMode::Replay {
                if this.pos < input.recorded.len() {
                    let take = buf.remaining().min(input.recorded.len() - this.pos);
                    let end = this.pos + take;
                    buf.put_slice(&input.recorded[this.pos..end]);
                    this.pos = end;
                    if end == input.recorded.len() {
                        input.commit();
                    }
                    return Poll::Ready(Ok(()));
                }
                input.commit();
            }
            if !input.pending.is_empty() {
                let take = buf.remaining().min(input.pending.len());
                let chunk = input.pending.split_to(take);
                if input.pending.is_empty() {
                    input.pending = bytes::Bytes::new();
                }
                input.record(&chunk);
                buf.put_slice(&chunk);
                return Poll::Ready(Ok(()));
            }
            if input.eof {
                return Poll::Ready(Ok(()));
            }
            let poll = match input.stream.as_mut() {
                Some(stream) => stream.as_mut().poll_next(cx),
                None => return Poll::Ready(Ok(())),
            };
            match poll {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Ok(chunk))) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    input.pending = chunk;
                }
                Poll::Ready(Some(Err(error))) => {
                    input.eof = true;
                    input.stream = None;
                    return Poll::Ready(Err(wrap_io_error(error)));
                }
                Poll::Ready(None) => {
                    input.eof = true;
                    input.stream = None;
                    return Poll::Ready(Ok(()));
                }
            }
        }
    }
}

#[cfg(feature = "compression-deflate")]
type DeflateIoStream =
    std::pin::Pin<Box<dyn futures_core::Stream<Item = std::io::Result<bytes::Bytes>> + Send>>;

#[cfg(feature = "compression-deflate")]
fn deflate_zlib_stream(shared: Arc<std::sync::Mutex<DeflateInput>>) -> DeflateIoStream {
    use async_compression::tokio::bufread::ZlibDecoder;
    use tokio::io::BufReader;
    use tokio_util::io::ReaderStream;

    Box::pin(ReaderStream::new(ZlibDecoder::new(BufReader::new(
        DeflateReplayReader::new(shared),
    ))))
}

#[cfg(feature = "compression-deflate")]
fn deflate_raw_stream(shared: Arc<std::sync::Mutex<DeflateInput>>) -> DeflateIoStream {
    use async_compression::tokio::bufread::DeflateDecoder;
    use tokio::io::BufReader;
    use tokio_util::io::ReaderStream;

    Box::pin(ReaderStream::new(DeflateDecoder::new(BufReader::new(
        DeflateReplayReader::new(shared),
    ))))
}

#[cfg(feature = "compression-deflate")]
enum DeflatePhase {
    Zlib(DeflateIoStream),
    Raw(DeflateIoStream),
    Done,
}

#[cfg(feature = "compression-deflate")]
struct DeflateStream {
    shared: Arc<std::sync::Mutex<DeflateInput>>,
    phase: DeflatePhase,
    emitted: bool,
}

#[cfg(feature = "compression-deflate")]
impl futures_core::Stream for DeflateStream {
    type Item = Result<bytes::Bytes>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        use std::task::Poll;

        let this = self.get_mut();
        loop {
            let (was_zlib, result) = match &mut this.phase {
                DeflatePhase::Zlib(inner) => (true, inner.as_mut().poll_next(cx)),
                DeflatePhase::Raw(inner) => (false, inner.as_mut().poll_next(cx)),
                DeflatePhase::Done => return Poll::Ready(None),
            };
            match result {
                Poll::Ready(Some(Ok(chunk))) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    if was_zlib && !this.emitted {
                        this.shared
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .commit();
                    }
                    this.emitted = true;
                    return Poll::Ready(Some(Ok(chunk)));
                }
                Poll::Ready(Some(Err(error))) => {
                    let error = map_io_error(&error);
                    if was_zlib
                        && !this.emitted
                        && matches!(error, Error::Decompression(_))
                        && this
                            .shared
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .begin_replay()
                    {
                        this.phase =
                            DeflatePhase::Raw(deflate_raw_stream(Arc::clone(&this.shared)));
                        continue;
                    }
                    this.phase = DeflatePhase::Done;
                    this.shared
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .finish();
                    return Poll::Ready(Some(Err(error)));
                }
                Poll::Ready(None) => {
                    this.phase = DeflatePhase::Done;
                    this.shared
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .finish();
                    return Poll::Ready(None);
                }
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

#[cfg(feature = "compression-deflate")]
fn make_deflate_decoder(stream: BoxBytesStream) -> BoxBytesStream {
    let shared = Arc::new(std::sync::Mutex::new(DeflateInput::new(stream)));
    Box::pin(DeflateStream {
        phase: DeflatePhase::Zlib(deflate_zlib_stream(Arc::clone(&shared))),
        shared,
        emitted: false,
    })
}

#[cfg(any(
    feature = "compression-gzip",
    feature = "compression-brotli",
    feature = "compression-zstd"
))]
fn async_decoder_reader(stream: BoxBytesStream) -> impl tokio::io::AsyncBufRead + Send {
    use futures_util::StreamExt;
    use tokio::io::BufReader;
    use tokio_util::io::StreamReader;

    let mapped = stream.map(|r| r.map_err(wrap_io_error));
    BufReader::new(StreamReader::new(mapped))
}

#[cfg(any(
    feature = "compression-gzip",
    feature = "compression-brotli",
    feature = "compression-zstd"
))]
fn finish_decoder<D>(decoder: D) -> BoxBytesStream
where
    D: tokio::io::AsyncRead + Send + 'static,
{
    use futures_util::StreamExt;
    use tokio_util::io::ReaderStream;

    let stream = ReaderStream::new(decoder);
    Box::pin(stream.map(|r| r.map_err(|error| map_io_error(&error))))
}

/// Create a decoder for a single content coding.
#[allow(
    clippy::unnecessary_wraps,
    clippy::needless_pass_by_value,
    unused_variables,
    reason = "the coding arms are selected at compile time, so an uncompiled codec returns an unsupported-encoding error and ignores its input; the Result and the by-value stream only look redundant when every codec is enabled"
)]
fn make_decoder(stream: BoxBytesStream, encoding: ContentCoding) -> Result<BoxBytesStream> {
    match encoding {
        ContentCoding::Gzip => {
            #[cfg(feature = "compression-gzip")]
            {
                use async_compression::tokio::bufread::GzipDecoder;

                let mut decoder = GzipDecoder::new(async_decoder_reader(stream));
                decoder.multiple_members(true);
                Ok(finish_decoder(decoder))
            }
            #[cfg(not(feature = "compression-gzip"))]
            {
                Err(Error::UnsupportedContentEncoding("gzip".to_string()))
            }
        }
        ContentCoding::Deflate => {
            #[cfg(feature = "compression-deflate")]
            {
                Ok(make_deflate_decoder(stream))
            }
            #[cfg(not(feature = "compression-deflate"))]
            {
                Err(Error::UnsupportedContentEncoding("deflate".to_string()))
            }
        }
        ContentCoding::Brotli => {
            #[cfg(feature = "compression-brotli")]
            {
                use async_compression::tokio::bufread::BrotliDecoder;

                Ok(finish_decoder(BrotliDecoder::new(async_decoder_reader(
                    stream,
                ))))
            }
            #[cfg(not(feature = "compression-brotli"))]
            {
                Err(Error::UnsupportedContentEncoding("br".to_string()))
            }
        }
        ContentCoding::Zstd => {
            #[cfg(feature = "compression-zstd")]
            {
                use async_compression::tokio::bufread::ZstdDecoder;

                Ok(finish_decoder(ZstdDecoder::new(async_decoder_reader(
                    stream,
                ))))
            }
            #[cfg(not(feature = "compression-zstd"))]
            {
                Err(Error::UnsupportedContentEncoding("zstd".to_string()))
            }
        }
    }
}

/// Counts input bytes so limiters can enforce per-layer and cumulative ratios.
///
/// For stacked decoders, the outer counter measures wire bytes; inner counters
/// measure each preceding decoder's output.
struct CountingStream {
    inner: BoxBytesStream,
    count: Arc<AtomicUsize>,
}

impl CountingStream {
    fn new(inner: BoxBytesStream) -> Self {
        Self {
            inner,
            count: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn counter(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.count)
    }
}

/// Saturating addition prevents counter wrap from disabling ratio limits.
fn saturating_fetch_add(counter: &AtomicUsize, amount: usize) {
    let mut current = counter.load(Ordering::Acquire);
    loop {
        let Some(next) = current.checked_add(amount) else {
            counter.store(usize::MAX, Ordering::Release);
            return;
        };
        match counter.compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return,
            Err(actual) => current = actual,
        }
    }
}

impl futures_core::Stream for CountingStream {
    type Item = <BoxBytesStream as futures_core::Stream>::Item;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        use std::pin::Pin;

        match Pin::new(&mut self.inner).poll_next(cx) {
            std::task::Poll::Ready(Some(Ok(chunk))) => {
                saturating_fetch_add(&self.count, chunk.len());
                std::task::Poll::Ready(Some(Ok(chunk)))
            }
            other => other,
        }
    }
}

struct LimitingStream {
    inner: BoxBytesStream,
    limit: DecompressionLimit,
    decoded_bytes: usize,
    compressed_counter: Arc<AtomicUsize>,
    limit_exceeded: Option<LimitExceededKind>,
}

/// Which limit tripped first; retained so later polls fail fast without
/// re-polling the inner transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LimitExceededKind {
    Size,
    Ratio,
}

impl LimitingStream {
    fn new(
        inner: BoxBytesStream,
        limit: DecompressionLimit,
        compressed_counter: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            inner,
            limit,
            decoded_bytes: 0,
            compressed_counter,
            limit_exceeded: None,
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "the byte counters are only divided to compare against a ratio threshold, where f64 rounding above 2^53 cannot flip the verdict"
    )]
    fn check_limit(&self) -> std::result::Result<(), LimitExceededKind> {
        if let Some(max) = self.limit.max_decoded_body_size {
            if self.decoded_bytes > max {
                return Err(LimitExceededKind::Size);
            }
        }
        if let Some(max_ratio) = self.limit.max_decompression_ratio {
            if !max_ratio.is_finite() || max_ratio <= 0.0 {
                // Record invalid limits as terminal failures so the stream fuses.
                return Err(LimitExceededKind::Ratio);
            }
            let compressed = self.compressed_counter.load(Ordering::Acquire);
            if compressed == 0 {
                // Output without compressed input exceeds every finite ratio.
                if self.decoded_bytes > 0 {
                    return Err(LimitExceededKind::Ratio);
                }
            } else {
                let ratio = self.decoded_bytes as f64 / compressed as f64;
                if ratio > max_ratio {
                    return Err(LimitExceededKind::Ratio);
                }
            }
        }
        Ok(())
    }

    fn kind_to_error(kind: LimitExceededKind, limit: &DecompressionLimit) -> Error {
        match kind {
            LimitExceededKind::Size => Error::DecodedBodyTooLarge,
            LimitExceededKind::Ratio => {
                // Preserve invalid-limit errors; ratio violations use their own kind.
                if limit
                    .max_decompression_ratio
                    .is_some_and(|r| !r.is_finite() || r <= 0.0)
                {
                    Error::Decompression(
                        "invalid max_decompression_ratio: must be finite and positive".into(),
                    )
                } else {
                    Error::DecompressionRatioExceeded
                }
            }
        }
    }
}

impl futures_core::Stream for LimitingStream {
    type Item = Result<bytes::Bytes>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        use std::pin::Pin;

        // Fuse after the first error so later polls do not consume the stream.
        if self.limit_exceeded.is_some() {
            return std::task::Poll::Ready(None);
        }

        match Pin::new(&mut self.inner).poll_next(cx) {
            std::task::Poll::Ready(Some(Ok(chunk))) => {
                // Saturation prevents wraparound from disabling the limit.
                self.decoded_bytes = self.decoded_bytes.saturating_add(chunk.len());
                if let Err(kind) = self.check_limit() {
                    self.limit_exceeded = Some(kind);
                    let err = Self::kind_to_error(kind, &self.limit);
                    return std::task::Poll::Ready(Some(Err(err)));
                }
                std::task::Poll::Ready(Some(Ok(chunk)))
            }
            std::task::Poll::Ready(Some(Err(e))) => std::task::Poll::Ready(Some(Err(e))),
            std::task::Poll::Ready(None) => std::task::Poll::Ready(None),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;
    #[cfg(feature = "compression-gzip")]
    use futures_util::StreamExt;

    #[test]
    fn content_coding_from_wire() {
        assert_eq!(ContentCoding::from_wire("gzip"), Some(ContentCoding::Gzip));
        assert_eq!(
            ContentCoding::from_wire("x-gzip"),
            Some(ContentCoding::Gzip)
        );
        assert_eq!(
            ContentCoding::from_wire("deflate"),
            Some(ContentCoding::Deflate)
        );
        assert_eq!(ContentCoding::from_wire("br"), Some(ContentCoding::Brotli));
        assert_eq!(ContentCoding::from_wire("zstd"), Some(ContentCoding::Zstd));
        assert_eq!(ContentCoding::from_wire("identity"), None);
        assert_eq!(ContentCoding::from_wire("unknown"), None);
        assert_eq!(ContentCoding::from_wire("GZIP"), Some(ContentCoding::Gzip));
        assert_eq!(
            ContentCoding::from_wire(" Br "),
            Some(ContentCoding::Brotli)
        );
    }

    #[test]
    fn content_coding_as_str() {
        assert_eq!(ContentCoding::Gzip.as_str(), "gzip");
        assert_eq!(ContentCoding::Deflate.as_str(), "deflate");
        assert_eq!(ContentCoding::Brotli.as_str(), "br");
        assert_eq!(ContentCoding::Zstd.as_str(), "zstd");
    }

    #[test]
    fn parse_content_encodings_single() {
        let encs = parse_content_encodings("gzip").unwrap();
        assert_eq!(encs, vec![ContentCoding::Gzip]);
    }

    #[test]
    fn parse_content_encodings_multiple() {
        let encs = parse_content_encodings("gzip, br").unwrap();
        assert_eq!(encs, vec![ContentCoding::Gzip, ContentCoding::Brotli]);
    }

    #[test]
    fn parse_content_encodings_with_whitespace() {
        let encs = parse_content_encodings("  gzip , br  ").unwrap();
        assert_eq!(encs, vec![ContentCoding::Gzip, ContentCoding::Brotli]);
    }

    #[test]
    fn parse_content_encodings_empty() {
        assert!(parse_content_encodings("").is_none());
        assert!(parse_content_encodings("  ").is_none());
    }

    #[test]
    fn parse_content_encodings_unknown_filtered() {
        let encs = parse_content_encodings("gzip, identity, br").unwrap();
        assert_eq!(encs, vec![ContentCoding::Gzip, ContentCoding::Brotli]);
    }

    #[test]
    fn validate_content_encodings_supported() {
        assert!(validate_content_encodings("gzip").is_ok());
        assert!(validate_content_encodings("gzip, br").is_ok());
        assert!(validate_content_encodings("").is_ok());
    }

    #[test]
    fn validate_content_encodings_accepts_identity() {
        // RFC 9110 §8.4: `identity` is a valid no-op content-coding.
        assert!(validate_content_encodings("identity").is_ok());
        assert!(validate_content_encodings("IDENTITY").is_ok());
        assert!(validate_content_encodings("identity, gzip").is_ok());
        assert!(validate_content_encodings("gzip, identity").is_ok());
    }

    #[test]
    fn parse_content_encodings_identity_only_is_none() {
        assert!(parse_content_encodings("identity").is_none());
        let encs = parse_content_encodings("gzip, identity, br").unwrap();
        assert_eq!(encs, vec![ContentCoding::Gzip, ContentCoding::Brotli]);
    }

    #[test]
    fn validate_content_encodings_unsupported() {
        let err = validate_content_encodings("gzip, weird").unwrap_err();
        assert_eq!(err.kind(), "unsupported_content_encoding");
        assert!(err.to_string().contains("weird"));
    }

    #[test]
    fn accept_encoding_value_requires_compiled_features() {
        let _ = accept_encoding_value();
    }

    #[cfg(not(any(
        feature = "compression-gzip",
        feature = "compression-deflate",
        feature = "compression-brotli",
        feature = "compression-zstd"
    )))]
    #[test]
    fn accept_encoding_value_none_without_compression_features() {
        assert!(
            accept_encoding_value().is_none(),
            "accept_encoding_value() should return None when no compression features are compiled"
        );
    }

    #[cfg(all(
        feature = "compression-gzip",
        not(feature = "compression-brotli"),
        not(feature = "compression-zstd")
    ))]
    #[test]
    fn accept_encoding_value_gzip_only() {
        let val = accept_encoding_value().unwrap();
        assert!(val.contains("gzip"), "should contain gzip, got: {val}");
        assert!(
            !val.contains("br"),
            "should not contain br without brotli feature, got: {val}"
        );
        assert!(
            !val.contains("zstd"),
            "should not contain zstd without zstd feature, got: {val}"
        );
    }

    #[test]
    fn accept_encoding_value_deterministic_order() {
        let val1 = accept_encoding_value();
        let val2 = accept_encoding_value();
        assert_eq!(
            val1, val2,
            "accept_encoding_value() should return the same value across calls"
        );
    }

    #[test]
    fn accept_encoding_advertises_only_supported_decoders() {
        // Every advertised coding must have a compiled-in decoder.
        let Some(value) = accept_encoding_value() else {
            return;
        };
        for token in value.split(", ") {
            let coding =
                ContentCoding::from_wire(token).unwrap_or_else(|| panic!("invalid token {token}"));
            let stream: BoxBytesStream = Box::pin(futures_util::stream::empty());
            let result = make_decoder(stream, coding);
            assert!(
                result.is_ok(),
                "advertised encoding '{token}' has no compiled-in decoder"
            );
        }
    }

    #[test]
    fn decompress_stream_no_encoding_returns_original() {
        let stream: BoxBytesStream = Box::pin(futures_util::stream::empty());
        let result = decompress_stream(stream, None, true, DecompressionLimit::new()).unwrap();
        drop(result);
    }

    #[test]
    fn decompress_stream_disabled_returns_original() {
        let stream: BoxBytesStream = Box::pin(futures_util::stream::empty());
        let result =
            decompress_stream(stream, Some("gzip"), false, DecompressionLimit::new()).unwrap();
        drop(result);
    }

    #[test]
    fn decompress_stream_empty_header_returns_original() {
        let stream: BoxBytesStream = Box::pin(futures_util::stream::empty());
        let result =
            decompress_stream(stream, Some("  "), true, DecompressionLimit::new()).unwrap();
        drop(result);
    }

    #[test]
    fn decompress_buffered_identity_passthrough() {
        // RFC 9110 §8.4 defines `identity` as a no-op coding.
        assert_eq!(
            &decompress_buffered(b"plain body", "identity", DecompressionLimit::new()).unwrap()[..],
            b"plain body"
        );
        let err = decompress_buffered(b"x", "weird", DecompressionLimit::new()).unwrap_err();
        assert_eq!(err.kind(), "unsupported_content_encoding");
    }

    #[cfg(any(feature = "compression-gzip", feature = "compression-deflate"))]
    #[test]
    fn sync_decode_flate2_rejects_non_flate_encoding() {
        let err = sync_decode_flate2(&bytes::Bytes::new(), ContentCoding::Brotli, None, false)
            .unwrap_err();
        assert_eq!(err.kind(), "unsupported_content_encoding");
        assert!(err.to_string().contains("br"));
    }

    #[test]
    fn decompression_limit_new_is_unlimited() {
        let limit = DecompressionLimit::new();
        assert!(limit.is_unlimited());
        assert!(limit.max_decoded_body_size.is_none());
        assert!(limit.max_decompression_ratio.is_none());
    }

    #[cfg(any(feature = "compression-gzip", feature = "compression-deflate"))]
    #[test]
    fn decompression_limit_max_size_rejects() {
        let data = gzip_compress(b"hello world");
        let limit = DecompressionLimit {
            max_decoded_body_size: Some(5),
            max_decompression_ratio: None,
        };
        let err = decompress_buffered(&data, "gzip", limit).unwrap_err();
        assert_eq!(err.kind(), "decoded_body_too_large");
    }

    #[cfg(feature = "compression-deflate")]
    #[test]
    fn deflate_buffered_decodes_zlib_wrapper_and_raw() {
        use std::io::Write;
        let plain = b"hello deflate world, hello again";

        let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        zlib.write_all(plain).unwrap();
        let zlib = zlib.finish().unwrap();
        assert!(is_zlib_header(&zlib));
        let result = decompress_buffered(&zlib, "deflate", DecompressionLimit::new()).unwrap();
        assert_eq!(&result[..], &plain[..]);

        let mut raw =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        raw.write_all(plain).unwrap();
        let raw = raw.finish().unwrap();
        let result = decompress_buffered(&raw, "deflate", DecompressionLimit::new()).unwrap();
        assert_eq!(&result[..], &plain[..]);
    }

    #[cfg(feature = "compression-deflate")]
    #[tokio::test]
    async fn deflate_stream_sniffs_single_byte_chunks() {
        use std::io::Write;
        let plain = b"hello deflate world, hello again";
        let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        zlib.write_all(plain).unwrap();
        let zlib = zlib.finish().unwrap();

        let chunks: Vec<Result<bytes::Bytes>> = zlib
            .into_iter()
            .map(|byte| Ok(bytes::Bytes::copy_from_slice(&[byte])))
            .collect();
        let input: BoxBytesStream = Box::pin(futures_util::stream::iter(chunks));
        let mut decoded =
            decompress_stream(input, Some("deflate"), true, DecompressionLimit::new()).unwrap();
        let mut output = Vec::new();
        while let Some(chunk) = futures_util::StreamExt::next(&mut decoded).await {
            output.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(&output[..], &plain[..]);
    }

    #[cfg(feature = "compression-deflate")]
    #[tokio::test]
    async fn deflate_releases_replay_storage_after_first_output() {
        use futures_util::StreamExt;
        use std::io::Write;

        let plain = vec![b'x'; 256 * 1024];
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
        encoder.write_all(&plain).unwrap();
        let wire_bytes = encoder.finish().unwrap();
        let chunks: Vec<_> = wire_bytes
            .chunks(4096)
            .map(|chunk| Ok(bytes::Bytes::copy_from_slice(chunk)))
            .collect();
        let shared = Arc::new(std::sync::Mutex::new(DeflateInput::new(Box::pin(
            futures_util::stream::iter(chunks),
        ))));
        let mut decoded = DeflateStream {
            phase: DeflatePhase::Zlib(deflate_zlib_stream(Arc::clone(&shared))),
            shared: Arc::clone(&shared),
            emitted: false,
        };
        let mut output = Vec::new();
        while let Some(chunk) = decoded.next().await {
            output.extend_from_slice(&chunk.unwrap());
            let input = shared.lock().unwrap();
            assert_eq!(
                input.recorded.len(),
                0,
                "committed decoder cannot retain replay history"
            );
            assert_eq!(
                input.recorded.capacity(),
                0,
                "release the replay allocation"
            );
        }
        assert_eq!(output, plain);
    }

    #[cfg(feature = "compression-deflate")]
    #[tokio::test]
    async fn deflate_replay_budget_commits_without_losing_pending_bytes() {
        use tokio::io::AsyncReadExt;

        let data = bytes::Bytes::from(vec![b'x'; DEFLATE_REPLAY_LIMIT + 8192]);
        let shared = Arc::new(std::sync::Mutex::new(DeflateInput::new(Box::pin(
            futures_util::stream::iter([Ok(data.clone())]),
        ))));
        let mut reader = DeflateReplayReader::new(Arc::clone(&shared));
        let mut prefix = vec![0; DEFLATE_REPLAY_LIMIT];
        reader.read_exact(&mut prefix).await.unwrap();
        {
            let input = shared.lock().unwrap();
            assert_eq!(input.recorded.len(), DEFLATE_REPLAY_LIMIT);
            assert!(input.recorded.capacity() <= DEFLATE_REPLAY_LIMIT);
            assert_eq!(input.pending.len(), 8192);
            assert!(input.mode == DeflateInputMode::Probe);
        }

        let mut next = [0];
        reader.read_exact(&mut next).await.unwrap();
        {
            let mut input = shared.lock().unwrap();
            assert_eq!(input.recorded.capacity(), 0);
            assert!(
                !input.begin_replay(),
                "late fallback is no longer permitted"
            );
            assert_eq!(input.pending.len(), 8191);
        }
        let mut tail = Vec::new();
        reader.read_to_end(&mut tail).await.unwrap();
        prefix.extend_from_slice(&next);
        prefix.extend_from_slice(&tail);
        assert_eq!(prefix, data);
        assert_eq!(shared.lock().unwrap().recorded.capacity(), 0);
    }

    #[cfg(feature = "compression-deflate")]
    #[tokio::test]
    async fn deflate_replay_drains_then_releases_prefix_and_never_records_raw_input() {
        use tokio::io::AsyncReadExt;

        let data = bytes::Bytes::from(vec![b'q'; DEFLATE_REPLAY_LIMIT + 1024]);
        let shared = Arc::new(std::sync::Mutex::new(DeflateInput::new(Box::pin(
            futures_util::stream::iter([Ok(data.clone())]),
        ))));
        let mut probe = DeflateReplayReader::new(Arc::clone(&shared));
        let mut prefix = vec![0; 8192];
        probe.read_exact(&mut prefix).await.unwrap();
        drop(probe);
        assert!(shared.lock().unwrap().begin_replay());

        let mut raw = DeflateReplayReader::new(Arc::clone(&shared));
        let mut replay = vec![0; 4096];
        raw.read_exact(&mut replay).await.unwrap();
        assert_eq!(shared.lock().unwrap().recorded.len(), 8192);
        let mut rest = Vec::new();
        raw.read_to_end(&mut rest).await.unwrap();
        replay.extend_from_slice(&rest);
        assert_eq!(replay, data);
        let mut input = shared.lock().unwrap();
        assert_eq!(input.recorded.capacity(), 0);
        assert!(input.pending.is_empty());
        assert!(!input.begin_replay());
    }

    #[cfg(feature = "compression-deflate")]
    #[tokio::test]
    async fn deflate_large_raw_single_chunk_preserves_streaming_fallback() {
        use futures_util::StreamExt;
        use std::io::Write;

        let plain = vec![b'r'; 256 * 1024];
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::none());
        encoder.write_all(&plain).unwrap();
        let wire_bytes = encoder.finish().unwrap();
        assert!(wire_bytes.len() > DEFLATE_REPLAY_LIMIT);
        let shared = Arc::new(std::sync::Mutex::new(DeflateInput::new(Box::pin(
            futures_util::stream::iter([Ok(bytes::Bytes::from(wire_bytes))]),
        ))));
        let mut decoded = DeflateStream {
            phase: DeflatePhase::Zlib(deflate_zlib_stream(Arc::clone(&shared))),
            shared: Arc::clone(&shared),
            emitted: false,
        };
        let mut output = Vec::new();
        while let Some(chunk) = decoded.next().await {
            output.extend_from_slice(&chunk.unwrap());
            assert!(shared.lock().unwrap().recorded.len() <= DEFLATE_REPLAY_LIMIT);
        }
        assert_eq!(output, plain);
        let input = shared.lock().unwrap();
        assert_eq!(input.recorded.capacity(), 0);
        assert!(input.pending.is_empty());
        assert!(input.stream.is_none());
    }

    #[cfg(feature = "compression-deflate")]
    #[tokio::test]
    async fn deflate_late_error_after_probe_commit_does_not_replay() {
        use futures_util::StreamExt;

        let shared = Arc::new(std::sync::Mutex::new(DeflateInput::new(Box::pin(
            futures_util::stream::empty(),
        ))));
        {
            let mut input = shared.lock().unwrap();
            input.record(&vec![b'p'; DEFLATE_REPLAY_LIMIT]);
            input.record(b"q");
            assert!(!input.begin_replay());
        }
        let failure_stream: DeflateIoStream = Box::pin(futures_util::stream::iter([Err(
            std::io::Error::other("decoder failed after probe budget"),
        )]));
        let mut decoded = DeflateStream {
            phase: DeflatePhase::Zlib(failure_stream),
            shared: Arc::clone(&shared),
            emitted: false,
        };
        let error = decoded.next().await.unwrap().unwrap_err();
        assert!(
            matches!(error, Error::Decompression(message) if message == "decoder failed after probe budget")
        );
        assert!(decoded.next().await.is_none());
        let input = shared.lock().unwrap();
        assert_eq!(input.recorded.capacity(), 0);
        assert!(input.stream.is_none());
    }

    #[cfg(feature = "compression-deflate")]
    #[tokio::test]
    async fn deflate_upstream_error_is_not_empty_eof_or_fallback() {
        use futures_util::StreamExt;
        let input: BoxBytesStream = Box::pin(futures_util::stream::iter([Err(Error::Body(
            "upstream failed".into(),
        ))]));
        let mut decoded =
            decompress_stream(input, Some("deflate"), true, DecompressionLimit::new()).unwrap();
        let error = decoded.next().await.unwrap().unwrap_err();
        assert!(matches!(error, Error::Body(message) if message == "upstream failed"));
        assert!(decoded.next().await.is_none());
    }

    #[cfg(feature = "compression-deflate")]
    #[test]
    fn zlib_header_sniff_classifies_framing() {
        assert!(!is_zlib_header(&[]));
        assert!(!is_zlib_header(&[0x78]));
        assert!(!is_zlib_header(&[0x1f, 0x8b])); // gzip magic
        assert!(is_zlib_header(&[0x78, 0x9c, 0x03])); // default zlib header
    }

    #[cfg(any(feature = "compression-gzip", feature = "compression-deflate"))]
    #[test]
    fn decompression_limit_max_size_allows_within() {
        let data = gzip_compress(b"hi");
        let limit = DecompressionLimit {
            max_decoded_body_size: Some(1024),
            max_decompression_ratio: None,
        };
        let result = decompress_buffered(&data, "gzip", limit).unwrap();
        assert_eq!(&result[..], b"hi");
    }

    #[cfg(any(feature = "compression-gzip", feature = "compression-deflate"))]
    #[test]
    fn decompression_limit_ratio_rejects() {
        let data = gzip_compress(b"hello world, this is a test of compression");
        let limit = DecompressionLimit {
            max_decoded_body_size: None,
            max_decompression_ratio: Some(0.5),
        };
        let err = decompress_buffered(&data, "gzip", limit).unwrap_err();
        assert_eq!(err.kind(), "decompression_ratio_exceeded");
    }

    #[cfg(any(feature = "compression-gzip", feature = "compression-deflate"))]
    #[test]
    fn decompression_limit_ratio_allows_within() {
        let data = gzip_compress(b"hello world, this is a test of compression");
        let limit = DecompressionLimit {
            max_decoded_body_size: None,
            max_decompression_ratio: Some(100.0),
        };
        let result = decompress_buffered(&data, "gzip", limit).unwrap();
        assert_eq!(&result[..], b"hello world, this is a test of compression");
    }

    #[cfg(any(feature = "compression-gzip", feature = "compression-deflate"))]
    #[test]
    fn decompression_limit_unlimited_allows() {
        let data = gzip_compress(b"hello world");
        let limit = DecompressionLimit::new();
        let result = decompress_buffered(&data, "gzip", limit).unwrap();
        assert_eq!(&result[..], b"hello world");
    }

    #[cfg(feature = "compression-gzip")]
    #[test]
    fn decompression_limit_ratio_enforced_per_layer() {
        // The inner layer expands more than the cumulative wire ratio, so a
        // limit between them must still reject the intermediate expansion.
        let payload = vec![b'a'; 5000];
        let inner = gzip_compress(&payload);
        let outer = gzip_compress(&inner);
        #[allow(
            clippy::cast_precision_loss,
            reason = "the test derives the per-layer ratios from small in-memory buffers, far below the f64 exact-integer range"
        )]
        let (total_ratio, inner_step) = {
            (
                payload.len() as f64 / outer.len() as f64,
                payload.len() as f64 / inner.len() as f64,
            )
        };
        assert!(
            inner_step > total_ratio + 1.0,
            "expected the inner step to dominate: {inner_step} vs {total_ratio}"
        );

        let limit_value = total_ratio.midpoint(inner_step).ceil();
        let limit = DecompressionLimit {
            max_decoded_body_size: None,
            max_decompression_ratio: Some(limit_value),
        };
        let err = decompress_buffered(&outer, "gzip, gzip", limit).unwrap_err();
        assert_eq!(err.kind(), "decompression_ratio_exceeded");

        let ok = decompress_buffered(&outer, "gzip, gzip", DecompressionLimit::default()).unwrap();
        assert_eq!(&ok[..], &payload[..]);
    }

    #[cfg(feature = "compression-gzip")]
    #[tokio::test]
    async fn decompression_stream_enforces_ratio_per_layer() {
        let payload = vec![b'a'; 5000];
        let inner = gzip_compress(&payload);
        let outer = gzip_compress(&inner);
        #[allow(
            clippy::cast_precision_loss,
            reason = "the test derives the per-layer ratios from small in-memory buffers, far below the f64 exact-integer range"
        )]
        let limit_value = (payload.len() as f64 / outer.len() as f64)
            .midpoint(payload.len() as f64 / inner.len() as f64);
        let limit = DecompressionLimit {
            max_decoded_body_size: None,
            max_decompression_ratio: Some(limit_value.ceil()),
        };
        let input: BoxBytesStream = Box::pin(futures_util::stream::once(async move {
            Ok(bytes::Bytes::from(outer))
        }));
        let decoded = decompress_stream(input, Some("gzip, gzip"), true, limit).unwrap();
        let err = decoded
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .find_map(std::result::Result::err)
            .expect("streaming ratio limit must reject the inner layer");
        assert_eq!(err.kind(), "decompression_ratio_exceeded");
    }

    #[cfg(feature = "compression-gzip")]
    #[tokio::test]
    async fn decompression_stream_enforces_ratio_against_wire_size() {
        // Cumulative expansion must be measured against the original wire size.
        let payload: Vec<u8> = (0usize..5000)
            .map(|i| u8::try_from((i * 73 + i / 17) % 251).expect("value is below 251"))
            .collect();
        let inner = gzip_compress(&payload);
        let outer = gzip_compress(&inner);
        #[allow(
            clippy::cast_precision_loss,
            reason = "the test derives the per-layer ratios from small in-memory buffers, far below the f64 exact-integer range"
        )]
        let (first_layer, second_layer, total) = (
            inner.len() as f64 / outer.len() as f64,
            payload.len() as f64 / inner.len() as f64,
            payload.len() as f64 / outer.len() as f64,
        );
        let per_layer_limit = first_layer.max(second_layer);
        assert!(total > per_layer_limit);
        let limit = DecompressionLimit {
            max_decoded_body_size: None,
            max_decompression_ratio: Some(per_layer_limit.midpoint(total)),
        };
        let input: BoxBytesStream = Box::pin(futures_util::stream::once(async move {
            Ok(bytes::Bytes::from(outer))
        }));
        let decoded = decompress_stream(input, Some("gzip, gzip"), true, limit).unwrap();
        let err = decoded
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .find_map(std::result::Result::err)
            .expect("streaming ratio limit must include the wire size");
        assert_eq!(err.kind(), "decompression_ratio_exceeded");
    }

    #[test]
    fn limiting_stream_enforces_max_decoded_body_size() {
        let limit = DecompressionLimit {
            max_decoded_body_size: Some(3),
            max_decompression_ratio: None,
        };
        let stream: BoxBytesStream = Box::pin(futures_util::stream::iter(vec![
            Ok(bytes::Bytes::from("ab")),
            Ok(bytes::Bytes::from("cd")),
        ]));
        let counter = Arc::new(AtomicUsize::new(0));
        let mut limited = LimitingStream::new(stream, limit, counter);

        let chunk1 = futures_util::StreamExt::next(&mut limited)
            .now_or_never()
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(chunk1, "ab");

        let err = futures_util::StreamExt::next(&mut limited)
            .now_or_never()
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert_eq!(err.kind(), "decoded_body_too_large");
    }

    #[test]
    fn limiting_stream_allows_within_limit() {
        let limit = DecompressionLimit {
            max_decoded_body_size: Some(1024),
            max_decompression_ratio: None,
        };
        let stream: BoxBytesStream = Box::pin(futures_util::stream::iter(vec![
            Ok(bytes::Bytes::from("a")),
            Ok(bytes::Bytes::from("b")),
        ]));
        let counter = Arc::new(AtomicUsize::new(0));
        let mut limited = LimitingStream::new(stream, limit, counter);

        let chunk1 = futures_util::StreamExt::next(&mut limited)
            .now_or_never()
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(chunk1, "a");
        let chunk2 = futures_util::StreamExt::next(&mut limited)
            .now_or_never()
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(chunk2, "b");
    }

    #[test]
    fn saturating_fetch_add_saturates_instead_of_wrapping() {
        let counter = AtomicUsize::new(usize::MAX - 2);
        saturating_fetch_add(&counter, 1);
        assert_eq!(counter.load(Ordering::Relaxed), usize::MAX - 1);
        saturating_fetch_add(&counter, 5);
        assert_eq!(counter.load(Ordering::Relaxed), usize::MAX);
        saturating_fetch_add(&counter, 5);
        assert_eq!(counter.load(Ordering::Relaxed), usize::MAX);
    }

    #[test]
    fn limiting_stream_saturated_counter_still_enforces_size_limit() {
        let limit = DecompressionLimit {
            max_decoded_body_size: Some(10),
            max_decompression_ratio: None,
        };
        let stream: BoxBytesStream = Box::pin(futures_util::stream::iter(vec![Ok(
            bytes::Bytes::from("x"),
        )]));
        let counter = Arc::new(AtomicUsize::new(0));
        let mut limited = LimitingStream::new(stream, limit, counter);
        // A saturated counter must still trip the size limit.
        limited.decoded_bytes = usize::MAX;
        let err = futures_util::StreamExt::next(&mut limited)
            .now_or_never()
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert_eq!(err.kind(), "decoded_body_too_large");
    }

    #[cfg(any(feature = "compression-gzip", feature = "compression-deflate"))]
    fn gzip_compress(data: &[u8]) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;

        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[cfg(any(
        feature = "compression-gzip",
        feature = "compression-deflate",
        feature = "compression-brotli",
        feature = "compression-zstd"
    ))]
    async fn collect_stream(mut stream: BoxBytesStream) -> Result<Vec<u8>> {
        use futures_util::StreamExt;

        let mut output = Vec::new();
        while let Some(chunk) = stream.next().await {
            output.extend_from_slice(&chunk?);
        }
        Ok(output)
    }

    #[cfg(feature = "compression-gzip")]
    #[tokio::test]
    async fn streaming_gzip_empty_body_is_empty() {
        let input: BoxBytesStream = Box::pin(futures_util::stream::empty());
        let decoded =
            decompress_stream(input, Some("gzip"), true, DecompressionLimit::new()).unwrap();
        assert_eq!(collect_stream(decoded).await.unwrap(), Vec::<u8>::new());
    }

    #[cfg(feature = "compression-brotli")]
    #[tokio::test]
    async fn streaming_brotli_empty_body_is_empty() {
        let input: BoxBytesStream = Box::pin(futures_util::stream::empty());
        let decoded =
            decompress_stream(input, Some("br"), true, DecompressionLimit::new()).unwrap();
        assert_eq!(collect_stream(decoded).await.unwrap(), Vec::<u8>::new());
    }

    #[cfg(feature = "compression-zstd")]
    #[tokio::test]
    async fn streaming_zstd_empty_body_is_empty() {
        let input: BoxBytesStream = Box::pin(futures_util::stream::empty());
        let decoded =
            decompress_stream(input, Some("zstd"), true, DecompressionLimit::new()).unwrap();
        assert_eq!(collect_stream(decoded).await.unwrap(), Vec::<u8>::new());
    }

    #[cfg(feature = "compression-gzip")]
    #[tokio::test]
    async fn streaming_gzip_preserves_upstream_error_kind() {
        let input: BoxBytesStream = Box::pin(futures_util::stream::once(async {
            Err(Error::Body("upstream failed".into()))
        }));
        let decoded =
            decompress_stream(input, Some("gzip"), true, DecompressionLimit::new()).unwrap();
        let err = decoded
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .find_map(std::result::Result::err)
            .expect("upstream error must surface");
        assert!(matches!(err, Error::Body(message) if message == "upstream failed"));
    }

    #[cfg(feature = "compression-deflate")]
    #[test]
    fn buffered_deflate_limit_error_is_not_masked_by_raw_fallback() {
        use std::io::Write;

        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(b"hello world").unwrap();
        let zlib = encoder.finish().unwrap();
        let limit = DecompressionLimit {
            max_decoded_body_size: Some(5),
            max_decompression_ratio: None,
        };
        let err = decompress_buffered(&zlib, "deflate", limit).unwrap_err();
        assert_eq!(err.kind(), "decoded_body_too_large");
    }

    #[cfg(feature = "compression-gzip")]
    #[test]
    fn buffered_gzip_decodes_all_members() {
        let mut data = gzip_compress(b"hello ");
        data.extend_from_slice(&gzip_compress(b"world"));
        let decoded = decompress_buffered(&data, "gzip", DecompressionLimit::new()).unwrap();
        assert_eq!(&decoded[..], b"hello world");
    }

    #[cfg(feature = "compression-gzip")]
    #[tokio::test]
    async fn streaming_gzip_decodes_all_members() {
        let mut data = gzip_compress(b"hello ");
        data.extend_from_slice(&gzip_compress(b"world"));
        let input: BoxBytesStream = Box::pin(futures_util::stream::once(async move {
            Ok(bytes::Bytes::from(data))
        }));
        let decoded =
            decompress_stream(input, Some("gzip"), true, DecompressionLimit::new()).unwrap();
        assert_eq!(collect_stream(decoded).await.unwrap(), b"hello world");
    }

    #[cfg(feature = "compression-gzip")]
    #[test]
    fn buffered_stacked_gzip_applies_size_limit_to_final_output_only() {
        let payload: Vec<u8> = (0usize..200)
            .map(|i| u8::try_from((i * 73 + i / 7) % 251).expect("value is below 251"))
            .collect();
        let inner = gzip_compress(&payload);
        assert!(inner.len() > payload.len() + 10);
        let outer = gzip_compress(&inner);
        let limit = DecompressionLimit {
            max_decoded_body_size: Some(payload.len() + 10),
            max_decompression_ratio: None,
        };
        let decoded = decompress_buffered(&outer, "gzip, gzip", limit).unwrap();
        assert_eq!(&decoded[..], &payload[..]);
    }

    #[cfg(feature = "compression-deflate")]
    #[test]
    fn buffered_deflate_accepts_raw_stream_resembling_zlib_header() {
        let mut crafted = vec![0x08, 0x1d, 0x00, 0xe2, 0xff];
        crafted.extend_from_slice(&[b'a'; 29]);
        crafted.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
        let decoded = decompress_buffered(&crafted, "deflate", DecompressionLimit::new()).unwrap();
        assert_eq!(&decoded[..], &[b'a'; 29]);
    }

    #[cfg(feature = "compression-deflate")]
    #[tokio::test]
    async fn streaming_deflate_falls_back_for_raw_stream_resembling_zlib_header() {
        let mut crafted = vec![0x08, 0x1d, 0x00, 0xe2, 0xff];
        crafted.extend_from_slice(&[b'a'; 29]);
        crafted.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
        let input: BoxBytesStream = Box::pin(futures_util::stream::once(async move {
            Ok(bytes::Bytes::from(crafted))
        }));
        let decoded =
            decompress_stream(input, Some("deflate"), true, DecompressionLimit::new()).unwrap();
        assert_eq!(collect_stream(decoded).await.unwrap(), vec![b'a'; 29]);
    }
}
