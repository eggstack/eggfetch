//! SOCKS5 proxy handshake and tunnel establishment (RFC 1928; RFC 1929 auth).

use crate::error::{Error, Result};
use crate::proxy::{ProxyAuth, ProxyConfig};
use crate::timeout::TimeoutPhase;
use crate::transport_hints::ResolvedTarget;

/// Cache identity for one SOCKS route; credential-bearing fields are never formatted.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct SocksRouteKey {
    scheme: String,
    host: String,
    port: u16,
    auth: Option<(String, String)>,
    proxy_addresses: Option<Vec<std::net::SocketAddr>>,
    target_addresses: Option<Vec<std::net::SocketAddr>>,
}

impl SocksRouteKey {
    pub(crate) fn from_proxy(proxy: &ProxyConfig, target: Option<&ResolvedTarget>) -> Result<Self> {
        let auth = proxy.auth().map(|auth| match auth {
            ProxyAuth::Basic { username, password } => (username.clone(), password.clone()),
        });
        // Fail closed on missing host: defaulting to `""` would alias
        // distinct misconfigured proxies under one pool key.
        let host = proxy
            .host()
            .ok_or_else(|| Error::Connect("SOCKS proxy URI has no host".into()))?;
        Ok(Self {
            scheme: proxy.scheme().to_owned(),
            host: host.to_owned(),
            port: proxy.port()?,
            auth,
            proxy_addresses: proxy
                .resolved_addresses()
                .map(<[std::net::SocketAddr]>::to_vec),
            target_addresses: target.map(|target| target.addresses().to_vec()),
        })
    }
}

const SOCKS5_VERSION: u8 = 0x05;

const SOCKS5_METHOD_NO_AUTH: u8 = 0x00;

const SOCKS5_METHOD_USERNAME_PASSWORD: u8 = 0x02;

const SOCKS5_METHOD_NO_ACCEPTABLE: u8 = 0xFF;

const SOCKS5_SUBNEG_VERSION: u8 = 0x01;

const SOCKS5_CMD_CONNECT: u8 = 0x01;

const SOCKS5_ATYP_IPV4: u8 = 0x01;

const SOCKS5_ATYP_DOMAIN: u8 = 0x03;

const SOCKS5_ATYP_IPV6: u8 = 0x04;

const SOCKS5_REP_SUCCESS: u8 = 0x00;

const MAX_SOCKS5_DOMAIN_LEN: usize = 255;

const MAX_SOCKS5_CREDENTIAL_LEN: usize = 255;

enum TargetAttemptError {
    Retryable(Error),
    Terminal(Error),
}

impl TargetAttemptError {
    fn terminal(error: Error) -> Self {
        Self::Terminal(error)
    }

    fn into_error(self) -> Error {
        match self {
            Self::Retryable(error) | Self::Terminal(error) => error,
        }
    }
}

/// Establishes a SOCKS5 tunnel under the supplied deadline.
pub(crate) async fn socks5_handshake(
    proxy_config: &ProxyConfig,
    dest_host: &str,
    dest_port: u16,
    remote_dns: bool,
    remaining_total: Option<std::time::Duration>,
    pinned_targets: Option<&[std::net::SocketAddr]>,
) -> Result<tokio::net::TcpStream> {
    // Overflow expires the deadline; dropping it would make the handshake unbounded.
    let now = std::time::Instant::now();
    let deadline = remaining_total.map(|duration| now.checked_add(duration).unwrap_or(now));

    if let Some(targets) = pinned_targets {
        if targets.is_empty() {
            return Err(Error::Connect("empty SOCKS target set".into()));
        }
        let mut last_err = None;
        for (index, target) in targets.iter().copied().enumerate() {
            let mut stream = establish_socks_proxy_connection(proxy_config, deadline).await?;
            match send_connect_ip(&mut stream, target.ip(), target.port(), deadline).await {
                Ok(()) => return Ok(stream),
                Err(TargetAttemptError::Retryable(error)) if index + 1 < targets.len() => {
                    last_err = Some(error);
                }
                Err(error) => return Err(error.into_error()),
            }
        }
        return Err(last_err.unwrap_or_else(|| Error::Connect("empty SOCKS target set".into())));
    }

    // Retry destination-specific CONNECT failures on fresh proxy connections.
    // Proxy-leg failures stop the address sequence.
    if !remote_dns && dest_host.parse::<std::net::IpAddr>().is_err() {
        if let Ok(addrs) = resolve_dest_ips(dest_host, deadline).await {
            if addrs.len() > 1 {
                let mut last_err: Option<Error> = None;
                for (index, ip) in addrs.iter().copied().enumerate() {
                    match handshake_with_ip(proxy_config, ip, dest_port, deadline).await {
                        Ok(stream) => return Ok(stream),
                        Err(TargetAttemptError::Retryable(error)) if index + 1 < addrs.len() => {
                            last_err = Some(error);
                        }
                        Err(error) => return Err(error.into_error()),
                    }
                }
                return Err(last_err.unwrap_or_else(|| {
                    Error::Connect(format!(
                        "DNS resolution failed for SOCKS destination {dest_host}"
                    ))
                }));
            }
        }
    }

    let mut stream = establish_socks_proxy_connection(proxy_config, deadline).await?;

    send_connect(&mut stream, dest_host, dest_port, remote_dns, deadline).await?;

    Ok(stream)
}

async fn establish_socks_proxy_connection(
    proxy_config: &ProxyConfig,
    deadline: Option<std::time::Instant>,
) -> Result<tokio::net::TcpStream> {
    let proxy_host = proxy_config
        .host()
        .ok_or_else(|| Error::ProxyConnect("SOCKS proxy URI has no host".into()))?
        .to_owned();
    let proxy_port = proxy_config.port()?;

    let connect_future = async {
        let addresses: Vec<std::net::SocketAddr> =
            if let Some(addresses) = proxy_config.resolved_addresses() {
                addresses.to_vec()
            } else {
                tokio::net::lookup_host(format!("{proxy_host}:{proxy_port}"))
                    .await
                    .map_err(|e| {
                        Error::ProxyConnect(format!(
                            "DNS resolution failed for SOCKS5 proxy {proxy_host}:{proxy_port}: {e}"
                        ))
                    })?
                    .collect()
            };
        let mut last_error = None;
        let mut connected = None;
        for address in addresses {
            match tokio::net::TcpStream::connect(address).await {
                Ok(stream) => {
                    connected = Some(stream);
                    break;
                }
                Err(error) => last_error = Some(error),
            }
        }
        let stream = connected.ok_or_else(|| {
            Error::ProxyConnect(format!(
                "TCP connect to SOCKS5 proxy {proxy_host}:{proxy_port} failed: {}",
                last_error.map_or_else(
                    || "no addresses resolved".to_owned(),
                    |error| error.to_string()
                )
            ))
        })?;
        stream
            .set_nodelay(true)
            .map_err(|e| Error::ProxyConnect(format!("failed to set nodelay: {e}")))?;
        Ok::<_, Error>(stream)
    };

    let mut stream = match deadline {
        Some(deadline) => {
            let dur = deadline.saturating_duration_since(std::time::Instant::now());
            match tokio::time::timeout(dur, connect_future).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => return Err(e),
                Err(_) => {
                    return Err(Error::Timeout {
                        phase: TimeoutPhase::ProxyConnect,
                        elapsed: dur,
                    });
                }
            }
        }
        None => connect_future.await?,
    };

    let selected_method = negotiate_method(&mut stream, proxy_config.auth(), deadline).await?;

    if selected_method == SOCKS5_METHOD_USERNAME_PASSWORD {
        let auth = proxy_config.auth().ok_or_else(|| {
            Error::ProxyConnect(
                "SOCKS5 proxy selected username/password but no credentials were configured".into(),
            )
        })?;
        authenticate(&mut stream, auth, deadline).await?;
    }

    Ok(stream)
}

async fn handshake_with_ip(
    proxy_config: &ProxyConfig,
    dest_ip: std::net::IpAddr,
    dest_port: u16,
    deadline: Option<std::time::Instant>,
) -> std::result::Result<tokio::net::TcpStream, TargetAttemptError> {
    // Proxy-leg failures are not destination-specific and cannot be retried safely.
    let mut stream = establish_socks_proxy_connection(proxy_config, deadline)
        .await
        .map_err(TargetAttemptError::terminal)?;
    send_connect_ip(&mut stream, dest_ip, dest_port, deadline).await?;
    Ok(stream)
}

/// Stream returned by the SOCKS connector after tunnel establishment.
pub(crate) enum SocksStream {
    /// Plain HTTP tunnel.
    Tcp(tokio::net::TcpStream),
    /// Origin TLS over the SOCKS tunnel.
    Tls(Box<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>),
}

impl tokio::io::AsyncRead for SocksStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_read(cx, buf),
            Self::Tls(stream) => std::pin::Pin::new(stream).poll_read(cx, buf),
        }
    }
}

impl tokio::io::AsyncWrite for SocksStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match &mut *self {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_write(cx, bytes),
            Self::Tls(stream) => std::pin::Pin::new(stream).poll_write(cx, bytes),
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_flush(cx),
            Self::Tls(stream) => std::pin::Pin::new(stream).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_shutdown(cx),
            Self::Tls(stream) => std::pin::Pin::new(stream).poll_shutdown(cx),
        }
    }
}

impl hyper_util::client::legacy::connect::Connection for SocksStream {
    fn connected(&self) -> hyper_util::client::legacy::connect::Connected {
        let mut connected = hyper_util::client::legacy::connect::Connected::new();
        if let Self::Tls(tls) = self {
            if super::negotiated_http2(tls.get_ref().1.alpn_protocol()) {
                connected = connected.negotiated_h2();
            }
        }
        connected
    }
}

/// Hyper connector for SOCKS5 tunnels; request deadlines remain at dispatch.
#[derive(Clone)]
pub(crate) struct SocksConnector {
    proxy: ProxyConfig,
    tls: Option<std::sync::Arc<tokio_rustls::TlsConnector>>,
    timeout: Option<std::time::Duration>,
    target: Option<std::sync::Arc<[std::net::SocketAddr]>>,
}

impl SocksConnector {
    pub(crate) fn new(
        proxy: ProxyConfig,
        tls: Option<tokio_rustls::TlsConnector>,
        timeout: Option<std::time::Duration>,
        target: Option<&ResolvedTarget>,
    ) -> Self {
        Self {
            proxy,
            tls: tls.map(std::sync::Arc::new),
            timeout,
            target: target.map(|target| target.addresses().to_vec().into()),
        }
    }
}

impl tower_service::Service<http::Uri> for SocksConnector {
    type Response = hyper_util::rt::TokioIo<SocksStream>;
    type Error = Box<dyn std::error::Error + Send + Sync>;
    type Future = std::pin::Pin<
        Box<
            dyn std::future::Future<Output = std::result::Result<Self::Response, Self::Error>>
                + Send,
        >,
    >;

    fn poll_ready(
        &mut self,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::result::Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, dst: http::Uri) -> Self::Future {
        let proxy = self.proxy.clone();
        let tls = self.tls.clone();
        let timeout = self.timeout;
        let target = self.target.clone();
        Box::pin(async move {
            let host = dst.host().ok_or_else(|| -> Self::Error {
                Error::InvalidUrl("SOCKS destination has no host".into()).into()
            })?;
            let port = dst
                .port_u16()
                .or_else(|| (dst.scheme_str() == Some("https")).then_some(443))
                .unwrap_or(80);
            let stream = socks5_handshake(
                &proxy,
                host,
                port,
                proxy.socks_remote_dns(),
                timeout,
                target.as_deref(),
            )
            .await
            .map_err(|e| -> Self::Error { e.into() })?;
            if dst.scheme_str() != Some("https") {
                return Ok(hyper_util::rt::TokioIo::new(SocksStream::Tcp(stream)));
            }
            let connector = tls.ok_or_else(|| -> Self::Error {
                Error::Tls("SOCKS HTTPS requires a TLS connector".into()).into()
            })?;
            let name = crate::transport::direct_connector::tls_server_name(host).map_err(
                |e| -> Self::Error {
                    Error::Tls(format!("invalid SOCKS TLS server name '{host}': {e}")).into()
                },
            )?;
            let stream = connector
                .connect(name, stream)
                .await
                .map_err(|e| -> Self::Error {
                    Error::Tls(format!("TLS handshake through SOCKS tunnel failed: {e}")).into()
                })?;
            Ok(hyper_util::rt::TokioIo::new(SocksStream::Tls(Box::new(
                stream,
            ))))
        })
    }
}

async fn negotiate_method(
    stream: &mut tokio::net::TcpStream,
    auth: Option<&ProxyAuth>,
    deadline: Option<std::time::Instant>,
) -> Result<u8> {
    // Offer only no-auth or RFC 1929, as selected by configured credentials.
    let expected_method = if auth.is_some() {
        SOCKS5_METHOD_USERNAME_PASSWORD
    } else {
        SOCKS5_METHOD_NO_AUTH
    };
    let methods = vec![expected_method];

    let mut greeting = Vec::with_capacity(2 + methods.len());
    greeting.push(SOCKS5_VERSION);
    greeting.push(
        u8::try_from(methods.len())
            .map_err(|_| Error::ProxyConnect("too many SOCKS5 methods".into()))?,
    );
    greeting.extend_from_slice(&methods);

    write_all_timeout(stream, &greeting, deadline, "SOCKS5 greeting").await?;

    let mut response = [0u8; 2];
    read_exact_timeout(stream, &mut response, deadline, "SOCKS5 method response").await?;

    if response[0] != SOCKS5_VERSION {
        return Err(Error::ProxyConnect(format!(
            "SOCKS5 proxy returned invalid version: {}",
            response[0]
        )));
    }

    match response[1] {
        SOCKS5_METHOD_NO_ACCEPTABLE => Err(Error::ProxyConnect(
            "SOCKS5 proxy rejected all authentication methods".into(),
        )),
        selected if selected == expected_method => Ok(selected),
        other => Err(Error::ProxyConnect(format!(
            "SOCKS5 proxy selected method {other}, but the client offered {expected_method}"
        ))),
    }
}

async fn authenticate(
    stream: &mut tokio::net::TcpStream,
    auth: &ProxyAuth,
    deadline: Option<std::time::Instant>,
) -> Result<()> {
    let (username, password) = match auth {
        ProxyAuth::Basic { username, password } => (username.as_bytes(), password.as_bytes()),
    };

    if username.len() > MAX_SOCKS5_CREDENTIAL_LEN {
        return Err(Error::ProxyConnect(format!(
            "SOCKS5 username exceeds maximum length of {MAX_SOCKS5_CREDENTIAL_LEN}"
        )));
    }
    if password.len() > MAX_SOCKS5_CREDENTIAL_LEN {
        return Err(Error::ProxyConnect(format!(
            "SOCKS5 password exceeds maximum length of {MAX_SOCKS5_CREDENTIAL_LEN}"
        )));
    }

    let mut auth_request = Vec::with_capacity(3 + username.len() + password.len());
    auth_request.push(SOCKS5_SUBNEG_VERSION);
    auth_request.push(
        u8::try_from(username.len())
            .map_err(|_| Error::ProxyConnect("SOCKS5 username too long".into()))?,
    );
    auth_request.extend_from_slice(username);
    auth_request.push(
        u8::try_from(password.len())
            .map_err(|_| Error::ProxyConnect("SOCKS5 password too long".into()))?,
    );
    auth_request.extend_from_slice(password);

    write_all_timeout(stream, &auth_request, deadline, "SOCKS5 auth request").await?;

    let mut auth_response = [0u8; 2];
    read_exact_timeout(stream, &mut auth_response, deadline, "SOCKS5 auth response").await?;

    if auth_response[0] != SOCKS5_SUBNEG_VERSION {
        return Err(Error::ProxyConnect(format!(
            "SOCKS5 auth returned invalid subnegotiation version: {}",
            auth_response[0]
        )));
    }

    if auth_response[1] != 0x00 {
        return Err(Error::ProxyConnect(
            "SOCKS5 proxy rejected authentication credentials".into(),
        ));
    }

    Ok(())
}

async fn send_connect(
    stream: &mut tokio::net::TcpStream,
    dest_host: &str,
    dest_port: u16,
    remote_dns: bool,
    deadline: Option<std::time::Instant>,
) -> Result<()> {
    let mut request = Vec::with_capacity(64);
    request.push(SOCKS5_VERSION);
    request.push(SOCKS5_CMD_CONNECT);
    request.push(0x00); // reserved

    if let Ok(ip) = dest_host.parse::<std::net::IpAddr>() {
        match ip {
            std::net::IpAddr::V4(ip) => {
                request.push(SOCKS5_ATYP_IPV4);
                request.extend_from_slice(&ip.octets());
            }
            std::net::IpAddr::V6(ip) => {
                request.push(SOCKS5_ATYP_IPV6);
                request.extend_from_slice(&ip.octets());
            }
        }
    } else if remote_dns {
        let host_bytes = dest_host.as_bytes();
        if host_bytes.len() > MAX_SOCKS5_DOMAIN_LEN {
            return Err(Error::ProxyConnect(format!(
                "SOCKS5 destination domain exceeds maximum length of {MAX_SOCKS5_DOMAIN_LEN}"
            )));
        }
        request.push(SOCKS5_ATYP_DOMAIN);
        request.push(
            u8::try_from(host_bytes.len())
                .map_err(|_| Error::ProxyConnect("SOCKS5 domain name too long".into()))?,
        );
        request.extend_from_slice(host_bytes);
    } else {
        match resolve_dest_ip(dest_host, deadline).await? {
            std::net::IpAddr::V4(ip) => {
                request.push(SOCKS5_ATYP_IPV4);
                request.extend_from_slice(&ip.octets());
            }
            std::net::IpAddr::V6(ip) => {
                request.push(SOCKS5_ATYP_IPV6);
                request.extend_from_slice(&ip.octets());
            }
        }
    }

    request.extend_from_slice(&dest_port.to_be_bytes());

    write_all_timeout(stream, &request, deadline, "SOCKS5 CONNECT").await?;

    parse_connect_reply(stream, deadline).await
}

async fn send_connect_ip(
    stream: &mut tokio::net::TcpStream,
    dest_ip: std::net::IpAddr,
    dest_port: u16,
    deadline: Option<std::time::Instant>,
) -> std::result::Result<(), TargetAttemptError> {
    let mut request = Vec::with_capacity(64);
    request.push(SOCKS5_VERSION);
    request.push(SOCKS5_CMD_CONNECT);
    request.push(0x00); // reserved
    match dest_ip {
        std::net::IpAddr::V4(ip) => {
            request.push(SOCKS5_ATYP_IPV4);
            request.extend_from_slice(&ip.octets());
        }
        std::net::IpAddr::V6(ip) => {
            request.push(SOCKS5_ATYP_IPV6);
            request.extend_from_slice(&ip.octets());
        }
    }
    request.extend_from_slice(&dest_port.to_be_bytes());

    write_all_timeout(stream, &request, deadline, "SOCKS5 CONNECT")
        .await
        .map_err(TargetAttemptError::terminal)?;

    parse_connect_reply_for_target(stream, deadline).await
}

async fn resolve_dest_ips(
    host: &str,
    deadline: Option<std::time::Instant>,
) -> Result<Vec<std::net::IpAddr>> {
    use tokio::net::lookup_host;

    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        return Ok(vec![std::net::IpAddr::V4(ip)]);
    }
    if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        return Ok(vec![std::net::IpAddr::V6(ip)]);
    }

    let lookup = lookup_host(format!("{host}:0"));
    let result = match deadline {
        Some(deadline) => {
            let dur = deadline.saturating_duration_since(std::time::Instant::now());
            tokio::time::timeout(dur, lookup)
                .await
                .map_err(|_| Error::Timeout {
                    phase: TimeoutPhase::ProxyConnect,
                    elapsed: dur,
                })?
        }
        None => lookup.await,
    };
    // Preserve the resolver error instead of collapsing it to an empty list.
    let addrs: Vec<std::net::IpAddr> = result
        .map(|addrs| addrs.map(|a| a.ip()).collect())
        .map_err(|e| {
            Error::Connect(format!(
                "DNS resolution failed for SOCKS destination {host}: {e}"
            ))
        })?;

    if addrs.is_empty() {
        // Never redirect an unresolved destination to loopback.
        return Err(Error::Connect(format!(
            "DNS resolution failed for SOCKS destination {host}"
        )));
    }
    Ok(addrs)
}

async fn resolve_dest_ip(
    host: &str,
    deadline: Option<std::time::Instant>,
) -> Result<std::net::IpAddr> {
    let addrs = resolve_dest_ips(host, deadline).await?;
    addrs.into_iter().next().ok_or_else(|| {
        Error::Connect(format!(
            "DNS resolution failed for SOCKS destination {host}"
        ))
    })
}

async fn parse_connect_reply(
    stream: &mut tokio::net::TcpStream,
    deadline: Option<std::time::Instant>,
) -> Result<()> {
    parse_connect_reply_for_target(stream, deadline)
        .await
        .map_err(TargetAttemptError::into_error)
}

/// Parses a CONNECT reply while preserving destination-specific failures.
async fn parse_connect_reply_for_target(
    stream: &mut tokio::net::TcpStream,
    deadline: Option<std::time::Instant>,
) -> std::result::Result<(), TargetAttemptError> {
    // Read: version(1) + rep(1) + rsv(1) + atyp(1)
    let mut header = [0u8; 4];
    read_exact_timeout(stream, &mut header, deadline, "SOCKS5 CONNECT reply")
        .await
        .map_err(TargetAttemptError::terminal)?;

    if header[0] != SOCKS5_VERSION {
        return Err(TargetAttemptError::Terminal(Error::ProxyConnect(format!(
            "SOCKS5 reply has invalid version: {}",
            header[0]
        ))));
    }

    if header[1] != SOCKS5_REP_SUCCESS {
        let (retryable, msg) = match header[1] {
            0x01 => (false, "general SOCKS server failure"),
            0x02 => (false, "connection not allowed by ruleset"),
            0x03 => (true, "network unreachable"),
            0x04 => (true, "host unreachable"),
            0x05 => (true, "connection refused"),
            0x06 => (false, "TTL expired"),
            0x07 => (false, "command not supported"),
            0x08 => (false, "address type not supported"),
            code => {
                return Err(TargetAttemptError::Terminal(Error::ProxyConnect(format!(
                    "SOCKS5 CONNECT failed with unknown reply code: {code}"
                ))));
            }
        };
        let error = Error::ProxyConnect(format!("SOCKS5 CONNECT failed: {msg}"));
        return Err(if retryable {
            TargetAttemptError::Retryable(error)
        } else {
            TargetAttemptError::Terminal(error)
        });
    }

    // Read the bound address (variable length based on address type).
    match header[3] {
        SOCKS5_ATYP_IPV4 => {
            let mut addr = [0u8; 4 + 2]; // IPv4 + port
            read_exact_timeout(stream, &mut addr, deadline, "SOCKS5 bound IPv4 address")
                .await
                .map_err(TargetAttemptError::terminal)?;
        }
        SOCKS5_ATYP_IPV6 => {
            let mut addr = [0u8; 16 + 2]; // IPv6 + port
            read_exact_timeout(stream, &mut addr, deadline, "SOCKS5 bound IPv6 address")
                .await
                .map_err(TargetAttemptError::terminal)?;
        }
        SOCKS5_ATYP_DOMAIN => {
            let mut domain_len = [0u8; 1];
            read_exact_timeout(
                stream,
                &mut domain_len,
                deadline,
                "SOCKS5 bound domain length",
            )
            .await
            .map_err(TargetAttemptError::terminal)?;
            let len = domain_len[0] as usize;
            let mut domain_and_port = vec![0u8; len + 2]; // domain + port
            read_exact_timeout(
                stream,
                &mut domain_and_port,
                deadline,
                "SOCKS5 bound domain address",
            )
            .await
            .map_err(TargetAttemptError::terminal)?;
        }
        other => {
            return Err(TargetAttemptError::Terminal(Error::MalformedProxyResponse(
                format!("SOCKS5 reply has unknown address type: {other}"),
            )));
        }
    }

    Ok(())
}

/// Writes all bytes, classifying timeout as proxy connection setup.
async fn write_all_timeout(
    stream: &mut tokio::net::TcpStream,
    data: &[u8],
    deadline: Option<std::time::Instant>,
    phase: &str,
) -> Result<()> {
    let write_result: std::result::Result<(), std::io::Error> = match deadline {
        Some(deadline) => {
            let dur = deadline.saturating_duration_since(std::time::Instant::now());
            let fut = tokio::io::AsyncWriteExt::write_all(stream, data);
            match tokio::time::timeout(dur, fut).await {
                Ok(r) => r,
                Err(_) => {
                    return Err(Error::Timeout {
                        phase: TimeoutPhase::ProxyConnect,
                        elapsed: dur,
                    });
                }
            }
        }
        None => tokio::io::AsyncWriteExt::write_all(stream, data).await,
    };

    write_result.map_err(|e| Error::ProxyConnect(format!("{phase} write failed: {e}")))
}

/// Reads exact bytes, classifying timeout as proxy connection setup.
async fn read_exact_timeout(
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    deadline: Option<std::time::Instant>,
    phase: &str,
) -> Result<()> {
    let read_result: std::result::Result<usize, std::io::Error> = match deadline {
        Some(deadline) => {
            let dur = deadline.saturating_duration_since(std::time::Instant::now());
            let fut = tokio::io::AsyncReadExt::read_exact(stream, buf);
            match tokio::time::timeout(dur, fut).await {
                Ok(r) => r,
                Err(_) => {
                    return Err(Error::Timeout {
                        phase: TimeoutPhase::ProxyConnect,
                        elapsed: dur,
                    });
                }
            }
        }
        None => tokio::io::AsyncReadExt::read_exact(stream, buf).await,
    };

    read_result.map(|_| ()).map_err(|e| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => {
            Error::MalformedProxyResponse(format!("{phase}: connection closed prematurely"))
        }
        _ => Error::ProxyConnect(format!("{phase} read failed: {e}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socks5_method_constants() {
        assert_eq!(SOCKS5_VERSION, 0x05);
        assert_eq!(SOCKS5_METHOD_NO_AUTH, 0x00);
        assert_eq!(SOCKS5_METHOD_USERNAME_PASSWORD, 0x02);
        assert_eq!(SOCKS5_METHOD_NO_ACCEPTABLE, 0xFF);
    }

    #[test]
    fn socks5_reply_constants() {
        assert_eq!(SOCKS5_REP_SUCCESS, 0x00);
        assert_eq!(SOCKS5_ATYP_IPV4, 0x01);
        assert_eq!(SOCKS5_ATYP_DOMAIN, 0x03);
        assert_eq!(SOCKS5_ATYP_IPV6, 0x04);
    }

    #[test]
    fn max_domain_len() {
        assert_eq!(MAX_SOCKS5_DOMAIN_LEN, 255);
    }

    #[test]
    fn socks_route_key_compatibility_matrix() {
        use crate::proxy::Proxy;
        use crate::transport_hints::ResolvedTarget;
        // Route keys contain credentials and are compared without formatting.
        let base = Proxy::all("socks5://proxy.example:1080").unwrap();
        let key_a = SocksRouteKey::from_proxy(&base.config(), None).unwrap();
        let key_b = SocksRouteKey::from_proxy(&base.config(), None).unwrap();
        assert!(key_a == key_b, "same SOCKS policy must reuse");

        // Table-driven connection-affecting mutations: each must fragment.
        let cases: Vec<(&str, Proxy)> = vec![
            (
                "auth change must fragment identity",
                Proxy::all("socks5://user:pass@proxy.example:1080").unwrap(),
            ),
            (
                "endpoint change must fragment identity",
                Proxy::all("socks5://other.example:1080").unwrap(),
            ),
            (
                "scheme change must fragment identity",
                Proxy::all("socks5h://proxy.example:1080").unwrap(),
            ),
            (
                "port change must fragment identity",
                Proxy::all("socks5://proxy.example:1081").unwrap(),
            ),
            (
                "pinned proxy peer must fragment identity",
                Proxy::all("socks5://proxy.example:1080")
                    .unwrap()
                    .resolved_addresses(["127.0.0.1:1080".parse().unwrap()])
                    .unwrap(),
            ),
        ];
        for (message, proxy) in cases {
            assert!(
                key_a != SocksRouteKey::from_proxy(&proxy.config(), None).unwrap(),
                "{message}"
            );
        }

        // Pinned ultimate target fragments identity; unpinned reuses.
        let target_a =
            ResolvedTarget::new(["127.0.0.1:80".parse::<std::net::SocketAddr>().unwrap()]).unwrap();
        let target_b =
            ResolvedTarget::new(["127.0.0.1:81".parse::<std::net::SocketAddr>().unwrap()]).unwrap();
        assert!(
            SocksRouteKey::from_proxy(&base.config(), Some(&target_a)).unwrap()
                != SocksRouteKey::from_proxy(&base.config(), Some(&target_b)).unwrap(),
            "pinned SOCKS target change must fragment identity"
        );
        assert!(
            SocksRouteKey::from_proxy(&base.config(), None).unwrap()
                != SocksRouteKey::from_proxy(&base.config(), Some(&target_a)).unwrap(),
            "adding a pinned SOCKS target must fragment identity"
        );

        let key_c = SocksRouteKey::from_proxy(&base.config(), None).unwrap();
        assert!(key_a == key_c, "request-only mutations must not fragment");
    }
}
