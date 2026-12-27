//! Private route identity and cached client acquisition.

#[cfg(feature = "advanced-routing")]
use std::sync::Arc;
#[cfg(all(
    feature = "proxy",
    any(feature = "transport-http1", feature = "transport-http2")
))]
use std::time::Duration;

#[cfg(any(feature = "advanced-routing", feature = "proxy"))]
use super::{ClientConfig, Error, Pool};
use super::{ClientInner, Result};
#[cfg(any(
    feature = "transport-http1",
    feature = "transport-http2",
    feature = "advanced-routing",
    feature = "proxy"
))]
use crate::transport::hyper_client::HyperClientPolicy;
#[cfg(any(
    feature = "transport-http1",
    feature = "transport-http2",
    feature = "advanced-routing"
))]
use crate::transport::lifecycle::LifecycleConfig;

/// Cache identity combines normalized origin, ordered target addresses, and SNI.
/// It excludes request-scoped state and is not rendered in diagnostics.
#[cfg(feature = "advanced-routing")]
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct ResolvedRouteKey {
    origin: String,
    addresses: Arc<[std::net::SocketAddr]>,
    sni_hostname: Option<String>,
}

#[cfg(feature = "advanced-routing")]
impl ResolvedRouteKey {
    /// Canonical constructor from a native origin.
    pub(crate) fn from_origin(
        origin: &crate::http_origin::HttpOrigin,
        target: &crate::transport_hints::ResolvedTarget,
        sni_hostname: Option<&str>,
    ) -> Self {
        Self {
            origin: origin.origin_string(),
            addresses: target.addresses_shared(),
            sni_hostname: sni_hostname.map(str::to_owned),
        }
    }

    /// High-level adapter from `url::Url`; reduces to the same canonical
    /// `scheme://host:port` representation as [`Self::from_origin`].
    ///
    /// Test-only: production high-level routes convert via
    /// `HttpOrigin::from_url` + `from_origin` so pool and route identity
    /// share one canonical constructor.
    #[cfg(all(feature = "high-level-url", any(test, feature = "test-util")))]
    #[allow(
        dead_code,
        reason = "the high-level adapter is retained as the test-util entry point for the canonical origin form; the current tree has no caller for it, so the allow keeps the retained constructor warning-free"
    )]
    pub(crate) fn new(
        origin_url: &url::Url,
        target: &crate::transport_hints::ResolvedTarget,
        sni_hostname: Option<&str>,
    ) -> Self {
        match crate::http_origin::HttpOrigin::from_url(origin_url) {
            Some(origin) => Self::from_origin(&origin, target, sni_hostname),
            None => Self {
                // Fall back to the legacy serialization for non-HTTP(S) or
                // hostless URLs; such routes fail closed before I/O.
                origin: origin_url.origin().ascii_serialization(),
                addresses: target.addresses_shared(),
                sni_hostname: sni_hostname.map(str::to_owned),
            },
        }
    }
}

/// How a direct Hyper client binds its logical destination.
///
/// The resolved-target route pins the physical addresses and may additionally
/// override the TLS identity; the SNI route leaves DNS and TCP to the URL
/// host and only overrides the TLS identity. Everything else — TLS
/// materialization, connect timeout, metrics, idle-pool policy, and lifecycle
/// policy — is identical for both.
#[cfg(feature = "advanced-routing")]
#[derive(Debug, Clone, Copy)]
enum DirectRouteBinding<'a> {
    /// Bind a caller-supplied resolved address snapshot, with an optional SNI
    /// override on top of it.
    Resolved {
        /// The pinned destination addresses.
        target: &'a crate::transport_hints::ResolvedTarget,
        /// The TLS identity override, when the route carries one.
        sni_hostname: Option<&'a str>,
    },
    /// Bind a logical SNI hostname; DNS and TCP still resolve the URL host.
    Sni {
        /// The TLS identity override.
        sni_hostname: &'a str,
    },
}

#[cfg(any(feature = "advanced-routing", feature = "proxy"))]
fn route_hyper_policy(
    config: &ClientConfig,
    pool: &Pool,
    enabler: crate::http_version::HttpVersionPolicyEnabler,
) -> HyperClientPolicy {
    HyperClientPolicy::new(
        config.retry_canceled_requests,
        pool.idle_timeout(),
        pool.max_idle_per_host(),
        enabler,
    )
}

/// Build a direct Hyper client for one cached route, without touching the
/// route cache.
///
/// CPU/local configuration only (connector + TLS policy + Hyper builder);
/// performs no network I/O, so callers may hold the route-cache mutex while
/// building, matching the documented route-cache locking contract.
/// Construction failures return before insert and never poison the cache.
#[cfg(feature = "advanced-routing")]
fn build_direct_client(
    config: &ClientConfig,
    direct_connector_config: Option<&crate::transport::direct_connector::DirectConnectorConfig>,
    transport_metrics: &Arc<crate::transport::metrics::TransportMetrics>,
    pool: &Pool,
    lifecycle: &Arc<LifecycleConfig>,
    binding: DirectRouteBinding<'_>,
) -> Result<crate::transport::TimeoutDirectClient> {
    let connect_timeout = config.timeout.as_ref().and_then(|t| t.connect);
    let enabler =
        crate::http_version::HttpVersionPolicyEnabler::from_policy(config.http_version_policy);
    #[cfg(feature = "tls-rustls")]
    let tls_connector = {
        let rustls_config = crate::tls::rustls_config_with_alpn(
            config.tls_config.as_ref(),
            enabler,
            "failed to build TLS config",
        )?;
        Some(tokio_rustls::TlsConnector::from(Arc::new(rustls_config)))
    };
    #[cfg(not(feature = "tls-rustls"))]
    let tls_connector = None;

    let base_config = direct_connector_config.cloned().unwrap_or(
        crate::transport::direct_connector::DirectConnectorConfig {
            local_address: None,
            socket_options: Vec::new(),
        },
    );
    let mut connector = crate::transport::direct_connector::DirectConnector::with_metrics(
        base_config,
        tls_connector,
        transport_metrics.clone(),
    );
    let sni_hostname = match binding {
        DirectRouteBinding::Resolved {
            target,
            sni_hostname,
        } => {
            connector = connector.with_resolved_target(target);
            sni_hostname
        }
        DirectRouteBinding::Sni { sni_hostname } => Some(sni_hostname),
    };
    if let Some(sni_hostname) = sni_hostname {
        connector = connector.with_sni(sni_hostname.to_owned());
    }
    let policy = route_hyper_policy(config, pool, enabler);
    Ok(policy.build(connector, connect_timeout, lifecycle))
}

impl ClientInner {
    /// Reuse a Hyper client for the normalized origin, ordered addresses, and SNI.
    /// Other direct routes do not share these entries.
    #[cfg(feature = "advanced-routing")]
    pub(crate) async fn resolved_client(
        &self,
        origin: &crate::http_origin::HttpOrigin,
        target: &crate::transport_hints::ResolvedTarget,
        sni_hostname: Option<&str>,
    ) -> Result<crate::transport::TimeoutDirectClient> {
        let key = ResolvedRouteKey::from_origin(origin, target, sni_hostname);
        let mut clients = self.resolved_clients.lock().await;
        clients.get_or_insert_with(&key, || {
            build_direct_client(
                &self.config,
                self.direct_connector_config.as_ref(),
                &self.transport_metrics,
                &self.pool,
                &self.lifecycle,
                DirectRouteBinding::Resolved {
                    target,
                    sni_hostname,
                },
            )
            .map(|client| (key.clone(), client))
        })
    }

    /// Get or create a cached hyper client with TLS SNI hostname override.
    ///
    /// The [`DirectConnector`](crate::transport::direct_connector::DirectConnector)
    /// resolves the URL host for DNS/TCP and uses `sni_hostname` for TLS.
    #[cfg(feature = "advanced-routing")]
    pub(crate) async fn sni_client(
        &self,
        sni_hostname: &str,
    ) -> Result<crate::transport::TimeoutDirectClient> {
        let mut clients = self.sni_clients.lock().await;
        clients.get_or_insert_with(sni_hostname, || {
            build_direct_client(
                &self.config,
                self.direct_connector_config.as_ref(),
                &self.transport_metrics,
                &self.pool,
                &self.lifecycle,
                DirectRouteBinding::Sni { sni_hostname },
            )
            .map(|client| (sni_hostname.to_owned(), client))
        })
    }

    /// Get or create a custom-dialer Hyper client with a fixed SNI override.
    #[cfg(feature = "advanced-routing")]
    pub(crate) async fn sni_custom_client(
        &self,
        sni_hostname: &str,
    ) -> Result<crate::transport::TimeoutCustomClient> {
        let mut clients = self.sni_custom_clients.lock().await;
        clients.get_or_insert_with(sni_hostname, || {
            let dialer = self
                .config
                .dialer
                .clone()
                .ok_or_else(|| Error::Unsupported("custom dialer is not configured".into()))?;
            let enabler = crate::http_version::HttpVersionPolicyEnabler::from_policy(
                self.config.http_version_policy,
            );
            #[cfg(feature = "tls-rustls")]
            let tls_config = crate::tls::rustls_config_for(self.config.tls_config.as_ref())
                .map_err(|error| Error::Tls(format!("failed to build TLS config: {error}")))?;
            #[cfg(not(feature = "tls-rustls"))]
            let tls_config = ();
            let connector = super::connectors::build_custom_connector(
                tls_config,
                dialer,
                enabler,
                Some(sni_hostname),
            )?;
            let policy = route_hyper_policy(&self.config, &self.pool, enabler);
            let client = policy.build(
                connector,
                self.config
                    .timeout
                    .as_ref()
                    .and_then(|timeout| timeout.connect),
                &self.lifecycle,
            );
            Ok((sni_hostname.to_owned(), client))
        })
    }
}

#[cfg(feature = "proxy")]
impl ClientInner {
    pub(crate) async fn socks_client(
        &self,
        proxy: &crate::proxy::ProxyConfig,
        target: Option<&crate::transport_hints::ResolvedTarget>,
    ) -> Result<crate::transport::TimeoutSocksClient> {
        let key = crate::transport::socks::SocksRouteKey::from_proxy(proxy, target)?;
        let mut clients = self.socks_clients.lock().await;
        clients.get_or_insert_with(&key, || {
            let enabler = crate::http_version::HttpVersionPolicyEnabler::from_policy(
                self.config.http_version_policy,
            );
            let context = if self.config.tls_config.is_some() {
                "failed to build SOCKS TLS config"
            } else {
                "failed to build default SOCKS TLS config"
            };
            let tls_config = crate::tls::rustls_config_with_alpn(
                self.config.tls_config.as_ref(),
                enabler,
                context,
            )?;
            let connector = crate::transport::socks::SocksConnector::new(
                proxy.clone(),
                Some(tokio_rustls::TlsConnector::from(Arc::new(tls_config))),
                None,
                target,
            );
            let policy = route_hyper_policy(&self.config, &self.pool, enabler);
            let client = policy.build(
                connector,
                self.config
                    .timeout
                    .as_ref()
                    .and_then(|timeout| timeout.connect),
                &self.lifecycle,
            );
            Ok((key.clone(), client))
        })
    }

    /// Get or create a Hyper client for one HTTP forward-proxy route.
    ///
    /// The client is scoped to the destination origin rather than sharing a
    /// pool across arbitrary origins. Hyper still owns keep-alive handling,
    /// framing, response bodies, and stale-idle recovery for each entry.
    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    pub(crate) async fn forward_client(
        &self,
        proxy: &crate::proxy::ProxyConfig,
        origin: &url::Url,
        connect_timeout: Option<Duration>,
    ) -> Result<crate::transport::TimeoutForwardClient> {
        let proxy_tls_timeout = connect_timeout;
        let key = crate::transport::proxy::ForwardRouteKey::new(
            proxy,
            origin,
            connect_timeout,
            proxy_tls_timeout,
        );
        let mut clients = self.forward_clients.lock().await;
        clients.get_or_insert_with(&key, || {
            let connector = crate::transport::proxy::ForwardProxyConnector::new(
                proxy.clone(),
                connect_timeout,
                proxy_tls_timeout,
                self.transport_metrics.clone(),
            );
            let policy = HyperClientPolicy::forward_route(
                self.config.retry_canceled_requests,
                self.pool.idle_timeout(),
                self.pool.max_idle_per_host(),
            );
            let client = policy.build(connector, connect_timeout, &self.lifecycle);
            Ok((key.clone(), client))
        })
    }

    /// Get or create a Hyper client for one compatible HTTPS CONNECT route.
    /// Multi-address target snapshots remain on the legacy path so their
    /// typed 502/504 fallback semantics are not weakened.
    #[cfg(any(feature = "transport-http1", feature = "transport-http2"))]
    pub(crate) async fn connect_client(
        &self,
        proxy: &crate::proxy::ProxyConfig,
        origin: &url::Url,
        transport_hints: &crate::transport_hints::TransportHints,
        target: Option<std::net::SocketAddr>,
        connect_timeout: Option<Duration>,
    ) -> Result<crate::transport::TimeoutConnectClient> {
        let key = crate::transport::connect::ConnectRouteKey::new(
            proxy,
            origin,
            target,
            self.config.tls_config.as_ref(),
            transport_hints.sni_hostname.as_deref(),
            self.config.http_version_policy,
            connect_timeout,
            connect_timeout,
        );
        let mut clients = self.connect_clients.lock().await;
        clients.get_or_insert_with(&key, || {
            let connector = crate::transport::connect::ConnectProxyConnector::new(
                origin.clone(),
                proxy.clone(),
                transport_hints,
                target,
                self.config.tls_config.clone(),
                connect_timeout,
                connect_timeout,
                connect_timeout,
                self.config.http_version_policy,
                self.transport_metrics.clone(),
            );
            let enabler = crate::http_version::HttpVersionPolicyEnabler::from_policy(
                self.config.http_version_policy,
            );
            let policy = route_hyper_policy(&self.config, &self.pool, enabler);
            let client = policy.build(connector, connect_timeout, &self.lifecycle);
            Ok((key.clone(), client))
        })
    }
}
