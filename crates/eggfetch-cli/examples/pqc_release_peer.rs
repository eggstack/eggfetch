//! Disposable loopback peer for checking packaged clients, never a product server.
use std::{path::PathBuf, sync::Arc, time::Duration};

use rustls::crypto::aws_lc_rs::{default_provider, kx_group};
use rustls::{pki_types::PrivatePkcs8KeyDer, ServerConfig};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};
use tokio_rustls::TlsAcceptor;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let dir = PathBuf::from(
        args.next()
            .ok_or_else(|| anyhow::anyhow!("directory required"))?,
    );
    let mut provider = default_provider();
    provider.kx_groups = match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("mixed") => vec![kx_group::X25519MLKEM768, kx_group::X25519],
        Some("hybrid") => vec![kx_group::X25519MLKEM768],
        Some("classical") => vec![kx_group::X25519],
        _ => anyhow::bail!("peer mode required"),
    };
    let certificate = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    std::fs::write(dir.join("ca.pem"), certificate.cert.pem())?;
    let mut server = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.cert.der().clone()],
            PrivatePkcs8KeyDer::from(certificate.key_pair.serialize_der()).into(),
        )?;
    server.ignore_client_order = false;
    let acceptor = TlsAcceptor::from(Arc::new(server));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    std::fs::write(dir.join("port"), listener.local_addr()?.port().to_string())?;
    loop {
        let (socket, _) = listener.accept().await?;
        let Ok(Ok(mut tls)) = timeout(Duration::from_secs(5), acceptor.accept(socket)).await else {
            continue;
        };
        if let Some(group) = tls.get_ref().1.negotiated_key_exchange_group() {
            println!("group={:?}", group.name());
        }
        let mut request = [0_u8; 4096];
        if let Ok(Ok(1..)) = timeout(Duration::from_secs(5), tls.read(&mut request)).await {
            let _ = tls
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await;
            let _ = tls.shutdown().await;
        }
    }
}
