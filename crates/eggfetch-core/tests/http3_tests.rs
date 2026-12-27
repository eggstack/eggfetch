#![allow(
    missing_docs,
    dead_code,
    unused_mut,
    clippy::large_futures,
    clippy::missing_panics_doc,
    clippy::redundant_closure_for_method_calls,
    clippy::inefficient_to_string,
    clippy::manual_let_else,
    clippy::single_char_pattern,
    clippy::match_same_arms,
    clippy::needless_borrow,
    clippy::trim_split_whitespace,
    clippy::too_many_lines,
    clippy::unused_self,
    clippy::items_after_statements,
    clippy::expect_fun_call,
    clippy::len_zero,
    clippy::unnecessary_debug_formatting,
    clippy::format_push_string,
    clippy::new_without_default,
    clippy::map_unwrap_or
)]
#![cfg(feature = "http3")]

//! HTTP/3 integration tests.

mod test_server;

use eggfetch_core::{Client, Error, HttpVersionPolicy};

#[test]
fn http3_only_variant_exists() {
    let policy = HttpVersionPolicy::Http3Only;
    assert_eq!(policy, HttpVersionPolicy::Http3Only);
    assert_ne!(policy, HttpVersionPolicy::Auto { allow_http3: false });
    assert_ne!(policy, HttpVersionPolicy::Http1Only);
    assert_ne!(policy, HttpVersionPolicy::Http2Only);
}

#[test]
fn http3_only_is_debug() {
    let policy = HttpVersionPolicy::Http3Only;
    let debug = format!("{policy:?}");
    assert_eq!(debug, "Http3Only");
}

#[test]
fn http3_only_is_clone() {
    let policy = HttpVersionPolicy::Http3Only;
    let cloned = policy;
    assert_eq!(policy, cloned);
}

#[test]
fn http3_only_is_not_default() {
    let default = HttpVersionPolicy::default();
    assert_eq!(default, HttpVersionPolicy::Auto { allow_http3: false });
    assert_ne!(default, HttpVersionPolicy::Http3Only);
}

#[test]
fn http3_feature_compiles() {
    let err = Error::H3Connect("test".into());
    assert_eq!(err.kind(), "h3_connect");

    let err = Error::H3ConnectionClosed("test".into());
    assert_eq!(err.kind(), "h3_connection_closed");

    let err = Error::H3Stream("test".into());
    assert_eq!(err.kind(), "h3_stream");

    let err = Error::H3Protocol("test".into());
    assert_eq!(err.kind(), "h3_protocol");
}

#[test]
fn error_h3_connect_display() {
    let err = Error::H3Connect("connection refused".into());
    assert_eq!(err.to_string(), "HTTP/3 connect error: connection refused");
}

#[test]
fn error_h3_connect_kind() {
    let err = Error::H3Connect(String::new());
    assert_eq!(err.kind(), "h3_connect");
}

#[test]
fn error_h3_connection_closed_display() {
    let err = Error::H3ConnectionClosed("peer sent GOAWAY".into());
    assert_eq!(
        err.to_string(),
        "HTTP/3 connection closed: peer sent GOAWAY"
    );
}

#[test]
fn error_h3_connection_closed_kind() {
    let err = Error::H3ConnectionClosed(String::new());
    assert_eq!(err.kind(), "h3_connection_closed");
}

#[test]
fn error_h3_stream_display() {
    let err = Error::H3Stream("stream reset".into());
    assert_eq!(err.to_string(), "HTTP/3 stream error: stream reset");
}

#[test]
fn error_h3_stream_kind() {
    let err = Error::H3Stream(String::new());
    assert_eq!(err.kind(), "h3_stream");
}

#[test]
fn error_h3_protocol_display() {
    let err = Error::H3Protocol("unexpected frame".into());
    assert_eq!(err.to_string(), "HTTP/3 protocol error: unexpected frame");
}

#[test]
fn error_h3_protocol_kind() {
    let err = Error::H3Protocol(String::new());
    assert_eq!(err.kind(), "h3_protocol");
}

#[test]
fn build_client_with_http3_only_policy() {
    let client = Client::builder()
        .http_version_policy(HttpVersionPolicy::Http3Only)
        .build();
    let req = client.get("https://example.com/").unwrap().build().unwrap();
    assert_eq!(req.url().scheme(), "https");
}

#[test]
fn build_client_with_http3_only_and_custom_tls() {
    let client = Client::builder()
        .http_version_policy(HttpVersionPolicy::Http3Only)
        .build();
    let req = client
        .get("https://example.com/path")
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(req.url().path(), "/path");
}

#[test]
fn build_client_with_auto_policy() {
    let client = Client::builder()
        .http_version_policy(HttpVersionPolicy::Auto { allow_http3: false })
        .build();
    let req = client.get("https://example.com/").unwrap().build().unwrap();
    assert_eq!(req.url().scheme(), "https");
}

#[test]
fn default_client_uses_auto_policy() {
    let client = Client::new();
    let req = client.get("https://example.com/").unwrap().build().unwrap();
    assert_eq!(req.url().scheme(), "https");
}

#[test]
fn http3_only_request_builds_and_attempts() {
    let client = Client::builder()
        .http_version_policy(HttpVersionPolicy::Http3Only)
        .build();

    let builder = client.get("https://example.com/").unwrap();
    let req = builder.build().unwrap();
    assert_eq!(req.url().host_str(), Some("example.com"));
}

#[tokio::test]
async fn http3_only_send_to_localhost_fails_with_h3_or_unsupported_error() {
    use std::net::TcpListener;

    // Bind and release an ephemeral port for the failure case.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let client = Client::builder()
        .http_version_policy(HttpVersionPolicy::Http3Only)
        .build();

    let url = format!("https://127.0.0.1:{port}/");
    let result = client.get(&url).unwrap().send().await;

    // Accepted errors reflect endpoint setup failure or a missing QUIC server.
    match result {
        Err(Error::Unsupported(_)) => {
            // Endpoint setup can fail before any QUIC request is sent.
        }
        Err(Error::H3Connect(_)) => {}
        Err(Error::H3Protocol(_)) => {}
        Err(Error::H3ConnectionClosed(_)) => {}
        Err(Error::H3Stream(_)) => {}
        Err(Error::Connect(_)) => {
            // UDP refusal or packet loss can surface as a generic Connect error.
        }
        other => {
            panic!(
                "expected H3, Connect, or Unsupported error for Http3Only \
                 request to localhost:{port}, got: {other:?}"
            );
        }
    }
}

#[tokio::test]
async fn auto_policy_to_local_server_works() {
    use test_server::{TestServer, TestServerConfig};

    let server = TestServer::start(&TestServerConfig {
        response_body: Some(b"h3-regression-ok".to_vec()),
        ..Default::default()
    });

    let client = Client::builder()
        .http_version_policy(HttpVersionPolicy::Auto { allow_http3: false })
        .build();

    let mut resp = client.get(&server.url()).unwrap().send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let body = resp.text().await.unwrap();
    assert_eq!(body, "h3-regression-ok");
}
