//! Disposable confidentiality-only TLS qualification. Not a production policy.
use std::{
    io::{Cursor, Read, Write},
    sync::Arc,
    time::Duration,
};

use eggfetch_core::{Client, Timeout, TlsConfig, TlsVersion};
use rcgen::{generate_simple_self_signed, CertifiedKey};
use rustls::{
    crypto::{
        aws_lc_rs::{
            self,
            cipher_suite::{TLS13_AES_128_GCM_SHA256, TLS13_AES_256_GCM_SHA384},
            kx_group::{MLKEM1024, SECP384R1, X25519MLKEM768},
        },
        CryptoProvider, SupportedKxGroup,
    },
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName},
    ClientConfig, ClientConnection, Error, HandshakeKind, ProtocolVersion, ServerConfig,
    ServerConnection, SupportedCipherSuite,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const STRICT_GROUPS: &[&dyn SupportedKxGroup] = &[MLKEM1024];

struct Fixture {
    cert: CertificateDer<'static>,
    key: PrivatePkcs8KeyDer<'static>,
}

impl Fixture {
    fn new() -> Self {
        // rcgen's conventional self-signed identity is deliberately not PQ authentication.
        let CertifiedKey { cert, key_pair } =
            generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()])
                .unwrap();
        Self {
            cert: cert.der().clone(),
            key: PrivatePkcs8KeyDer::from(key_pair.serialize_der()),
        }
    }
}

fn provider(group: &'static dyn SupportedKxGroup, suite: SupportedCipherSuite) -> Arc<CryptoProvider> {
    let mut p = aws_lc_rs::default_provider();
    p.kx_groups = vec![group];
    p.cipher_suites = vec![suite];
    assert_eq!(p.kx_groups.len(), 1);
    assert_eq!(p.cipher_suites.len(), 1);
    Arc::new(p)
}

fn eggfetch_tls(
    root: &Fixture,
    group: &'static dyn SupportedKxGroup,
    suite: SupportedCipherSuite,
) -> TlsConfig {
    TlsConfig::builder()
        .crypto_provider(provider(group, suite))
        .ca_certificate_der(vec![root.cert.as_ref().to_vec()])
        .unwrap()
        .min_tls_version(TlsVersion::Tls13)
        .max_tls_version(TlsVersion::Tls13)
        .build()
}

fn client_config(
    root: &Fixture,
    group: &'static dyn SupportedKxGroup,
    suite: SupportedCipherSuite,
    disable_resumption: bool,
) -> Arc<ClientConfig> {
    let mut config = eggfetch_tls(root, group, suite).build_rustls_config().unwrap();
    // This explicit fixture restriction is not supplied by EggFetch's custom
    // provider builder. Its existing RequireHybrid policy selects only 768.
    if disable_resumption {
        config.resumption = rustls::client::Resumption::disabled();
    }
    config.enable_early_data = false;
    Arc::new(config)
}

fn server_config(
    fixture: &Fixture,
    group: &'static dyn SupportedKxGroup,
    suite: SupportedCipherSuite,
    disable_resumption: bool,
) -> Arc<ServerConfig> {
    let mut config = ServerConfig::builder_with_provider(provider(group, suite))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![fixture.cert.clone()], fixture.key.clone_key().into())
        .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    if disable_resumption {
        config.send_tls13_tickets = 0;
        config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    }
    config.max_early_data_size = 0;
    config.send_half_rtt_data = false;
    Arc::new(config)
}

fn transfer(c: &mut ClientConnection, s: &mut ServerConnection) -> Result<(), Error> {
    // Actual TLS records exchanged over bounded in-memory transport.
    for _ in 0..32 {
        let mut cs = Vec::new();
        for _ in 0..32 {
            if !c.wants_write() {
                break;
            }
            assert!(c.write_tls(&mut cs).unwrap() > 0);
            assert!(cs.len() <= 65_536);
        }
        assert!(!c.wants_write(), "client write bound");
        let mut cur = Cursor::new(&cs);
        while cur.position() < cs.len() as u64 {
            assert!(s.read_tls(&mut cur).unwrap() > 0);
            s.process_new_packets()?;
        }
        let mut sc = Vec::new();
        for _ in 0..32 {
            if !s.wants_write() {
                break;
            }
            assert!(s.write_tls(&mut sc).unwrap() > 0);
            assert!(sc.len() <= 65_536);
        }
        assert!(!s.wants_write(), "server write bound");
        let mut cur = Cursor::new(&sc);
        while cur.position() < sc.len() as u64 {
            assert!(c.read_tls(&mut cur).unwrap() > 0);
            c.process_new_packets()?;
        }
        if !c.is_handshaking() && !s.is_handshaking() && !c.wants_write() && !s.wants_write()
        {
            return Ok(());
        }
        assert!(!cs.is_empty() || !sc.is_empty(), "handshake stalled");
    }
    panic!("handshake round bound");
}

fn connections(
    client: Arc<ClientConfig>,
    server: Arc<ServerConfig>,
    host: &'static str,
) -> (ClientConnection, ServerConnection) {
    (
        ClientConnection::new(client, ServerName::try_from(host).unwrap()).unwrap(),
        ServerConnection::new(server).unwrap(),
    )
}

fn assert_full(c: &ClientConnection, s: &ServerConnection, group: &dyn SupportedKxGroup) {
    let expected_suite = TLS13_AES_256_GCM_SHA384.suite();
    assert_eq!(c.protocol_version(), Some(ProtocolVersion::TLSv1_3));
    assert_eq!(s.protocol_version(), Some(ProtocolVersion::TLSv1_3));
    assert_eq!(c.negotiated_cipher_suite().unwrap().suite(), expected_suite);
    assert_eq!(s.negotiated_cipher_suite().unwrap().suite(), expected_suite);
    assert_eq!(c.negotiated_key_exchange_group().unwrap().name(), group.name());
    assert_eq!(s.negotiated_key_exchange_group().unwrap().name(), group.name());
    assert!(matches!(
        c.handshake_kind(),
        Some(HandshakeKind::Full | HandshakeKind::FullWithHelloRetryRequest)
    ));
    assert!(matches!(
        s.handshake_kind(),
        Some(HandshakeKind::Full | HandshakeKind::FullWithHelloRetryRequest)
    ));
    println!("FULL {:?} {:?} TLSv1_3 (conventional certificate)", group.name(), expected_suite);
}

fn require_refusal(
    client: Arc<ClientConfig>,
    server: Arc<ServerConfig>,
    host: &'static str,
    reason: &str,
    certificate_error: bool,
) {
    let (mut c, mut s) = connections(client, server, host);
    let err = transfer(&mut c, &mut s).expect_err("incompatible handshake unexpectedly succeeded");
    assert!(c.is_handshaking() || s.is_handshaking());
    if certificate_error {
        assert!(matches!(err, Error::InvalidCertificate(_)), "{err:?}");
    } else {
        assert!(matches!(err, Error::PeerIncompatible(_)), "{err:?}");
    }
    println!("REFUSED {reason}: {err:?}");
}

#[test]
fn strict_group_suite_and_fresh_handshakes() {
    for &group in STRICT_GROUPS {
        let fixture = Fixture::new();
        let ordinary_c = client_config(&fixture, group, TLS13_AES_256_GCM_SHA384, false);
        let ordinary_s = server_config(&fixture, group, TLS13_AES_256_GCM_SHA384, false);
        let (mut c, mut s) = connections(ordinary_c.clone(), ordinary_s.clone(), "localhost");
        transfer(&mut c, &mut s).unwrap();
        assert_full(&c, &s, group);
        let (mut c, mut s) = connections(ordinary_c, ordinary_s, "localhost");
        transfer(&mut c, &mut s).unwrap();
        assert_eq!(c.handshake_kind(), Some(HandshakeKind::Resumed));
        assert_eq!(s.handshake_kind(), Some(HandshakeKind::Resumed));
        println!("CONTROL RESUMED {:?}", group.name());
        // Test each endpoint's exclusion of resumed handshakes independently
        // with the other endpoint retaining ordinary ticket/session policy.
        for (strict_client, strict_server) in [(true, true), (true, false), (false, true)] {
            let client = client_config(&fixture, group, TLS13_AES_256_GCM_SHA384, strict_client);
            let server = server_config(&fixture, group, TLS13_AES_256_GCM_SHA384, strict_server);
            for _ in 0..2 {
                let (mut c, mut s) = connections(client.clone(), server.clone(), "localhost");
                transfer(&mut c, &mut s).unwrap();
                assert_full(&c, &s, group);
                c.writer().write_all(b"request").unwrap();
                transfer(&mut c, &mut s).unwrap();
                let mut data = [0; 7];
                s.reader().read_exact(&mut data).unwrap();
                assert_eq!(&data, b"request");
                s.writer().write_all(b"response").unwrap();
                transfer(&mut c, &mut s).unwrap();
                let mut data = [0; 8];
                c.reader().read_exact(&mut data).unwrap();
                assert_eq!(&data, b"response");
            }
        }
    }
}

#[test]
fn strict_group_suite_and_authentication_refusals() {
    for &group in STRICT_GROUPS {
        let fixture = Fixture::new();
        let unrelated = Fixture::new();
        let strict_c = client_config(&fixture, group, TLS13_AES_256_GCM_SHA384, true);
        let strict_s = server_config(&fixture, group, TLS13_AES_256_GCM_SHA384, true);
        for (other, label) in [
            (SECP384R1, "classical-only"),
            (X25519MLKEM768, "hybrid-768-only"),
        ] {
            require_refusal(
                strict_c.clone(),
                server_config(&fixture, other, TLS13_AES_256_GCM_SHA384, true),
                "localhost", label, false,
            );
            require_refusal(
                client_config(&fixture, other, TLS13_AES_256_GCM_SHA384, true),
                strict_s.clone(),
                "localhost", label, false,
            );
        }
        require_refusal(
            strict_c.clone(),
            server_config(&fixture, group, TLS13_AES_128_GCM_SHA256, true),
            "localhost", "AES-128 suite-only server", false,
        );
        require_refusal(
            client_config(&fixture, group, TLS13_AES_128_GCM_SHA256, true),
            strict_s.clone(),
            "localhost", "AES-128 suite-only client", false,
        );
        require_refusal(
            client_config(&unrelated, group, TLS13_AES_256_GCM_SHA384, true),
            strict_s.clone(),
            "localhost", "untrusted certificate", true,
        );
        let stock = TlsConfig::builder()
            .ca_certificate_der(vec![fixture.cert.as_ref().to_vec()])
            .unwrap()
            .pqc_policy(eggfetch_core::tls::PqcPolicy::RequireHybrid)
            .build()
            .build_rustls_config()
            .unwrap();
        require_refusal(
            Arc::new(stock), strict_s.clone(), "localhost",
            "stock RequireHybrid (768) cannot negotiate 1024", false,
        );
        require_refusal(strict_c, strict_s, "wrong.invalid", "wrong certificate name", true);
    }
}

#[tokio::test]
async fn stock_eggfetch_custom_provider_negotiates_exact_group_over_https() {
    for &group in STRICT_GROUPS {
        let fixture = Fixture::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(server_config(
            &fixture, group, TLS13_AES_256_GCM_SHA384, true,
        ));
        let owner = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = acceptor.accept(socket).await.unwrap();
            let conn = stream.get_ref().1;
            assert_eq!(conn.protocol_version(), Some(ProtocolVersion::TLSv1_3));
            assert_eq!(conn.negotiated_key_exchange_group().unwrap().name(), group.name());
            assert_eq!(
                conn.negotiated_cipher_suite().unwrap().suite(),
                TLS13_AES_256_GCM_SHA384.suite()
            );
            assert!(matches!(
                conn.handshake_kind(),
                Some(HandshakeKind::Full | HandshakeKind::FullWithHelloRetryRequest)
            ));
            let mut request = Vec::new();
            let mut buf = [0_u8; 512];
            while !request.ends_with(b"\r\n\r\n") {
                let n = stream.read(&mut buf).await.unwrap();
                assert_ne!(n, 0);
                request.extend_from_slice(&buf[..n]);
                assert!(request.len() < 8192);
            }
            assert!(request.starts_with(b"GET /pqc1024 HTTP/1.1\r\n"));
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await.unwrap();
            stream.shutdown().await.unwrap();
            println!("EGGFETCH HTTPS {:?} TLS13_AES_256_GCM_SHA384", group.name());
        });
        let client = Client::builder()
            .tls_config(eggfetch_tls(&fixture, group, TLS13_AES_256_GCM_SHA384))
            .timeout(Timeout::from_secs(5))
            .follow_redirects(false)
            .build();
        tokio::time::timeout(Duration::from_secs(12), async {
            let mut response = client.get(&format!("https://{address}/pqc1024")).unwrap().send().await.unwrap();
            assert_eq!(response.status().as_u16(), 200);
            assert_eq!(&response.bytes().await.unwrap()[..], b"ok");
            owner.await.unwrap();
        }).await.unwrap();
    }
}
