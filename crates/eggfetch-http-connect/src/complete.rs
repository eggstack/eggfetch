//! Complete-head parsing without a transport or runtime.

use crate::response::{trim_ows, validate_response_header_name};
use crate::{ConnectError, ConnectResponseHead};

/// The explicitly parsed HTTP version, not a tunnel acceptance policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectHttpVersion {
    /// HTTP/1.0 response.
    Http10,
    /// HTTP/1.1 response.
    Http11,
}

/// Syntax policy for the complete-head parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectHeadSyntax {
    /// Preserve raw HTTP field values and reason phrase, including obs-text.
    Raw,
    /// Require the complete head to be UTF-8 in addition to HTTP framing.
    Utf8,
}

/// Parsed response with exact wire boundary and HTTP version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompleteConnectResponse {
    /// Response HTTP version.
    pub version: ConnectHttpVersion,
    /// Numeric status, duplicate headers and raw reason without success policy.
    pub head: ConnectResponseHead,
    /// Bytes through the final CRLF; subsequent bytes belong to the tunnel.
    pub consumed: usize,
}

/// Parse a complete CONNECT response head at the beginning of a byte slice.
///
/// The total limit includes the status line, every header and all CRLF bytes.
/// The parser never inspects bytes beyond the bounded head. Both syntax
/// profiles reject bare LF, embedded CR, obsolete folded fields, whitespace
/// before a colon and forbidden control bytes. No status is accepted or
/// rejected on behalf of the caller, and no bytes after the head are consumed.
///
/// # Errors
///
/// Returns a bounded protocol error for incomplete or malformed input or a
/// head exceeding the inclusive wire-byte limit.
pub fn parse_connect_response_head(
    input: &[u8],
    max_wire_bytes: usize,
    syntax: ConnectHeadSyntax,
) -> Result<CompleteConnectResponse, ConnectError> {
    let bounded = &input[..input.len().min(max_wire_bytes)];
    let Some(end) = bounded.windows(4).position(|window| window == b"\r\n\r\n") else {
        return if input.len() >= max_wire_bytes {
            Err(ConnectError::ResponseHeadTooLarge {
                max: max_wire_bytes,
            })
        } else {
            Err(ConnectError::UnexpectedEof)
        };
    };
    let consumed = end + 4;
    let wire = &bounded[..consumed];
    if syntax == ConnectHeadSyntax::Utf8 && std::str::from_utf8(wire).is_err() {
        return Err(ConnectError::MalformedHeader);
    }
    let mut lines = wire[..end + 2].split_inclusive(|byte| *byte == b'\n');
    let line = strict_line(lines.next().ok_or(ConnectError::MalformedStatus)?)
        .map_err(|_| ConnectError::MalformedStatus)?;
    let (version, status_line) = if let Some(rest) = line.strip_prefix(b"HTTP/1.0 ") {
        (ConnectHttpVersion::Http10, rest)
    } else if let Some(rest) = line.strip_prefix(b"HTTP/1.1 ") {
        (ConnectHttpVersion::Http11, rest)
    } else {
        return Err(ConnectError::MalformedStatus);
    };
    let digits = status_line.get(..3).ok_or(ConnectError::MalformedStatus)?;
    if !digits.iter().all(u8::is_ascii_digit) {
        return Err(ConnectError::MalformedStatus);
    }
    let status = digits
        .iter()
        .fold(0_u16, |value, digit| value * 10 + u16::from(*digit - b'0'));
    let reason_phrase = match status_line.get(3..) {
        Some(b"") => None,
        Some([b' ', reason @ ..]) if valid_field_bytes(reason) => {
            (!reason.is_empty()).then(|| reason.to_vec())
        }
        _ => return Err(ConnectError::MalformedStatus),
    };
    let mut headers = Vec::new();
    for line in lines {
        let line = strict_line(line)?;
        let colon = line
            .iter()
            .position(|byte| *byte == b':')
            .ok_or(ConnectError::MalformedHeader)?;
        let name =
            std::str::from_utf8(&line[..colon]).map_err(|_| ConnectError::MalformedHeader)?;
        validate_response_header_name(name)?;
        let value = &line[colon + 1..];
        if !valid_field_bytes(value) {
            return Err(ConnectError::MalformedHeader);
        }
        headers.push((name.to_owned(), trim_ows(value).to_vec()));
    }
    Ok(CompleteConnectResponse {
        version,
        head: ConnectResponseHead {
            status,
            headers,
            reason_phrase,
        },
        consumed,
    })
}

fn strict_line(line: &[u8]) -> Result<&[u8], ConnectError> {
    let line = line
        .strip_suffix(b"\r\n")
        .ok_or(ConnectError::MalformedHeader)?;
    if line.iter().any(|byte| matches!(byte, b'\r' | b'\n')) {
        return Err(ConnectError::MalformedHeader);
    }
    Ok(line)
}

fn valid_field_bytes(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|byte| !matches!(byte, 0x00..=0x08 | 0x0a..=0x1f | 0x7f))
}
