use std::convert::Infallible;
use std::sync::Arc;

use bytes::Bytes;
use eggfetch_core::{
    Client, DialError, DialErrorKind, DialFuture, DialStream, DialTarget, Dialer,
    ClientIdentity, NativeRequestOptions, TlsConfig, TrustStore,
};
use http_body::{Body, Frame};
use http_body_util::StreamBody;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone)]
struct LocalDialer {
    address: std::net::SocketAddr,
}

impl Dialer for LocalDialer {
    fn dial(&self, _target: DialTarget) -> DialFuture<'_> {
        let address = self.address;
        Box::pin(async move {
            TcpStream::connect(address)
                .await
                .map(|stream| Box::new(stream) as DialStream)
                .map_err(|error| {
                    DialError::with_source(
                        DialErrorKind::Connection,
                        "fixture connect failed",
                        error,
                    )
                })
        })
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let process_provider_before = rustls::crypto::CryptoProvider::get_default()
        .map(|provider| Arc::as_ptr(provider));
    let dir = std::path::PathBuf::from(std::env::args_os().nth(1).expect("fixture PKI directory"));
    let read = |name| std::fs::read(dir.join(name));
    let private_ca = CertificateDer::from(read("ca.der")?);
    let server_cert = CertificateDer::from(read("server.der")?);
    let server_key = read("server.key.der")?;
    let client_cert = CertificateDer::from(read("client.der")?);
    let client_key = read("client.key.der")?;
    let expected_client_cert = client_cert.clone();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());

    let mut client_roots = rustls::RootCertStore::empty();
    client_roots.add(private_ca.clone())?;
    let client_verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(client_roots),
        provider.clone(),
    )
    .build()?;
    let server_config = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(client_verifier)
        .with_single_cert(
            vec![server_cert],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(server_key)),
        )?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await?;
        let mut stream = acceptor.accept(socket).await?;
        let peer = stream.get_ref().1.peer_certificates().expect("verified mTLS peer");
        assert_eq!(peer, &[expected_client_cert]);
        let mut request = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let read = stream.read(&mut buffer).await?;
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if request.windows(5).any(|window| window == b"0\r\n\r\n") {
                break;
            }
        }
        assert!(request.windows(5).any(|window| window == b"hello"));
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTrailer: x-fixture\r\n\r\n5\r\nfirst\r\n6\r\nsecond\r\n0\r\nx-fixture: passed\r\n\r\n",
            )
            .await?;
        stream.flush().await?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    });

    let tls_config = TlsConfig::builder()
        .trust_store(TrustStore::Custom(vec![private_ca]))
        .client_identity(ClientIdentity::Pem {
            cert_chain: vec![client_cert],
            private_key_der: client_key,
            key_label: "PRIVATE KEY".to_owned(),
        })
        .crypto_provider(provider)
        .build();
    let client = Client::builder()
        .tls_config(tls_config)
        .dialer(LocalDialer { address })
        .build();

    let body = StreamBody::new(futures_util::stream::iter([Ok::<_, Infallible>(
        Frame::data(Bytes::from_static(b"hello")),
    )]));
    let request = http::Request::post("https://fixture.invalid/")
        .body(body)
        .expect("fixture request");
    let response = client
        .execute_http_body(request, NativeRequestOptions::default())
        .await?;
    let mut data = Vec::new();
    let mut trailer = None;
    let mut body = Box::pin(response.into_body());
    while let Some(frame) = futures_util::future::poll_fn(|cx| body.as_mut().poll_frame(cx)).await {
        let frame = frame?;
        match frame.into_data() {
            Ok(bytes) => data.extend_from_slice(&bytes),
            Err(frame) => trailer = frame.into_trailers().ok(),
        }
    }
    assert_eq!(data, b"firstsecond");
    assert_eq!(trailer.unwrap().get("x-fixture").unwrap(), "passed");
    assert_eq!(
        process_provider_before,
        rustls::crypto::CryptoProvider::get_default().map(Arc::as_ptr),
        "explicit provider use must not mutate the process-global default",
    );
    server.await??;
    println!("EggFetch verified a private ML-DSA-87 server and rustls verified the exact ML-DSA-87 client certificate");
    Ok(())
}
