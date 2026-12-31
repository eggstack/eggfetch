//! Exact head limits and caller-owned tunnel bytes.

use eggfetch_http_connect::{
    parse_connect_response_head, ConnectError, ConnectHeadSyntax, ConnectHttpVersion,
};

#[test]
fn versions_status_and_tunnel_boundary() {
    for (version, label) in [
        (ConnectHttpVersion::Http10, "HTTP/1.0"),
        (ConnectHttpVersion::Http11, "HTTP/1.1"),
    ] {
        for status in [200, 206, 407, 503] {
            let head = format!("{label} {status} Message\r\nX-Test: one\r\nX-Test: two\r\n\r\n");
            let mut wire = head.as_bytes().to_vec();
            wire.extend_from_slice(b"\x16\x03\x01TUNNEL");
            let parsed =
                parse_connect_response_head(&wire, head.len(), ConnectHeadSyntax::Utf8).unwrap();
            assert_eq!(parsed.version, version);
            assert_eq!(parsed.head.status, status);
            assert_eq!(parsed.head.headers.len(), 2);
            assert_eq!(parsed.head.headers[0].1, b"one");
            assert_eq!(parsed.head.headers[1].1, b"two");
            assert_eq!(parsed.consumed, head.len());
            assert_eq!(&wire[parsed.consumed..], b"\x16\x03\x01TUNNEL");
        }
    }
}

#[test]
fn inclusive_whole_wire_bounds() {
    for limit in [1024, 16 * 1024] {
        let prefix = b"HTTP/1.1 200 OK\r\nX: ";
        let suffix = b"\r\n\r\n";
        let mut head = prefix.to_vec();
        head.resize(limit - suffix.len(), b'a');
        head.extend_from_slice(suffix);
        assert_eq!(
            parse_connect_response_head(&head, limit, ConnectHeadSyntax::Raw)
                .unwrap()
                .consumed,
            limit
        );
        assert_eq!(
            parse_connect_response_head(&head, limit - 1, ConnectHeadSyntax::Raw),
            Err(ConnectError::ResponseHeadTooLarge { max: limit - 1 })
        );
        assert_eq!(
            parse_connect_response_head(&head[..limit - 1], limit, ConnectHeadSyntax::Raw),
            Err(ConnectError::UnexpectedEof)
        );
    }
}

#[test]
fn invalid_version_framing_and_fields_refused() {
    for wire in [
        &b"HTTP/2.0 200 OK\r\n\r\n"[..],
        &b"HTTP/1.1 20 OK\r\n\r\n"[..],
        &b"HTTP/1.1 200X\r\n\r\n"[..],
        &b"HTTP/1.1 200\nX: y\r\n\r\n"[..],
        &b"HTTP/1.1 200\r\nX: y\rX\r\n\r\n"[..],
        &b"HTTP/1.1 200\r\n X: y\r\n\r\n"[..],
        &b"HTTP/1.1 200\r\nX : y\r\n\r\n"[..],
        &b"HTTP/1.1 200\r\nX: y\x00\r\n\r\n"[..],
        &b"HTTP/1.1 200 bad\x7f\r\n\r\n"[..],
    ] {
        for syntax in [ConnectHeadSyntax::Raw, ConnectHeadSyntax::Utf8] {
            assert!(parse_connect_response_head(wire, 1024, syntax).is_err());
        }
    }
}

#[test]
fn raw_and_utf8_profiles_and_incomplete_prefixes() {
    let raw = b"HTTP/1.1 200 ok\r\nX: \xff\r\n\r\n";
    let head = parse_connect_response_head(raw, 1024, ConnectHeadSyntax::Raw).unwrap();
    assert_eq!(head.head.headers[0].1, b"\xff");
    assert!(parse_connect_response_head(raw, 1024, ConnectHeadSyntax::Utf8).is_err());
    let utf8 = "HTTP/1.1 200 ok\r\nX: café\r\n\r\n".as_bytes();
    for split in 0..utf8.len() {
        assert_eq!(
            parse_connect_response_head(&utf8[..split], 1024, ConnectHeadSyntax::Utf8),
            Err(ConnectError::UnexpectedEof)
        );
    }
    assert!(parse_connect_response_head(utf8, 1024, ConnectHeadSyntax::Utf8).is_ok());
}
