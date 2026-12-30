//! Bounded CONNECT response-head parser.
//!
//! The parser operates on a caller-owned `tokio::io::BufReader` so bytes
//! already read past `\r\n\r\n` stay buffered for the tunnel. It returns
//! the status without imposing any success policy and never consumes the
//! response body.

#[cfg(feature = "async-io")]
use tokio::io::{AsyncRead, AsyncReadExt, BufReader};

use crate::error::ConnectError;

/// Caller-provided bounds for a CONNECT response head.
///
/// `max_header_count` counts actual header fields only; the status line
/// and the terminal blank line are not counted. Aggregate accounting sums
/// the lengths of header lines without their trailing `CRLF`, excluding
/// the status line and terminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    clippy::struct_field_names,
    reason = "bounds share the `max_` prefix by domain convention; the four limits are always configured together"
)]
pub struct ConnectResponseLimits {
    /// Maximum status-line length in bytes (without `CRLF`).
    pub max_status_line: usize,
    /// Maximum single header-line length in bytes (without `CRLF`).
    pub max_header_line: usize,
    /// Maximum aggregate header bytes (sum of header-line lengths).
    pub max_headers_bytes: usize,
    /// Maximum number of header fields.
    pub max_header_count: usize,
}

impl Default for ConnectResponseLimits {
    /// Eggfetch-oriented defaults matching the historical proxy parser.
    fn default() -> Self {
        Self {
            max_status_line: 4096,
            max_header_line: 8192,
            max_headers_bytes: 65_536,
            max_header_count: 100,
        }
    }
}

impl ConnectResponseLimits {
    /// Create explicit limits.
    #[must_use]
    pub fn new(
        max_status_line: usize,
        max_header_line: usize,
        max_headers_bytes: usize,
        max_header_count: usize,
    ) -> Self {
        Self {
            max_status_line,
            max_header_line,
            max_headers_bytes,
            max_header_count,
        }
    }
}

/// Parsed CONNECT response head.
///
/// Header values are raw bytes (`obs-text` preserved); no whole-head or
/// header-value UTF-8 is required. Duplicate response headers are
/// preserved in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectResponseHead {
    /// Numeric status code (returned intact; no success policy applied).
    pub status: u16,
    /// Response headers as `(name, raw value)` pairs.
    pub headers: Vec<(String, Vec<u8>)>,
    /// Raw reason phrase bytes when present.
    pub reason_phrase: Option<Vec<u8>>,
}

/// Read a CONNECT response head from a buffered stream; bytes buffered past
/// the head terminator remain in `stream` for the caller to drain, and the
/// body is never consumed.
///
/// # Errors
///
/// Returns [`ConnectError`] on I/O failure, truncation, malformed status or
/// header lines, or an exceeded bound; errors never echo unbounded bytes.
#[cfg(feature = "async-io")]
pub async fn read_connect_response_head<S>(
    stream: &mut BufReader<S>,
    limits: &ConnectResponseLimits,
) -> Result<ConnectResponseHead, ConnectError>
where
    S: AsyncRead + Unpin,
{
    let status_line = read_bounded_line(stream, limits.max_status_line)
        .await
        .map_err(|error| match error {
            ConnectError::HeaderLineTooLarge { .. } => ConnectError::StatusLineTooLarge {
                max: limits.max_status_line,
            },
            ConnectError::MalformedHeader => ConnectError::MalformedStatus,
            other => other,
        })?;

    if status_line.is_empty() {
        return Err(ConnectError::MalformedStatus);
    }

    let space = status_line
        .iter()
        .position(|byte| *byte == b' ')
        .ok_or(ConnectError::MalformedStatus)?;
    let version = &status_line[..space];
    if version != b"HTTP/1.0" && version != b"HTTP/1.1" {
        return Err(ConnectError::MalformedStatus);
    }
    let rest = &status_line[space + 1..];
    if rest.len() < 3 || !rest[..3].iter().all(u8::is_ascii_digit) {
        return Err(ConnectError::MalformedStatus);
    }
    if rest.len() > 3 && rest[3] != b' ' {
        return Err(ConnectError::MalformedStatus);
    }
    let status = std::str::from_utf8(&rest[..3])
        .ok()
        .and_then(|text| text.parse::<u16>().ok())
        .ok_or(ConnectError::MalformedStatus)?;
    let reason_phrase = if rest.len() > 4 {
        Some(rest[4..].to_vec())
    } else {
        None
    };

    let mut headers = Vec::new();
    let mut total_header_bytes: usize = 0;
    loop {
        let line = read_bounded_line(stream, limits.max_header_line).await?;
        if line.is_empty() {
            break;
        }
        total_header_bytes = total_header_bytes.checked_add(line.len()).ok_or(
            ConnectError::ResponseHeadTooLarge {
                max: limits.max_headers_bytes,
            },
        )?;
        if total_header_bytes > limits.max_headers_bytes {
            return Err(ConnectError::ResponseHeadTooLarge {
                max: limits.max_headers_bytes,
            });
        }
        if headers.len() >= limits.max_header_count {
            return Err(ConnectError::TooManyHeaders {
                max: limits.max_header_count,
            });
        }
        let colon = line
            .iter()
            .position(|byte| *byte == b':')
            .ok_or(ConnectError::MalformedHeader)?;
        let name_bytes = trim_ows(&line[..colon]);
        let value_bytes = trim_ows(&line[colon + 1..]);
        let name = std::str::from_utf8(name_bytes).map_err(|_| ConnectError::MalformedHeader)?;
        validate_response_header_name(name)?;
        headers.push((name.to_owned(), value_bytes.to_vec()));
    }

    Ok(ConnectResponseHead {
        status,
        headers,
        reason_phrase,
    })
}

/// Read one strict CRLF-terminated line without the terminator.
///
/// Returns [`ConnectError::UnexpectedEof`] on EOF before `\r\n`,
/// [`ConnectError::MalformedHeader`] for a bare LF or embedded CR, and
/// [`ConnectError::HeaderLineTooLarge`] when `max_len` is exceeded. The
/// caller maps the status-line case to `StatusLineTooLarge` or
/// `MalformedStatus`.
#[cfg(feature = "async-io")]
async fn read_bounded_line<S>(
    stream: &mut BufReader<S>,
    max_len: usize,
) -> Result<Vec<u8>, ConnectError>
where
    S: AsyncRead + Unpin,
{
    let mut buf = Vec::with_capacity(256.min(max_len.saturating_add(1)));
    let mut byte = [0_u8; 1];
    loop {
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Err(ConnectError::UnexpectedEof);
        }
        match byte[0] {
            b'\r' => {
                let n = stream.read(&mut byte).await?;
                if n == 0 {
                    return Err(ConnectError::UnexpectedEof);
                }
                if byte[0] != b'\n' {
                    return Err(ConnectError::MalformedHeader);
                }
                return Ok(buf);
            }
            b'\n' => return Err(ConnectError::MalformedHeader),
            other => {
                buf.push(other);
                if buf.len() > max_len {
                    return Err(ConnectError::HeaderLineTooLarge { max: max_len });
                }
            }
        }
    }
}

/// Strip optional whitespace (`SP`/`HTAB`) around a header field.
pub(super) fn trim_ows(value: &[u8]) -> &[u8] {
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

/// Validate a response header name as an HTTP token.
pub(super) fn validate_response_header_name(name: &str) -> Result<(), ConnectError> {
    if name.is_empty() || name.len() > 256 {
        return Err(ConnectError::MalformedHeader);
    }
    for byte in name.bytes() {
        if !is_token_byte(byte) {
            return Err(ConnectError::MalformedHeader);
        }
    }
    Ok(())
}

/// HTTP `tchar` per RFC 9110 §5.1.
fn is_token_byte(byte: u8) -> bool {
    matches!(
        byte,
        b'!' | b'#'
            | b'$'
            | b'%'
            | b'&'
            | b'\''
            | b'*'
            | b'+'
            | b'-'
            | b'.'
            | b'^'
            | b'_'
            | b'`'
            | b'|'
            | b'~'
            | b'0'..=b'9'
            | b'A'..=b'Z'
            | b'a'..=b'z'
    )
}
