#![cfg(feature = "tls-aws-lc-pqc")]

use std::sync::Arc;

use eggfetch_core::{PqcPolicy, TlsConfig};
use rustls::pki_types::{PrivatePkcs8KeyDer, ServerName};
use rustls::{NamedGroup, ServerConfig};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

async fn negotiate(policy: PqcPolicy, classical_server: bool) -> Option<NamedGroup> {
    let certificate = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    if classical_server {
        provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519];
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

    let connector = TlsConfig::builder()
        .ca_certificate_der(vec![certificate.cert.der().to_vec()])
        .unwrap()
        .pqc_policy(policy)
        .build()
        .tls_connector()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(server));
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        acceptor.accept(stream).await
    });
    let client = connector.connect(
        ServerName::try_from("localhost").unwrap(),
        TcpStream::connect(address).await.unwrap(),
    ).await;
    let server = server.await.unwrap();
    match (client, server) {
        (Ok(client), Ok(server)) => {
            let group = client.get_ref().1.negotiated_key_exchange_group().unwrap().name();
            assert_eq!(group, server.get_ref().1.negotiated_key_exchange_group().unwrap().name());
            Some(group)
        }
        (Err(_), Err(_)) => None,
        _ => panic!("client and server disagree about handshake outcome"),
    }
}

#[tokio::test]
async fn negotiates_hybrid_and_refuses_classical_when_required() {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        assert_eq!(negotiate(PqcPolicy::PreferHybrid, false).await, Some(NamedGroup::X25519MLKEM768));
        assert_eq!(negotiate(PqcPolicy::RequireHybrid, false).await, Some(NamedGroup::X25519MLKEM768));
        assert_eq!(negotiate(PqcPolicy::PreferHybrid, true).await, Some(NamedGroup::X25519));
        assert_eq!(negotiate(PqcPolicy::RequireHybrid, true).await, None);
    }).await.unwrap();
}
