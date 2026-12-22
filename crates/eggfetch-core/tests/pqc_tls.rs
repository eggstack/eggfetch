//! Loopback HTTPS and HTTP/3 checks for default and strict hybrid TLS policy.

#![cfg(all(feature = "tls-aws-lc-pqc", feature = "high-level-url"))]

use std::sync::Arc;

use eggfetch_core::{Client, HttpVersionPolicy, PqcPolicy, TlsConfig};
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::{NamedGroup, ServerConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

fn client_and_server(
    policy: Option<PqcPolicy>,
    classical: bool,
    single_hybrid: bool,
) -> (TlsConfig, ServerConfig) {
    let certificate = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    if classical {
        provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519];
    } else if single_hybrid {
        provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768];
    }
    let server = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.cert.der().clone()],
            PrivatePkcs8KeyDer::from(certificate.key_pair.serialize_der()).into(),
        )
        .unwrap();
    let builder = TlsConfig::builder()
        .ca_certificate_der(vec![certificate.cert.der().to_vec()])
        .unwrap();
    let builder = match policy {
        Some(policy) => builder.pqc_policy(policy),
        None => builder,
    };
    (builder.build(), server)
}

async fn get_https(policy: Option<PqcPolicy>, classical: bool) -> Option<NamedGroup> {
    let (tls, mut server) = client_and_server(policy, classical, false);
    server.alpn_protocols = vec![b"http/1.1".to_vec()];
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(server));
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = acceptor.accept(stream).await.ok()?;
        let group = stream
            .get_ref()
            .1
            .negotiated_key_exchange_group()
            .unwrap()
            .name();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") && head.len() < 4096 {
            head.push(stream.read_u8().await.unwrap());
        }
        assert!(head.starts_with(b"GET / HTTP/1.1\r\n"));
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
        Some(group)
    });
    let client = Client::builder()
        .tls_config(tls)
        .http_version_policy(HttpVersionPolicy::Http1Only)
        .build();
    let response = client
        .get(&format!("https://{address}/"))
        .unwrap()
        .send()
        .await;
    let group = server.await.unwrap();
    if let Ok(mut response) = response {
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(response.text().await.unwrap(), "ok");
        assert!(group.is_some());
    } else {
        assert!(group.is_none());
    }
    group
}

#[tokio::test]
async fn actual_eggfetch_https_negotiates_hybrid_and_refuses_classical_when_required() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        assert_eq!(
            get_https(None, false).await,
            Some(NamedGroup::X25519MLKEM768)
        );
        assert_eq!(get_https(None, true).await, Some(NamedGroup::X25519));
        assert_eq!(
            get_https(Some(PqcPolicy::PreferHybrid), false).await,
            Some(NamedGroup::X25519MLKEM768)
        );
        assert_eq!(
            get_https(Some(PqcPolicy::RequireHybrid), false).await,
            Some(NamedGroup::X25519MLKEM768)
        );
        assert_eq!(
            get_https(Some(PqcPolicy::PreferHybrid), true).await,
            Some(NamedGroup::X25519)
        );
        assert_eq!(get_https(Some(PqcPolicy::RequireHybrid), true).await, None);
    })
    .await
    .unwrap();
}

#[cfg(feature = "http3")]
async fn get_http3(policy: Option<PqcPolicy>, classical: bool) {
    let (tls, mut server) = client_and_server(policy, classical, true);
    let reject = policy == Some(PqcPolicy::RequireHybrid) && classical;
    server.alpn_protocols = vec![b"h3".to_vec()];
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(server).unwrap();
    let endpoint = quinn::Endpoint::server(
        quinn::ServerConfig::with_crypto(Arc::new(crypto)),
        "127.0.0.1:0".parse().unwrap(),
    )
    .unwrap();
    let address = endpoint.local_addr().unwrap();
    let server_endpoint = endpoint.clone();
    let server = tokio::spawn(async move {
        let incoming = server_endpoint.accept().await.unwrap();
        match incoming.await {
            Ok(conn) => {
                assert!(
                    !reject,
                    "strict client must not complete classical QUIC TLS"
                );
                let mut h3 =
                    h3::server::Connection::<_, bytes::Bytes>::new(h3_quinn::Connection::new(conn))
                        .await
                        .unwrap();
                let (req, mut stream) = h3
                    .accept()
                    .await
                    .unwrap()
                    .unwrap()
                    .resolve_request()
                    .await
                    .unwrap();
                assert_eq!(req.method(), http::Method::GET);
                stream.send_response(http::Response::new(())).await.unwrap();
                stream
                    .send_data(bytes::Bytes::from_static(b"ok"))
                    .await
                    .unwrap();
                stream.finish().await.unwrap();
                // Keep the H3 connection driver alive until the product client
                // confirms receipt; abort this fixture task after the check.
                let _ = h3.accept().await;
            }
            Err(err) => assert!(reject, "expected QUIC TLS success: {err}"),
        }
    });
    let client = Client::builder()
        .tls_config(tls)
        .http_version_policy(HttpVersionPolicy::Http3Only)
        .build();
    let result = client
        .get(&format!("https://{address}/"))
        .unwrap()
        .send()
        .await;
    if reject {
        assert!(result.is_err());
        server.await.unwrap();
    } else {
        // A successful request with the server restricted to exactly one group
        // proves hybrid negotiation; Quinn does not expose the group here.
        let mut response = result.unwrap();
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(response.text().await.unwrap(), "ok");
        server.abort();
        let _ = server.await;
    }
}

#[cfg(feature = "http3")]
#[tokio::test]
async fn actual_eggfetch_http3_uses_hybrid_peer_and_refuses_classical() {
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        get_http3(None, false).await;
        get_http3(None, true).await;
        get_http3(Some(PqcPolicy::RequireHybrid), false).await;
        get_http3(Some(PqcPolicy::RequireHybrid), true).await;
    })
    .await
    .unwrap();
}
