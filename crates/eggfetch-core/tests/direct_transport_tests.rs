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
#![cfg(all(feature = "advanced-routing", feature = "redirects"))]
//! Direct transport integration tests.

mod test_server;

use std::net::SocketAddr;
use std::time::Duration;

use eggfetch_core::transport::direct_connector::{SocketOption, SocketOptionKind};
use eggfetch_core::{Client, Error, Timeout, TimeoutPhase};
use test_server::{TestServer, TestServerConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::test]
async fn test_static_destination_preserves_logical_host_and_skips_dns() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        loop {
            let mut byte = [0u8; 1];
            if stream.read_exact(&mut byte).await.is_err() {
                break;
            }
            request.push(byte[0]);
            if request.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let request = String::from_utf8_lossy(&request).to_ascii_lowercase();
        assert!(
            request.contains("host: pinned.invalid:"),
            "request was {request:?}"
        );
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .await
            .unwrap();
    });

    let client = Client::builder().follow_redirects(true).build();
    let url = format!("http://pinned.invalid:{}/", address.port());
    let mut response = client
        .get(&url)
        .unwrap()
        .resolved_addresses([address])
        .send()
        .await
        .unwrap();
    assert_eq!(response.bytes().await.unwrap(), "ok");
    assert_eq!(client.transport_metrics().snapshot().direct_dns_attempts, 0);
    server.await.unwrap();
}

#[tokio::test]
async fn test_static_destination_allows_no_dns_fallback() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let client = Client::builder().follow_redirects(true).build();
    let url = format!("http://never-resolved.invalid:{}/", address.port());
    let error = client
        .get(&url)
        .unwrap()
        .resolved_addresses([address])
        .send()
        .await
        .unwrap_err();
    assert_eq!(client.transport_metrics().snapshot().direct_dns_attempts, 0);
    assert!(matches!(error, Error::Connect(_) | Error::HyperClient(_)));
}

#[tokio::test]
async fn test_static_destination_survives_same_origin_redirect() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        for (status, location, body) in [("302 Found", Some("/next"), ""), ("200 OK", None, "done")]
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request).await;
            let location_header = location
                .map(|value| format!("Location: {value}\r\n"))
                .unwrap_or_default();
            let response = format!(
                "HTTP/1.1 {status}\r\n{location_header}Content-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let client = Client::builder().follow_redirects(true).build();
    let url = format!("http://pinned.invalid:{}/start", address.port());
    let mut response = client
        .get(&url)
        .unwrap()
        .resolved_addresses([address])
        .send()
        .await
        .unwrap();
    assert_eq!(response.bytes().await.unwrap(), "done");
    server.await.unwrap();
}

#[tokio::test]
async fn test_static_destination_rejects_cross_origin_redirect() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0u8; 1024];
        let _ = stream.read(&mut request).await;
        stream
            .write_all(
                b"HTTP/1.1 302 Found\r\nLocation: http://other.invalid/\r\nContent-Length: 0\r\n\r\n",
            )
            .await
            .unwrap();
    });

    let client = Client::builder().follow_redirects(true).build();
    let url = format!("http://pinned.invalid:{}/start", address.port());
    let error = client
        .get(&url)
        .unwrap()
        .resolved_addresses([address])
        .send()
        .await
        .unwrap_err();
    assert!(matches!(error, Error::ResolvedTargetRedirect));
    server.await.unwrap();
}

fn tcp_nodelay_option() -> SocketOption {
    SocketOption {
        level: 6,  // IPPROTO_TCP
        option: 1, // TCP_NODELAY
        value: 1i32.to_ne_bytes().to_vec(),
        kind: Some(SocketOptionKind::TcpNoDelay),
    }
}

fn unrecognized_option() -> SocketOption {
    SocketOption {
        level: 999,
        option: 999,
        value: vec![0, 1, 2, 3],
        kind: None,
    }
}

fn short_value_option() -> SocketOption {
    SocketOption {
        level: 6,
        option: 1,
        value: vec![1],
        kind: Some(SocketOptionKind::TcpNoDelay),
    }
}

#[tokio::test]
async fn test_direct_connector_resolves_ipv6_literal_host() {
    let Ok(listener) = TcpListener::bind("[::1]:0").await else {
        return;
    };
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0u8; 1024];
        let _ = stream.read(&mut request).await;
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .await
            .unwrap();
    });

    let client = Client::builder()
        .socket_options(vec![tcp_nodelay_option()])
        .timeout(Timeout {
            total: Some(Duration::from_secs(5)),
            ..Default::default()
        })
        .build();
    let url = format!("http://[::1]:{}/ipv6", address.port());
    let mut response = client.get(&url).unwrap().send().await.unwrap();
    assert_eq!(response.bytes().await.unwrap(), "ok");
    server.await.unwrap();
}

#[tokio::test]
async fn test_pool_isolation_different_socket_options() {
    let mut server = TestServer::start(&TestServerConfig::default());
    let url = server.url();

    let client_a = Client::builder()
        .socket_options(vec![tcp_nodelay_option()])
        .build();

    let client_b = Client::builder().build();

    let mut resp_a = client_a.get(&url).unwrap().send().await.unwrap();
    assert!(resp_a.is_success());
    let _ = resp_a.bytes().await;

    let mut resp_b = client_b.get(&url).unwrap().send().await.unwrap();
    assert!(resp_b.is_success());
    let _ = resp_b.bytes().await;

    server.shutdown();
}

#[tokio::test]
async fn test_pool_isolation_different_local_address() {
    let mut server = TestServer::start(&TestServerConfig::default());
    let url = server.url();

    let client_a = Client::builder()
        .local_address("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .build();

    let client_b = Client::builder()
        .local_address("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .build();

    let mut resp_a = client_a.get(&url).unwrap().send().await.unwrap();
    assert!(resp_a.is_success());
    let _ = resp_a.bytes().await;

    let mut resp_b = client_b.get(&url).unwrap().send().await.unwrap();
    assert!(resp_b.is_success());
    let _ = resp_b.bytes().await;

    server.shutdown();
}

#[cfg(unix)]
#[tokio::test]
async fn test_pool_isolation_uds_vs_tcp() {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let sock_path = "/tmp/eggfetch_test_isolation.sock";
    let _ = std::fs::remove_file(sock_path);

    let shutdown = Arc::new(AtomicBool::new(false));
    let sd = shutdown.clone();

    let listener = UnixListener::bind(sock_path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let handle = std::thread::spawn(move || {
        while !sd.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // Accepted Unix sockets may inherit nonblocking mode; fixtures read blocking.
                    stream.set_nonblocking(false).unwrap();
                    let mut buf = [0u8; 4096];
                    let mut request = Vec::new();
                    while !request.windows(4).any(|window| window == b"\r\n\r\n")
                        && request.len() < 16 * 1024
                    {
                        let read = stream.read(&mut buf).unwrap_or(0);
                        if read == 0 {
                            break;
                        }
                        request.extend_from_slice(&buf[..read]);
                    }
                    if !request.windows(4).any(|window| window == b"\r\n\r\n") {
                        continue;
                    }
                    let response = b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\nUDS-OK!";
                    let _ = stream.write_all(response);
                    let _ = stream.flush();
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let uds_client = Client::builder().uds_path(sock_path.to_owned()).build();

    let mut tcp_server = TestServer::start(&TestServerConfig::default());
    let tcp_url = tcp_server.url();

    let mut resp = uds_client
        .get("http://localhost/test")
        .unwrap()
        .send()
        .await
        .unwrap();
    assert!(resp.is_success());
    let _ = resp.bytes().await;

    let mut resp = uds_client.get(&tcp_url).unwrap().send().await.unwrap();
    assert!(resp.is_success());
    let _ = resp.bytes().await;

    shutdown.store(true, Ordering::SeqCst);
    let _ = handle.join();
    let _ = std::fs::remove_file(sock_path);
    tcp_server.shutdown();
}

#[tokio::test]
async fn test_direct_connector_connect_timeout() {
    let client = Client::builder()
        .local_address("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .timeout(Timeout {
            total: Some(Duration::from_secs(5)),
            ..Timeout::default()
        })
        .build();

    let result = client.get("http://192.0.2.1:80/").unwrap().send().await;

    assert!(result.is_err(), "expected error for unroutable address");
}

#[tokio::test]
async fn test_direct_connector_total_timeout() {
    let mut server = TestServer::start(&TestServerConfig {
        response_delay_ms: 500,
        ..Default::default()
    });
    let url = server.url();

    let client = Client::builder()
        .local_address("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .timeout(Timeout {
            total: Some(Duration::from_millis(100)),
            ..Timeout::default()
        })
        .build();

    let result = client.get(&url).unwrap().send().await;
    assert!(result.is_err(), "expected total timeout");
    let err = result.unwrap_err();
    assert!(
        matches!(
            err,
            Error::Timeout {
                phase: TimeoutPhase::Total,
                ..
            }
        ),
        "expected total timeout, got: {err:?}"
    );

    server.shutdown();
}

#[cfg(unix)]
#[tokio::test]
async fn test_uds_total_timeout() {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let sock_path = "/tmp/eggfetch_test_uds_timeout.sock";
    let _ = std::fs::remove_file(sock_path);

    let shutdown = Arc::new(AtomicBool::new(false));
    let sd = shutdown.clone();

    let listener = UnixListener::bind(sock_path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let handle = std::thread::spawn(move || {
        while !sd.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // Accepted Unix sockets may inherit nonblocking mode; fixtures read blocking.
                    stream.set_nonblocking(false).unwrap();
                    let mut buf = [0u8; 4096];
                    let _ = stream.read(&mut buf).unwrap_or(0);
                    std::thread::sleep(Duration::from_secs(5));
                    let response = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK";
                    let _ = stream.write_all(response);
                    let _ = stream.flush();
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let client = Client::builder()
        .uds_path(sock_path.to_owned())
        .timeout(Timeout {
            total: Some(Duration::from_millis(100)),
            ..Timeout::default()
        })
        .build();

    let result = client.get("http://localhost/test").unwrap().send().await;

    assert!(result.is_err(), "expected UDS timeout");
    let err = result.unwrap_err();
    assert!(
        matches!(
            err,
            Error::Timeout {
                phase: TimeoutPhase::Total,
                ..
            }
        ),
        "expected total timeout, got: {err:?}"
    );

    shutdown.store(true, Ordering::SeqCst);
    let _ = handle.join();
    let _ = std::fs::remove_file(sock_path);
}

#[tokio::test]
async fn test_direct_connector_cancellation() {
    let mut server = TestServer::start(&TestServerConfig {
        response_delay_ms: 200,
        ..Default::default()
    });
    let url = server.url();

    let client = Client::builder()
        .local_address("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .max_connections(1)
        .build();

    let handle = tokio::spawn({
        let client = client.clone();
        let url = url.clone();
        async move { client.get(&url).unwrap().send().await }
    });

    tokio::time::sleep(Duration::from_millis(50)).await;
    handle.abort();

    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut resp = client.get(&url).unwrap().send().await.unwrap();
    assert!(resp.is_success());
    let _ = resp.bytes().await;

    server.shutdown();
}

#[cfg(unix)]
#[tokio::test]
async fn test_uds_cancellation() {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let sock_path = "/tmp/eggfetch_test_uds_cancel.sock";
    let _ = std::fs::remove_file(sock_path);

    let shutdown = Arc::new(AtomicBool::new(false));
    let sd = shutdown.clone();

    let listener = UnixListener::bind(sock_path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let handle = std::thread::spawn(move || {
        while !sd.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // Accepted Unix sockets may inherit nonblocking mode; fixtures read blocking.
                    stream.set_nonblocking(false).unwrap();
                    let mut buf = [0u8; 4096];
                    let _ = stream.read(&mut buf).unwrap_or(0);
                    std::thread::sleep(Duration::from_millis(300));
                    let response = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK";
                    let _ = stream.write_all(response);
                    let _ = stream.flush();
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let client = Client::builder().uds_path(sock_path.to_owned()).build();

    let handle_req = tokio::spawn({
        let client = client.clone();
        async move { client.get("http://localhost/test").unwrap().send().await }
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    handle_req.abort();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut resp = client
        .get("http://localhost/test")
        .unwrap()
        .send()
        .await
        .unwrap();
    assert!(resp.is_success());
    let _ = resp.bytes().await;

    shutdown.store(true, Ordering::SeqCst);
    let _ = handle.join();
    let _ = std::fs::remove_file(sock_path);
}

#[tokio::test]
async fn test_standard_tcp_path_unchanged() {
    let mut server = TestServer::start(&TestServerConfig::default());
    let url = server.url();

    let client = Client::builder().build();

    let mut resp = client.get(&url).unwrap().send().await.unwrap();
    assert!(resp.is_success());

    let body = resp.text().await.unwrap();
    assert_eq!(body, "OK");

    server.shutdown();
}

#[tokio::test]
async fn test_direct_connector_same_response_as_standard() {
    let mut server = TestServer::start(&TestServerConfig::default());
    let url = server.url();

    let standard_client = Client::builder().build();
    let direct_client = Client::builder()
        .socket_options(vec![tcp_nodelay_option()])
        .build();

    let mut resp_std = standard_client.get(&url).unwrap().send().await.unwrap();
    let mut resp_dir = direct_client.get(&url).unwrap().send().await.unwrap();

    assert_eq!(resp_std.status(), resp_dir.status());
    assert_eq!(
        resp_std.text().await.unwrap(),
        resp_dir.text().await.unwrap()
    );

    server.shutdown();
}

#[tokio::test]
async fn test_unrecognized_socket_option_errors() {
    let mut server = TestServer::start(&TestServerConfig::default());
    let url = server.url();

    let client = Client::builder()
        .socket_options(vec![unrecognized_option()])
        .build();

    let result = client.get(&url).unwrap().send().await;
    assert!(
        result.is_err(),
        "expected error for unrecognized socket option"
    );
    // Hyper wraps the error; this test checks propagation only.
}

#[tokio::test]
async fn test_short_socket_option_value_errors() {
    let mut server = TestServer::start(&TestServerConfig::default());
    let url = server.url();

    let client = Client::builder()
        .socket_options(vec![short_value_option()])
        .build();

    let result = client.get(&url).unwrap().send().await;
    assert!(
        result.is_err(),
        "expected error for short socket option value"
    );
    // Hyper wraps the error; this test checks propagation only.
}

#[cfg(unix)]
#[tokio::test]
async fn test_uds_https_rejected() {
    let client = Client::builder()
        .uds_path("/tmp/test.sock".to_owned())
        .build();

    let result = client.get("https://localhost/test").unwrap().send().await;

    assert!(result.is_err(), "expected error for HTTPS over UDS");
    let err = result.unwrap_err();
    assert!(matches!(err.kind(), "hyper_client" | "connect" | "tls"));
}
