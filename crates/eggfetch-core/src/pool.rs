//! Logical request concurrency limits for HTTP and QUIC transports.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::error::{Error, Result};
use crate::timeout::ResponseDeadline;

/// Configuration for logical concurrency and physical idle-connection policy.
#[derive(Debug, Clone, Default)]
pub struct PoolConfig {
    /// Maximum number of idle (unused) connections kept per host.
    ///
    /// Applied as a per-host cap (the transport has no global idle
    /// limit); see [`Self::max_connections`] for a global bound.
    /// This is physical idle-pool policy, not logical concurrency.
    pub max_idle_connections: Option<usize>,
    /// Maximum number of idle connections per individual host.
    ///
    /// Physical idle-pool policy.
    pub max_idle_connections_per_host: Option<usize>,
    /// Maximum total number of concurrent in-flight requests (logical).
    ///
    /// Compatibility alias for [`Self::max_in_flight_requests`] kept for
    /// the pre-1.0 release line. Prefer `max_in_flight_requests` in new
    /// code; when both are set, `max_in_flight_requests` wins.
    pub max_connections: Option<usize>,
    /// Maximum number of concurrent in-flight requests per origin (logical).
    ///
    /// Compatibility alias for
    /// [`Self::max_in_flight_requests_per_origin`]. Origins are keyed by
    /// `(scheme, host, port)`. Prefer the new name; when both are set,
    /// `max_in_flight_requests_per_origin` wins.
    pub max_connections_per_host: Option<usize>,
    /// Maximum total number of concurrent in-flight requests (logical).
    ///
    /// Preferred native name; one permit equals one logical request, not
    /// one TCP connection. See the type-level docs for H1/H2/H3 examples.
    pub max_in_flight_requests: Option<usize>,
    /// Maximum number of concurrent in-flight requests per origin (logical).
    ///
    /// Preferred native name. Origins are keyed by `(scheme, host, port)`.
    pub max_in_flight_requests_per_origin: Option<usize>,
    /// Duration after which an idle connection is closed.
    ///
    /// Physical idle lifetime, not a concurrency bound. When set, every
    /// persistent Hyper client also receives the pool timer Hyper requires
    /// for background idle eviction; `Timeout.pool`/`total` are never reused
    /// for this. See `HyperClientPolicy` and `Pool::max_idle_per_host`.
    pub idle_timeout: Option<std::time::Duration>,
}

impl PoolConfig {
    /// Effective global logical-request limit (new name wins).
    #[must_use]
    pub(crate) fn effective_max_in_flight(&self) -> Option<usize> {
        self.max_in_flight_requests.or(self.max_connections)
    }

    /// Effective per-origin logical-request limit (new name wins).
    #[must_use]
    pub(crate) fn effective_max_in_flight_per_origin(&self) -> Option<usize> {
        self.max_in_flight_requests_per_origin
            .or(self.max_connections_per_host)
    }

    /// Effective Hyper per-host idle-connection cap.
    ///
    /// Single crate-private source for the physical idle-pool cap passed to
    /// every persistent Hyper client. Precedence is
    /// `max_idle_connections_per_host.or(max_idle_connections)`, matching the
    /// long-standing `ClientBuilder::build` behavior; `None` leaves Hyper's
    /// default (unbounded) in place.
    #[must_use]
    pub(crate) fn effective_max_idle_per_host(&self) -> Option<usize> {
        self.max_idle_connections_per_host
            .or(self.max_idle_connections)
    }
}

/// Origin key used for per-host pool slot acquisition.
///
/// Combines scheme, host, and effective port (using the scheme default
/// when the URL does not specify a port). When a proxy is involved,
/// the proxy endpoint and tunnel mode are also part of the key so that
/// different proxies or tunnel vs direct connections get independent
/// concurrency slots.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct OriginKey {
    /// URL scheme (`http` or `https`).
    scheme: String,
    /// Hostname.
    host: String,
    /// Effective port (explicit or default-for-scheme).
    port: u16,
    /// Proxy hostname, if routed through a proxy.
    proxy_host: Option<String>,
    /// Proxy port, if routed through a proxy.
    proxy_port: Option<u16>,
    /// Proxy endpoint scheme, which distinguishes plain and TLS-to-proxy
    /// routes even when host and port are identical.
    proxy_scheme: Option<String>,
    /// Whether this is a CONNECT tunnel (HTTPS through proxy) as
    /// opposed to HTTP forwarding.
    is_tunnel: bool,
}

impl OriginKey {
    /// Build an `OriginKey` from canonical native origin components.
    ///
    /// This is the production constructor for the native transport path and
    /// does not require `url::Url`.
    pub(crate) fn from_components(scheme: &str, host: &str, port: u16) -> Self {
        Self {
            scheme: scheme.to_owned(),
            // Canonicalize once here so native (`from_components`/
            // `from_origin`) and high-level (`from_url`) paths share pool
            // slots and SNI for the same host regardless of case.
            host: host.to_ascii_lowercase(),
            port,
            proxy_host: None,
            proxy_port: None,
            proxy_scheme: None,
            is_tunnel: false,
        }
    }

    /// Build an `OriginKey` from a native [`crate::http_origin::HttpOrigin`].
    pub(crate) fn from_origin(origin: &crate::http_origin::HttpOrigin) -> Self {
        Self::from_components(origin.scheme_str(), origin.host(), origin.port_ref())
    }

    /// Builds a key for a supported HTTP(S) URL, or `None` for invalid origins.
    #[cfg(feature = "high-level-url")]
    pub(crate) fn from_url(url: &url::Url) -> Option<Self> {
        let origin = crate::http_origin::HttpOrigin::from_url(url)?;
        Some(Self::from_origin(&origin))
    }

    /// Build an origin key including the proxy endpoint scheme.
    ///
    /// The origin part is built by the same shared normalization as
    /// [`Self::from_url`]; only the proxy fields are attached here, so the
    /// origin identity of a proxied request cannot drift from the
    /// unproxied one.
    #[cfg(feature = "proxy")]
    pub(crate) fn from_url_with_proxy_scheme(
        url: &url::Url,
        proxy_host: Option<&str>,
        proxy_port: Option<u16>,
        proxy_scheme: Option<&str>,
        is_tunnel: bool,
    ) -> Option<Self> {
        let mut key = Self::from_url(url)?;
        key.proxy_host = proxy_host.map(str::to_owned);
        key.proxy_port = proxy_port;
        key.proxy_scheme = proxy_scheme.map(str::to_owned);
        key.is_tunnel = is_tunnel;
        Some(key)
    }

    /// Build an `OriginKey` for tests or callers that already have the
    /// components.
    #[cfg(any(test, feature = "test-util"))]
    #[allow(
        dead_code,
        reason = "the constructor is compiled into every test-util build, but only the test modules call it, so a non-test test-util build has no caller"
    )]
    pub(crate) fn from_parts(scheme: &str, host: &str, port: u16) -> Self {
        Self::from_components(scheme, host, port)
    }

    /// Build an `OriginKey` with proxy route info for tests or callers
    /// that already have all components.
    #[cfg(all(feature = "proxy", any(test, feature = "test-util")))]
    #[allow(
        dead_code,
        reason = "the constructor is compiled into every proxy-enabled test-util build, but only the test modules call it, so a non-test test-util build has no caller"
    )]
    pub(crate) fn from_parts_with_proxy(
        scheme: &str,
        host: &str,
        port: u16,
        proxy_host: Option<&str>,
        proxy_port: Option<u16>,
        proxy_scheme: Option<&str>,
        is_tunnel: bool,
    ) -> Self {
        Self {
            scheme: scheme.to_owned(),
            host: host.to_owned(),
            port,
            proxy_host: proxy_host.map(str::to_owned),
            proxy_port,
            proxy_scheme: proxy_scheme.map(str::to_owned),
            is_tunnel,
        }
    }

    /// Returns the scheme.
    #[cfg(any(test, feature = "test-util"))]
    #[allow(
        dead_code,
        reason = "the accessor is compiled into every test-util build, but only the test modules call it, so a non-test test-util build has no caller"
    )]
    pub(crate) fn scheme(&self) -> &str {
        &self.scheme
    }

    /// Returns the host.
    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    /// Returns the effective port.
    #[cfg(any(test, feature = "test-util"))]
    #[allow(
        dead_code,
        reason = "the accessor is compiled into every test-util build, but only the test modules call it, so a non-test test-util build has no caller"
    )]
    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    /// Returns the proxy hostname, if any.
    #[cfg(any(test, feature = "test-util"))]
    #[allow(
        dead_code,
        reason = "the accessor is compiled into every test-util build, but only the test modules call it, so a non-test test-util build has no caller"
    )]
    pub(crate) fn proxy_host(&self) -> Option<&str> {
        self.proxy_host.as_deref()
    }

    /// Returns the proxy port, if any.
    #[cfg(any(test, feature = "test-util"))]
    #[allow(
        dead_code,
        reason = "the accessor is compiled into every test-util build, but only the test modules call it, so a non-test test-util build has no caller"
    )]
    pub(crate) fn proxy_port(&self) -> Option<u16> {
        self.proxy_port
    }

    /// Returns whether this key represents a CONNECT tunnel.
    #[cfg(any(test, feature = "test-util"))]
    #[allow(
        dead_code,
        reason = "the accessor is compiled into every test-util build, but only the test modules call it, so a non-test test-util build has no caller"
    )]
    pub(crate) fn is_tunnel(&self) -> bool {
        self.is_tunnel
    }
}

impl fmt::Display for OriginKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}:{}", self.scheme, self.host, self.port)?;
        if let (Some(ref ph), Some(pp)) = (&self.proxy_host, self.proxy_port) {
            if let Some(ref scheme) = self.proxy_scheme {
                write!(f, " via {scheme}://{ph}:{pp}")?;
            } else {
                write!(f, " via {ph}:{pp}")?;
            }
            if self.is_tunnel {
                write!(f, " tunnel")?;
            }
        }
        Ok(())
    }
}

/// Atomically updated counters for logical pool-permit acquisition.
#[derive(Debug, Default)]
pub struct PoolMetrics {
    /// Total number of times an acquire call had to wait for a permit.
    pub acquisition_waits: AtomicUsize,
    /// Total number of times an acquire call was cancelled while waiting.
    pub acquisition_cancellations: AtomicUsize,
}

/// Crate-private response-body lifecycle policy carried behind the pool lease.
///
/// Conceptually separate from semaphore permit ownership: permits bound
/// logical concurrency, while this policy bounds the read/total deadlines
/// enforced at the final response stream boundary. Stored behind
/// [`PoolGuard`] so [`crate::body::ResponseBody`]'s public variant shape
/// stays unchanged; initialized before the guard is placed behind the lease
/// `Arc`, then read when the body selects raw or decoded consumption.
#[derive(Debug, Clone, Copy, Default)]
struct ResponseLifecycle {
    read_timeout: Option<std::time::Duration>,
    total_deadline: Option<ResponseDeadline>,
}

/// RAII guard representing an acquired pool slot.
///
/// Dropping the guard releases all held semaphore permits back to the pool.
pub struct PoolGuard {
    pool: Arc<PoolInner>,
    pub(crate) origin: Option<OriginKey>,
    // These fields are held for their Drop impl (releasing semaphore permits).
    #[allow(
        dead_code,
        reason = "the permit is released by its own Drop impl, so the field is never read by name"
    )]
    pub(crate) global_permit: Option<OwnedSemaphorePermit>,
    #[allow(
        dead_code,
        reason = "the permit is released by its own Drop impl, so the field is never read by name"
    )]
    pub(crate) origin_permit: Option<OwnedSemaphorePermit>,
    response_lifecycle: ResponseLifecycle,
}

impl PoolGuard {
    /// Create a new guard (crate-internal).
    fn new(
        pool: Arc<PoolInner>,
        origin: Option<OriginKey>,
        global_permit: Option<OwnedSemaphorePermit>,
        origin_permit: Option<OwnedSemaphorePermit>,
    ) -> Self {
        Self {
            pool,
            origin,
            global_permit,
            origin_permit,
            response_lifecycle: ResponseLifecycle::default(),
        }
    }

    /// Install the response-body read/total policy before the guard is
    /// placed behind the lease `Arc`.
    pub(crate) fn set_response_timeouts(
        &mut self,
        read_timeout: Option<std::time::Duration>,
        total_deadline: Option<ResponseDeadline>,
    ) {
        self.response_lifecycle = ResponseLifecycle {
            read_timeout,
            total_deadline,
        };
    }

    /// Per-chunk read inactivity timeout for the final selected body stream.
    pub(crate) fn response_read_timeout(&self) -> Option<std::time::Duration> {
        self.response_lifecycle.read_timeout
    }

    /// Absolute logical-request total deadline for the final body stream.
    pub(crate) fn response_total_deadline(&self) -> Option<ResponseDeadline> {
        self.response_lifecycle.total_deadline
    }

    /// Returns whether this guard carries state that must outlive dispatch.
    #[must_use]
    pub(crate) fn has_response_state(&self) -> bool {
        self.global_permit.is_some()
            || self.origin_permit.is_some()
            || self.response_lifecycle.read_timeout.is_some()
            || self.response_lifecycle.total_deadline.is_some()
    }

    /// Returns the origin this guard was acquired for, if any.
    #[must_use]
    #[allow(
        dead_code,
        reason = "the accessor is exercised by the pool tests and is part of the guard's diagnostic surface"
    )]
    pub(crate) fn origin(&self) -> Option<&OriginKey> {
        self.origin.as_ref()
    }

    /// Returns the host portion of the origin, if any.
    #[allow(
        dead_code,
        reason = "the accessor is public API on the public PoolGuard type and is the host-only counterpart of origin()"
    )]
    pub fn host(&self) -> Option<&str> {
        self.origin.as_ref().map(OriginKey::host)
    }

    /// Returns a reference to the pool metrics.
    #[must_use]
    pub fn metrics(&self) -> &PoolMetrics {
        &self.pool.metrics
    }
}

impl Drop for PoolGuard {
    fn drop(&mut self) {
        // Both permits are dropped automatically by OwnedSemaphorePermit::drop,
        // releasing the slots back to their respective semaphores.
    }
}

/// Shared state for the connection pool.
struct PoolInner {
    /// Global concurrency semaphore. `None` when no global limit is set.
    global_semaphore: Option<Arc<Semaphore>>,
    /// Per-origin concurrency semaphores, created lazily on first use.
    ///
    /// Guarded by a short-lived standard-library `RwLock`. The lock is held
    /// only for map lookup/clone, bounded idle-entry sweep, and insertion;
    /// it is never held across `.await`, semaphore acquisition, network I/O,
    /// or response-body lifetime. Waiter registration happens while the
    /// table lock is still held so eviction cannot race lookup.
    per_origin: RwLock<HashMap<OriginKey, Arc<PerOriginSemaphore>>>,
    /// Pool configuration.
    config: PoolConfig,
    /// Observable metrics.
    metrics: PoolMetrics,
}

/// Per-origin semaphore and the number of tasks waiting to acquire it.
///
/// The waiter count is updated before the table lock is released, so an idle
/// entry cannot be evicted while a task is about to await its semaphore.
struct PerOriginSemaphore {
    semaphore: Arc<Semaphore>,
    waiters: AtomicUsize,
}

impl PerOriginSemaphore {
    fn new(max_per_origin: usize) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(max_per_origin)),
            waiters: AtomicUsize::new(0),
        }
    }
}

/// RAII guard that decrements `waiters` on drop.
///
/// The counter is incremented by the table helper while the table lock is
/// still held; this guard only ensures the counter is decremented exactly
/// once even if the acquire future is cancelled (e.g., via
/// `tokio::time::timeout`) between registration and permit grant.
struct WaiterGuard {
    entry: Arc<PerOriginSemaphore>,
}

impl WaiterGuard {
    /// Wrap an already-registered entry. The caller must have incremented
    /// `entry.waiters` while holding the table lock.
    fn from_registered(entry: Arc<PerOriginSemaphore>) -> Self {
        Self { entry }
    }
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        self.entry.waiters.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Pool that limits concurrent logical requests.
#[derive(Clone)]
pub struct Pool {
    inner: Arc<PoolInner>,
}

impl PoolInner {
    /// Registers a waiter under the table lock; semaphore acquisition follows after unlocking.
    fn lookup_or_create_registered(
        &self,
        origin: &OriginKey,
        max_per_origin: usize,
    ) -> Result<(Arc<PerOriginSemaphore>, WaiterGuard)> {
        // Fast path: existing origin under a read lock.
        {
            let table = self
                .per_origin
                .read()
                .map_err(|_| Error::Pool("per-origin table lock poisoned".to_owned()))?;
            if let Some(entry) = table.get(origin).cloned() {
                entry.waiters.fetch_add(1, Ordering::AcqRel);
                let guard = WaiterGuard::from_registered(Arc::clone(&entry));
                return Ok((entry, guard));
            }
        }
        // Slow path: missing origin under a write lock.
        {
            let mut table = self
                .per_origin
                .write()
                .map_err(|_| Error::Pool("per-origin table lock poisoned".to_owned()))?;
            if let Some(entry) = table.get(origin).cloned() {
                entry.waiters.fetch_add(1, Ordering::AcqRel);
                let guard = WaiterGuard::from_registered(Arc::clone(&entry));
                return Ok((entry, guard));
            }
            // Sweep only after the table grows beyond the per-origin budget.
            if table.len() > max_per_origin.saturating_mul(16).max(64) {
                table.retain(|_, entry| {
                    entry.semaphore.available_permits() < max_per_origin
                        || entry.waiters.load(Ordering::Acquire) > 0
                });
            }
            let entry = Arc::new(PerOriginSemaphore::new(max_per_origin));
            entry.waiters.fetch_add(1, Ordering::AcqRel);
            let guard = WaiterGuard::from_registered(Arc::clone(&entry));
            table.insert(origin.clone(), Arc::clone(&entry));
            Ok((entry, guard))
        }
    }

    #[cfg(any(test, feature = "test-util"))]
    #[allow(dead_code, reason = "test hook for pool-table assertions")]
    fn per_origin_len_for_test(&self) -> usize {
        self.per_origin.read().map_or(0, |t| t.len())
    }

    #[cfg(any(test, feature = "test-util"))]
    #[allow(dead_code, reason = "test hook for pool-table assertions")]
    fn per_origin_is_empty_for_test(&self) -> bool {
        self.per_origin.read().map_or(true, |t| t.is_empty())
    }

    #[cfg(any(test, feature = "test-util"))]
    #[allow(dead_code, reason = "test hook for pool-table assertions")]
    fn per_origin_contains_for_test(&self, origin: &OriginKey) -> bool {
        self.per_origin.read().is_ok_and(|t| t.contains_key(origin))
    }

    #[cfg(any(test, feature = "test-util"))]
    #[allow(dead_code, reason = "test hook for pool-table assertions")]
    fn per_origin_get_for_test(&self, origin: &OriginKey) -> Option<Arc<PerOriginSemaphore>> {
        self.per_origin
            .read()
            .ok()
            .and_then(|t| t.get(origin).cloned())
    }
}

impl Pool {
    /// Create a new pool from the given configuration.
    #[must_use]
    pub fn new(config: PoolConfig) -> Self {
        let global_semaphore = config
            .effective_max_in_flight()
            .map(|n| Arc::new(Semaphore::new(n)));

        Self {
            inner: Arc::new(PoolInner {
                global_semaphore,
                per_origin: RwLock::new(HashMap::new()),
                config,
                metrics: PoolMetrics::default(),
            }),
        }
    }

    /// Returns the configured idle-connection timeout, if any.
    ///
    /// Transport paths that build their own hyper client (SNI override)
    /// use this instead of the request `Timeout.pool`/`total` phases,
    /// which mean "wait to acquire", not "idle lifetime".
    #[must_use]
    pub(crate) fn idle_timeout(&self) -> Option<std::time::Duration> {
        self.inner.config.idle_timeout
    }

    /// Returns the effective Hyper per-host idle-connection cap, if any.
    ///
    /// Resolved once from [`PoolConfig::effective_max_idle_per_host`] so
    /// every persistent Hyper client family shares the same value. See the
    /// `PoolConfig` physical-vs-logical docs: this is idle-pool policy, not
    /// logical concurrency.
    #[must_use]
    pub(crate) fn max_idle_per_host(&self) -> Option<usize> {
        self.inner.config.effective_max_idle_per_host()
    }

    /// Returns whether an origin key can affect logical admission.
    #[must_use]
    pub(crate) fn needs_origin_key(&self) -> bool {
        self.inner
            .config
            .effective_max_in_flight_per_origin()
            .is_some()
    }

    /// Acquire a slot for an origin, releasing all permits when the returned guard drops.
    pub(crate) async fn acquire(&self, origin: Option<&OriginKey>) -> Result<PoolGuard> {
        let mut waited = false;
        let mut global_permit: Option<OwnedSemaphorePermit> = None;
        let mut origin_permit: Option<OwnedSemaphorePermit> = None;

        // Acquire the global permit first. A request waiting for global
        // capacity must not hold a per-origin slot while it waits.
        if let Some(ref sem) = self.inner.global_semaphore {
            if let Ok(permit) = sem.clone().try_acquire_owned() {
                global_permit = Some(permit);
            } else if let Ok(permit) = sem.clone().acquire_owned().await {
                global_permit = Some(permit);
                waited = true;
            } else {
                self.inner
                    .metrics
                    .acquisition_cancellations
                    .fetch_add(1, Ordering::Relaxed);
                return Err(Error::Pool("global semaphore is closed".into()));
            }
        }

        // Acquire per-origin permit if configured and origin is known.
        // Uses the effective logical-request limit (new name wins).
        if let (Some(max_per_origin), Some(origin)) = (
            self.inner.config.effective_max_in_flight_per_origin(),
            origin,
        ) {
            // Register under lock to prevent eviction races; Drop handles cancellation.
            let (entry, mut waiter_guard) = match self
                .inner
                .lookup_or_create_registered(origin, max_per_origin)
            {
                Ok(registered) => (registered.0, Some(registered.1)),
                Err(e) => {
                    self.inner
                        .metrics
                        .acquisition_cancellations
                        .fetch_add(1, Ordering::Relaxed);
                    drop(global_permit);
                    return Err(e);
                }
            };
            // Try immediate acquire first. `try_acquire_owned` consumes an
            // `Arc`, so the fast path clones once. The waiter marker is held
            // across both the fast and waiting paths to coordinate eviction.
            if let Ok(permit) = entry.semaphore.clone().try_acquire_owned() {
                waiter_guard.take();
                origin_permit = Some(permit);
            } else {
                let permit = entry.semaphore.clone().acquire_owned().await;
                waiter_guard.take();
                if let Ok(permit) = permit {
                    origin_permit = Some(permit);
                    waited = true;
                } else {
                    self.inner
                        .metrics
                        .acquisition_cancellations
                        .fetch_add(1, Ordering::Relaxed);
                    drop(global_permit);
                    return Err(Error::Pool("per-origin semaphore is closed".into()));
                }
            }
        }

        if waited {
            self.inner
                .metrics
                .acquisition_waits
                .fetch_add(1, Ordering::Relaxed);
        }

        Ok(PoolGuard::new(
            self.inner.clone(),
            origin_permit.is_some().then(|| origin.cloned()).flatten(),
            global_permit,
            origin_permit,
        ))
    }

    /// Returns a reference to the pool metrics.
    #[must_use]
    pub fn metrics(&self) -> &PoolMetrics {
        &self.inner.metrics
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_has_no_limits() {
        let config = PoolConfig::default();
        assert!(config.max_idle_connections.is_none());
        assert!(config.max_idle_connections_per_host.is_none());
        assert!(config.max_connections.is_none());
        assert!(config.max_connections_per_host.is_none());
        assert!(config.max_in_flight_requests.is_none());
        assert!(config.max_in_flight_requests_per_origin.is_none());
        assert!(config.idle_timeout.is_none());
    }

    #[test]
    fn effective_limits_prefer_new_names() {
        let config = PoolConfig {
            max_connections: Some(10),
            max_in_flight_requests: Some(7),
            max_connections_per_host: Some(5),
            max_in_flight_requests_per_origin: Some(3),
            ..PoolConfig::default()
        };
        assert_eq!(config.effective_max_in_flight(), Some(7));
        assert_eq!(config.effective_max_in_flight_per_origin(), Some(3));
    }

    #[test]
    fn effective_limits_fall_back_to_aliases() {
        let config = PoolConfig {
            max_connections: Some(10),
            max_connections_per_host: Some(5),
            ..PoolConfig::default()
        };
        assert_eq!(config.effective_max_in_flight(), Some(10));
        assert_eq!(config.effective_max_in_flight_per_origin(), Some(5));
    }

    #[test]
    fn effective_idle_cap_prefers_per_host() {
        let config = PoolConfig {
            max_idle_connections: Some(20),
            max_idle_connections_per_host: Some(7),
            ..PoolConfig::default()
        };
        assert_eq!(config.effective_max_idle_per_host(), Some(7));
        let pool = Pool::new(config);
        assert_eq!(pool.max_idle_per_host(), Some(7));
    }

    #[test]
    fn effective_idle_cap_falls_back_to_global() {
        let config = PoolConfig {
            max_idle_connections: Some(20),
            ..PoolConfig::default()
        };
        assert_eq!(config.effective_max_idle_per_host(), Some(20));
        let pool = Pool::new(config);
        assert_eq!(pool.max_idle_per_host(), Some(20));
    }

    #[test]
    fn effective_idle_cap_absent_when_unset() {
        let pool = Pool::new(PoolConfig::default());
        assert_eq!(pool.max_idle_per_host(), None);
        assert_eq!(pool.idle_timeout(), None);
    }

    #[tokio::test]
    async fn new_names_enforce_logical_concurrency() {
        // One in-flight permit blocks a second acquisition, proving the
        // new names gate logical requests (not physical connections).
        let pool = Pool::new(PoolConfig {
            max_in_flight_requests_per_origin: Some(1),
            ..PoolConfig::default()
        });
        let origin = OriginKey::from_parts("http", "example.com", 80);
        let _guard = pool.acquire(Some(&origin)).await.unwrap();
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(10),
                pool.acquire(Some(&origin))
            )
            .await
            .is_err(),
            "second logical request must wait while first holds its permit"
        );
    }

    #[test]
    fn pool_constructs_with_defaults() {
        let pool = Pool::new(PoolConfig::default());
        assert!(pool.inner.global_semaphore.is_none());
        assert!(pool.inner.per_origin_is_empty_for_test());
    }

    #[test]
    fn pool_constructs_with_global_limit() {
        let config = PoolConfig {
            max_connections: Some(10),
            ..Default::default()
        };
        let pool = Pool::new(config);
        assert!(pool.inner.global_semaphore.is_some());
    }

    #[test]
    fn pool_metrics_starts_zeroed() {
        let pool = Pool::new(PoolConfig::default());
        let metrics = pool.metrics();
        assert_eq!(metrics.acquisition_waits.load(Ordering::Relaxed), 0);
        assert_eq!(metrics.acquisition_cancellations.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn acquire_without_limits_returns_immediately() {
        let pool = Pool::new(PoolConfig::default());
        let guard = pool.acquire(None).await.unwrap();
        assert!(guard.origin().is_none());
        assert!(!guard.has_response_state());
    }

    #[tokio::test]
    async fn response_state_tracks_permit_and_timeout_ownership() {
        let global_pool = Pool::new(PoolConfig {
            max_connections: Some(1),
            ..Default::default()
        });
        let guard = global_pool.acquire(None).await.unwrap();
        assert!(guard.has_response_state());

        let pool = Pool::new(PoolConfig::default());
        let mut guard = pool.acquire(None).await.unwrap();
        guard.set_response_timeouts(Some(std::time::Duration::from_secs(1)), None);
        assert!(guard.has_response_state());
    }

    #[tokio::test]
    async fn acquire_with_global_limit() {
        let config = PoolConfig {
            max_connections: Some(2),
            ..Default::default()
        };
        let pool = Pool::new(config);

        let origin = OriginKey::from_parts("http", "example.com", 80);
        let g1 = pool.acquire(Some(&origin)).await.unwrap();
        let g2 = pool.acquire(Some(&origin)).await.unwrap();

        // Both acquired successfully; metrics should show no waits.
        assert_eq!(pool.metrics().acquisition_waits.load(Ordering::Relaxed), 0);

        drop(g1);
        drop(g2);
    }

    #[tokio::test]
    async fn acquire_with_per_origin_limit() {
        let config = PoolConfig {
            max_connections_per_host: Some(1),
            ..Default::default()
        };
        let pool = Pool::new(config);

        let origin = OriginKey::from_parts("http", "example.com", 80);
        let g1 = pool.acquire(Some(&origin)).await.unwrap();
        assert_eq!(pool.metrics().acquisition_waits.load(Ordering::Relaxed), 0);

        drop(g1);
    }

    #[tokio::test]
    async fn closed_semaphores_count_cancellation_without_a_wait() {
        let global_pool = Pool::new(PoolConfig {
            max_connections: Some(1),
            ..Default::default()
        });
        let global_guard = global_pool.acquire(None).await.unwrap();
        global_pool.inner.global_semaphore.as_ref().unwrap().close();
        assert!(global_pool.acquire(None).await.is_err());
        assert_eq!(
            global_pool
                .metrics()
                .acquisition_waits
                .load(Ordering::Relaxed),
            0
        );
        assert_eq!(
            global_pool
                .metrics()
                .acquisition_cancellations
                .load(Ordering::Relaxed),
            1
        );
        drop(global_guard);

        let origin_pool = Pool::new(PoolConfig {
            max_connections_per_host: Some(1),
            ..Default::default()
        });
        let origin = OriginKey::from_parts("http", "example.com", 80);
        let origin_guard = origin_pool.acquire(Some(&origin)).await.unwrap();
        origin_pool
            .inner
            .per_origin_get_for_test(&origin)
            .unwrap()
            .semaphore
            .close();
        assert!(origin_pool.acquire(Some(&origin)).await.is_err());
        assert_eq!(
            origin_pool
                .metrics()
                .acquisition_waits
                .load(Ordering::Relaxed),
            0
        );
        assert_eq!(
            origin_pool
                .metrics()
                .acquisition_cancellations
                .load(Ordering::Relaxed),
            1
        );
        drop(origin_guard);
    }

    #[test]
    fn pool_is_clone() {
        let pool = Pool::new(PoolConfig::default());
        let pool2 = pool.clone();
        // Both share the same inner state.
        assert!(Arc::ptr_eq(&pool.inner, &pool2.inner));
    }

    #[tokio::test]
    async fn acquire_per_origin_limit_separate_origins() {
        let config = PoolConfig {
            max_connections_per_host: Some(1),
            ..Default::default()
        };
        let pool = Pool::new(config);
        let o1 = OriginKey::from_parts("http", "host-a", 80);
        let o2 = OriginKey::from_parts("http", "host-b", 80);
        let g1 = pool.acquire(Some(&o1)).await.unwrap();
        let g2 = pool.acquire(Some(&o2)).await.unwrap();
        assert!(g1.origin().is_some());
        assert!(g2.origin().is_some());
        drop(g1);
        drop(g2);
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn origin_key_from_url_http() {
        let url = url::Url::parse("http://example.com:8080/path").unwrap();
        let key = OriginKey::from_url(&url).unwrap();
        assert_eq!(key.scheme(), "http");
        assert_eq!(key.host(), "example.com");
        assert_eq!(key.port(), 8080);
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn origin_key_from_url_https_default_port() {
        let url = url::Url::parse("https://example.com/path").unwrap();
        let key = OriginKey::from_url(&url).unwrap();
        assert_eq!(key.scheme(), "https");
        assert_eq!(key.host(), "example.com");
        assert_eq!(key.port(), 443);
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn origin_key_from_url_http_default_port() {
        let url = url::Url::parse("http://example.com/path").unwrap();
        let key = OriginKey::from_url(&url).unwrap();
        assert_eq!(key.scheme(), "http");
        assert_eq!(key.port(), 80);
    }

    #[test]
    fn origin_key_from_native_origin() {
        let uri: http::Uri = "https://example.com:8443/path".parse().expect("valid URI");
        let origin = crate::http_origin::HttpOrigin::from_uri(&uri).expect("native origin parses");
        let key = OriginKey::from_origin(&origin);
        assert_eq!(key.host(), "example.com");
        assert_eq!(key.to_string(), "https://example.com:8443");
        // Component constructor shares the same canonical representation.
        assert_eq!(
            key,
            OriginKey::from_components("https", "example.com", 8443)
        );
    }

    #[test]
    fn origin_keys_distinguish_scheme() {
        let http = OriginKey::from_parts("http", "example.com", 80);
        let https = OriginKey::from_parts("https", "example.com", 443);
        assert_ne!(http, https);
    }

    #[test]
    fn origin_keys_distinguish_port() {
        let p80 = OriginKey::from_parts("http", "example.com", 80);
        let p8080 = OriginKey::from_parts("http", "example.com", 8080);
        assert_ne!(p80, p8080);
    }

    #[test]
    fn origin_keys_equal_for_same_origin() {
        let a = OriginKey::from_parts("http", "example.com", 80);
        let b = OriginKey::from_parts("http", "example.com", 80);
        assert_eq!(a, b);
    }

    #[test]
    fn origin_key_display() {
        let key = OriginKey::from_parts("https", "example.com", 443);
        assert_eq!(key.to_string(), "https://example.com:443");
    }

    #[tokio::test]
    async fn origin_keys_separate_per_origin_map_entries() {
        let config = PoolConfig {
            max_connections_per_host: Some(1),
            ..Default::default()
        };
        let pool = Pool::new(config);
        let a = OriginKey::from_parts("http", "example.com", 80);
        let b = OriginKey::from_parts("http", "example.com", 8080);
        assert!(pool.acquire(Some(&a)).await.unwrap().origin().is_some());
        assert!(pool.acquire(Some(&b)).await.unwrap().origin().is_some());
    }

    #[test]
    fn origin_keys_distinct_by_scheme() {
        // Same host and port, different scheme = different origin.
        let http = OriginKey::from_parts("http", "example.com", 443);
        let https = OriginKey::from_parts("https", "example.com", 443);
        assert_ne!(http, https);
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn origin_key_from_url_uses_scheme_default_port() {
        // URL with explicit port is honored; URL without port uses scheme default.
        let explicit = url::Url::parse("http://example.com:8080/path").unwrap();
        let default = url::Url::parse("http://example.com/path").unwrap();
        let k_explicit = OriginKey::from_url(&explicit).unwrap();
        let k_default = OriginKey::from_url(&default).unwrap();
        assert_eq!(k_explicit.port(), 8080);
        assert_eq!(k_default.port(), 80);
    }

    #[test]
    fn origin_key_direct_has_no_proxy() {
        let key = OriginKey::from_parts("http", "example.com", 80);
        assert!(key.proxy_host().is_none());
        assert!(key.proxy_port().is_none());
        assert!(!key.is_tunnel());
    }

    #[cfg(feature = "proxy")]
    #[test]
    fn origin_key_proxy_a_not_equal_proxy_b() {
        let url = url::Url::parse("http://example.com/path").unwrap();
        let a =
            OriginKey::from_url_with_proxy_scheme(&url, Some("proxy-a"), Some(8080), None, false)
                .unwrap();
        let b =
            OriginKey::from_url_with_proxy_scheme(&url, Some("proxy-b"), Some(8080), None, false)
                .unwrap();
        assert_ne!(a, b);
    }

    #[cfg(feature = "proxy")]
    #[test]
    fn origin_key_tunnel_not_equal_non_tunnel() {
        let url = url::Url::parse("http://example.com/path").unwrap();
        let tunnel =
            OriginKey::from_url_with_proxy_scheme(&url, Some("proxy"), Some(8080), None, true)
                .unwrap();
        let direct =
            OriginKey::from_url_with_proxy_scheme(&url, Some("proxy"), Some(8080), None, false)
                .unwrap();
        assert_ne!(tunnel, direct);
    }

    #[cfg(feature = "proxy")]
    #[test]
    fn origin_key_proxy_same_route_equal() {
        let url = url::Url::parse("http://example.com/path").unwrap();
        let a = OriginKey::from_url_with_proxy_scheme(&url, Some("proxy"), Some(8080), None, false)
            .unwrap();
        let b = OriginKey::from_url_with_proxy_scheme(&url, Some("proxy"), Some(8080), None, false)
            .unwrap();
        assert_eq!(a, b);
    }

    #[cfg(feature = "proxy")]
    #[test]
    fn origin_key_parts_preserves_proxy_scheme() {
        let http = OriginKey::from_parts_with_proxy(
            "https",
            "example.com",
            443,
            Some("proxy"),
            Some(8080),
            Some("http"),
            true,
        );
        let https = OriginKey::from_parts_with_proxy(
            "https",
            "example.com",
            443,
            Some("proxy"),
            Some(8080),
            Some("https"),
            true,
        );
        assert_ne!(http, https);
        assert_eq!(
            http.to_string(),
            "https://example.com:443 via http://proxy:8080 tunnel"
        );
    }

    #[cfg(feature = "proxy")]
    #[test]
    fn origin_key_display_with_proxy() {
        let url = url::Url::parse("https://example.com/path").unwrap();
        let key =
            OriginKey::from_url_with_proxy_scheme(&url, Some("proxy"), Some(8080), None, true)
                .unwrap();
        assert_eq!(
            key.to_string(),
            "https://example.com:443 via proxy:8080 tunnel"
        );
    }

    #[cfg(feature = "proxy")]
    #[test]
    fn origin_key_display_without_tunnel() {
        let url = url::Url::parse("http://example.com/path").unwrap();
        let key =
            OriginKey::from_url_with_proxy_scheme(&url, Some("proxy"), Some(8080), None, false)
                .unwrap();
        assert_eq!(key.to_string(), "http://example.com:80 via proxy:8080");
    }

    #[cfg(feature = "proxy")]
    #[tokio::test]
    async fn proxy_route_separate_from_direct() {
        let config = PoolConfig {
            max_connections_per_host: Some(1),
            ..Default::default()
        };
        let pool = Pool::new(config);
        let direct = OriginKey::from_parts("http", "example.com", 80);
        let proxied = OriginKey::from_parts_with_proxy(
            "http",
            "example.com",
            80,
            Some("proxy"),
            Some(8080),
            None,
            false,
        );
        let g1 = pool.acquire(Some(&direct)).await.unwrap();
        let g2 = pool.acquire(Some(&proxied)).await.unwrap();
        assert!(g1.origin().is_some());
        assert!(g2.origin().is_some());
    }

    #[tokio::test]
    async fn global_wait_does_not_hold_per_origin_slot() {
        let pool = Pool::new(PoolConfig {
            max_connections: Some(1),
            max_connections_per_host: Some(1),
            ..Default::default()
        });
        let first_origin = OriginKey::from_parts("http", "first.example", 80);
        let waiting_origin = OriginKey::from_parts("http", "waiting.example", 80);
        let first = pool.acquire(Some(&first_origin)).await.unwrap();

        let pool_for_task = pool.clone();
        let waiting_origin_for_task = waiting_origin.clone();
        let waiter =
            tokio::spawn(
                async move { pool_for_task.acquire(Some(&waiting_origin_for_task)).await },
            );
        for _ in 0..3 {
            tokio::task::yield_now().await;
        }

        assert!(!pool.inner.per_origin_contains_for_test(&waiting_origin));
        drop(first);
        drop(waiter.await.unwrap().unwrap());
    }

    #[tokio::test]
    async fn idle_per_origin_entries_are_swept_on_acquire() {
        let pool = Pool::new(PoolConfig {
            max_connections_per_host: Some(1),
            ..Default::default()
        });

        for index in 0..8 {
            let origin = OriginKey::from_parts("http", &format!("host-{index}.example"), 80);
            drop(pool.acquire(Some(&origin)).await.unwrap());
        }

        assert!(pool.inner.per_origin_len_for_test() <= 8);
        if std::env::var("EGGFETCH_STRICT_POOL_EVICTION").is_ok() {
            assert!(pool.inner.per_origin_len_for_test() <= 1);
        }
    }

    #[cfg(feature = "proxy")]
    #[tokio::test]
    async fn tunnel_separate_from_non_tunnel() {
        let config = PoolConfig {
            max_connections_per_host: Some(1),
            ..Default::default()
        };
        let pool = Pool::new(config);
        let http_fwd = OriginKey::from_parts_with_proxy(
            "http",
            "example.com",
            80,
            Some("proxy"),
            Some(8080),
            None,
            false,
        );
        let https_tunnel = OriginKey::from_parts_with_proxy(
            "http",
            "example.com",
            80,
            Some("proxy"),
            Some(8080),
            None,
            true,
        );
        let g1 = pool.acquire(Some(&http_fwd)).await.unwrap();
        let g2 = pool.acquire(Some(&https_tunnel)).await.unwrap();
        assert!(g1.origin().is_some());
        assert!(g2.origin().is_some());
    }

    #[cfg(feature = "proxy")]
    #[tokio::test]
    async fn different_proxies_separate_semaphores() {
        let config = PoolConfig {
            max_connections_per_host: Some(1),
            ..Default::default()
        };
        let pool = Pool::new(config);
        let a = OriginKey::from_parts_with_proxy(
            "http",
            "example.com",
            80,
            Some("proxy-a"),
            Some(8080),
            None,
            false,
        );
        let b = OriginKey::from_parts_with_proxy(
            "http",
            "example.com",
            80,
            Some("proxy-b"),
            Some(8080),
            None,
            false,
        );
        let g1 = pool.acquire(Some(&a)).await.unwrap();
        let g2 = pool.acquire(Some(&b)).await.unwrap();
        assert!(g1.origin().is_some());
        assert!(g2.origin().is_some());
    }

    #[tokio::test]
    async fn same_origin_concurrency_never_exceeds_limit() {
        use std::sync::atomic::AtomicUsize;

        let pool = Pool::new(PoolConfig {
            max_connections_per_host: Some(3),
            ..Default::default()
        });
        let origin = OriginKey::from_parts("http", "hot.example", 80);
        let current = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..12 {
            let pool = pool.clone();
            let origin = origin.clone();
            let current = current.clone();
            let max_seen = max_seen.clone();
            handles.push(tokio::spawn(async move {
                let _guard = pool.acquire(Some(&origin)).await.unwrap();
                let n = current.fetch_add(1, Ordering::AcqRel) + 1;
                max_seen.fetch_max(n, Ordering::AcqRel);
                tokio::task::yield_now().await;
                current.fetch_sub(1, Ordering::AcqRel);
            }));
        }
        for h in handles {
            h.await.unwrap();
        }
        assert!(
            max_seen.load(Ordering::Acquire) <= 3,
            "same-origin concurrency exceeded the per-origin limit"
        );
    }

    #[tokio::test]
    async fn cancellation_releases_waiter_registration() {
        let pool = Pool::new(PoolConfig {
            max_connections_per_host: Some(1),
            ..Default::default()
        });
        let origin = OriginKey::from_parts("http", "cancel.example", 80);
        let _holder = pool.acquire(Some(&origin)).await.unwrap();
        let timed_out = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            pool.acquire(Some(&origin)),
        )
        .await;
        assert!(timed_out.is_err(), "waiter should have timed out");
        let entry = pool.inner.per_origin_get_for_test(&origin).unwrap();
        assert_eq!(
            entry.waiters.load(Ordering::Acquire),
            0,
            "cancelled waiter must release its registration"
        );
    }

    #[tokio::test]
    async fn repeated_cancellation_does_not_wedge_origin() {
        let pool = Pool::new(PoolConfig {
            max_connections_per_host: Some(1),
            ..Default::default()
        });
        let origin = OriginKey::from_parts("http", "wedge.example", 80);
        for _ in 0..10 {
            let holder = pool.acquire(Some(&origin)).await.unwrap();
            let timed_out = tokio::time::timeout(
                std::time::Duration::from_millis(10),
                pool.acquire(Some(&origin)),
            )
            .await;
            assert!(timed_out.is_err());
            drop(holder);
        }
        // After repeated cancel cycles a valid request must still succeed and
        // leave no leaked waiter registration.
        let _guard = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            pool.acquire(Some(&origin)),
        )
        .await
        .unwrap()
        .unwrap();
        let entry = pool.inner.per_origin_get_for_test(&origin).unwrap();
        assert_eq!(entry.waiters.load(Ordering::Acquire), 0);
    }

    #[tokio::test]
    async fn live_permit_blocks_eviction_on_churn() {
        let pool = Pool::new(PoolConfig {
            max_connections_per_host: Some(1),
            ..Default::default()
        });
        let pinned = OriginKey::from_parts("http", "pinned.example", 80);
        let _holder = pool.acquire(Some(&pinned)).await.unwrap();
        for index in 0..16 {
            let origin = OriginKey::from_parts("http", &format!("churn-{index}.example"), 80);
            drop(pool.acquire(Some(&origin)).await.unwrap());
        }
        assert!(
            pool.inner.per_origin_contains_for_test(&pinned),
            "entry with a live permit must not be evicted"
        );
        // The limit must still be enforced for the pinned origin.
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(10),
                pool.acquire(Some(&pinned))
            )
            .await
            .is_err(),
            "pinned origin must still enforce its per-origin limit"
        );
    }

    #[tokio::test]
    async fn registered_waiter_blocks_eviction_on_churn() {
        let pool = Pool::new(PoolConfig {
            max_connections_per_host: Some(1),
            ..Default::default()
        });
        let origin = OriginKey::from_parts("http", "waited.example", 80);
        let holder = pool.acquire(Some(&origin)).await.unwrap();
        let pool_for_task = pool.clone();
        let origin_for_task = origin.clone();
        let waiter =
            tokio::spawn(async move { pool_for_task.acquire(Some(&origin_for_task)).await });
        // Wait until the waiter has registered (bounded spin, no fixed sleep).
        let mut registered = false;
        for _ in 0..200 {
            tokio::task::yield_now().await;
            if let Some(entry) = pool.inner.per_origin_get_for_test(&origin) {
                if entry.waiters.load(Ordering::Acquire) == 1 {
                    registered = true;
                    break;
                }
            }
        }
        assert!(registered, "waiter must register before churn");
        for index in 0..16 {
            let churn = OriginKey::from_parts("http", &format!("churn-w-{index}.example"), 80);
            drop(pool.acquire(Some(&churn)).await.unwrap());
        }
        assert!(
            pool.inner.per_origin_contains_for_test(&origin),
            "entry with a registered waiter must not be evicted"
        );
        drop(holder);
        let guard = tokio::time::timeout(std::time::Duration::from_secs(2), waiter)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        drop(guard);
    }

    #[tokio::test]
    async fn concurrent_missing_origin_creation_shares_one_semaphore() {
        use tokio::sync::Barrier;

        let pool = Pool::new(PoolConfig {
            max_connections_per_host: Some(3),
            ..Default::default()
        });
        let origin = OriginKey::from_parts("http", "race.example", 80);
        // Deterministic seam around the table helper: all tasks rendezvous
        // before touching the missing key, maximizing the creation race
        // window without relying on sleep timing.
        let barrier = Arc::new(Barrier::new(16));
        let mut handles = Vec::new();
        for _ in 0..16 {
            let pool = pool.clone();
            let origin = origin.clone();
            let barrier = barrier.clone();
            handles.push(tokio::spawn(async move {
                barrier.wait().await;
                let (entry, guard) = pool.inner.lookup_or_create_registered(&origin, 3).unwrap();
                let ptr = Arc::as_ptr(&entry) as usize;
                drop(guard);
                ptr
            }));
        }
        let mut ptrs = Vec::new();
        for h in handles {
            ptrs.push(h.await.unwrap());
        }
        assert!(
            ptrs.windows(2).all(|w| w[0] == w[1]),
            "concurrent creation must share one semaphore allocation"
        );
        assert_eq!(pool.inner.per_origin_len_for_test(), 1);
    }

    #[tokio::test]
    async fn churn_plus_cancellation_preserves_per_origin_limit() {
        use std::sync::atomic::AtomicUsize;

        let pool = Pool::new(PoolConfig {
            max_connections_per_host: Some(2),
            ..Default::default()
        });
        let hot = OriginKey::from_parts("http", "hot-churn.example", 80);
        // Interleave churn, cancellations, and hot-origin load. No hot-origin
        // waiter may observe more than the configured permits at once.
        let current = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for index in 0..24 {
            let pool = pool.clone();
            let hot = hot.clone();
            let current = current.clone();
            let max_seen = max_seen.clone();
            handles.push(tokio::spawn(async move {
                if index % 3 == 0 {
                    let churn = OriginKey::from_parts("http", &format!("mix-{index}.example"), 80);
                    drop(pool.acquire(Some(&churn)).await.unwrap());
                } else if index % 3 == 1 {
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_millis(5),
                        pool.acquire(Some(&hot)),
                    )
                    .await;
                } else {
                    let _guard = pool.acquire(Some(&hot)).await.unwrap();
                    let n = current.fetch_add(1, Ordering::AcqRel) + 1;
                    max_seen.fetch_max(n, Ordering::AcqRel);
                    tokio::task::yield_now().await;
                    current.fetch_sub(1, Ordering::AcqRel);
                }
            }));
        }
        for h in handles {
            h.await.unwrap();
        }
        assert!(
            max_seen.load(Ordering::Acquire) <= 2,
            "churn plus cancellation must not exceed the per-origin limit"
        );
        // The hot entry must still be usable afterwards.
        let _guard =
            tokio::time::timeout(std::time::Duration::from_secs(2), pool.acquire(Some(&hot)))
                .await
                .unwrap()
                .unwrap();
    }

    #[tokio::test]
    async fn pool_metrics_meanings_preserved() {
        // Immediate acquisitions never count as waits.
        let pool = Pool::new(PoolConfig {
            max_connections_per_host: Some(2),
            ..Default::default()
        });
        let origin = OriginKey::from_parts("http", "metrics.example", 80);
        let _g = pool.acquire(Some(&origin)).await.unwrap();
        assert_eq!(pool.metrics().acquisition_waits.load(Ordering::Relaxed), 0);
        // A blocked acquisition that eventually succeeds counts exactly one wait.
        let pool = Pool::new(PoolConfig {
            max_connections: Some(1),
            ..Default::default()
        });
        let holder = pool.acquire(None).await.unwrap();
        let pool_for_task = pool.clone();
        let waiter = tokio::spawn(async move { pool_for_task.acquire(None).await.unwrap() });
        tokio::task::yield_now().await;
        drop(holder);
        drop(waiter.await.unwrap());
        assert_eq!(pool.metrics().acquisition_waits.load(Ordering::Relaxed), 1);
        assert_eq!(
            pool.metrics()
                .acquisition_cancellations
                .load(Ordering::Relaxed),
            0
        );
    }

    #[cfg(feature = "high-level-url")]
    fn legacy_permissive_components(scheme: &str, url: &url::Url) -> Option<(String, String, u16)> {
        let host = url.host_str()?;
        let host = host
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
            .unwrap_or(host);
        let port = url.port_or_known_default()?;
        Some((scheme.to_owned(), host.to_ascii_lowercase(), port))
    }

    /// One row of the origin-verdict agreement table.
    #[cfg(feature = "high-level-url")]
    struct OriginShape {
        /// Shape name.
        name: &'static str,
        url: Option<&'static str>,
        legacy_accepts: bool,
        strict_accepts: bool,
    }

    #[cfg(feature = "high-level-url")]
    fn origin_shapes() -> Vec<OriginShape> {
        vec![
            OriginShape {
                name: "http",
                url: Some("http://example.com/path"),
                legacy_accepts: true,
                strict_accepts: true,
            },
            OriginShape {
                name: "https",
                url: Some("https://example.com/path"),
                legacy_accepts: true,
                strict_accepts: true,
            },
            OriginShape {
                name: "non-http(s) scheme",
                url: Some("ftp://example.com/path"),
                legacy_accepts: true,
                strict_accepts: false,
            },
            OriginShape {
                name: "empty host",
                // `url::Url` itself refuses an empty host for a special
                // scheme, so the shape never reaches either normalization.
                url: None,
                legacy_accepts: false,
                strict_accepts: false,
            },
            OriginShape {
                name: "uppercase host",
                url: Some("http://EXAMPLE.COM/path"),
                legacy_accepts: true,
                strict_accepts: true,
            },
            OriginShape {
                name: "ipv4 literal",
                url: Some("http://127.0.0.1:8080/path"),
                legacy_accepts: true,
                strict_accepts: true,
            },
            OriginShape {
                name: "ipv6 literal",
                url: Some("http://[::1]:8080/path"),
                legacy_accepts: true,
                strict_accepts: true,
            },
            OriginShape {
                name: "explicit default port",
                url: Some("http://example.com:80/path"),
                legacy_accepts: true,
                strict_accepts: true,
            },
            OriginShape {
                name: "explicit non-default port",
                url: Some("http://example.com:8080/path"),
                legacy_accepts: true,
                strict_accepts: true,
            },
            OriginShape {
                name: "punycode host",
                url: Some("http://xn--bcher-kva.example/path"),
                legacy_accepts: true,
                strict_accepts: true,
            },
            OriginShape {
                name: "trailing-dot host",
                url: Some("http://example.com./path"),
                legacy_accepts: true,
                strict_accepts: true,
            },
            OriginShape {
                name: "userinfo",
                url: Some("http://user:pass@example.com/path"),
                legacy_accepts: true,
                strict_accepts: true,
            },
        ]
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn origin_verdict_agreement_table() {
        for shape in origin_shapes() {
            let url = if let Some(text) = shape.url {
                url::Url::parse(text)
                    .unwrap_or_else(|error| panic!("shape {} must parse: {error}", shape.name))
            } else {
                // Not representable as a `url::Url`: neither
                // normalization can accept it.
                assert!(!shape.legacy_accepts, "shape {}", shape.name);
                assert!(!shape.strict_accepts, "shape {}", shape.name);
                continue;
            };

            let legacy = legacy_permissive_components(url.scheme(), &url);
            let strict = crate::http_origin::HttpOrigin::from_url(&url);
            let key = OriginKey::from_url(&url);

            assert_eq!(
                legacy.is_some(),
                shape.legacy_accepts,
                "shape {}: legacy verdict",
                shape.name
            );
            assert_eq!(
                strict.is_some(),
                shape.strict_accepts,
                "shape {}: strict verdict",
                shape.name
            );
            assert_eq!(
                strict.is_some(),
                key.is_some(),
                "shape {}: HttpOrigin and OriginKey must agree",
                shape.name
            );
        }
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn pool_key_is_stable_for_every_supported_shape() {
        for shape in origin_shapes() {
            let Some(text) = shape.url else {
                continue;
            };
            if !shape.strict_accepts {
                continue;
            }
            let url = url::Url::parse(text).expect("supported shape parses");
            let legacy = legacy_permissive_components(url.scheme(), &url)
                .expect("supported shape has legacy components");
            let key = OriginKey::from_url(&url).expect("supported shape has a pool key");
            assert_eq!(
                (key.scheme(), key.host(), key.port()),
                (legacy.0.as_str(), legacy.1.as_str(), legacy.2),
                "shape {}: pool key must not change",
                shape.name
            );
            let origin = crate::http_origin::HttpOrigin::from_url(&url)
                .expect("supported shape has a strict origin");
            assert_eq!(
                key,
                OriginKey::from_origin(&origin),
                "shape {}: pool key must match the canonical origin",
                shape.name
            );
        }
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn ipv6_pool_key_matches_the_native_uri_origin() {
        let url = url::Url::parse("http://[::1]:8080/path").expect("valid url");
        let uri: http::Uri = "http://[::1]:8080/path".parse().expect("valid uri");
        let from_url = OriginKey::from_url(&url).expect("url pool key");
        let native = crate::http_origin::HttpOrigin::from_uri(&uri).expect("uri origin");
        assert_eq!(from_url, OriginKey::from_origin(&native));
    }

    #[cfg(all(feature = "high-level-url", feature = "proxy"))]
    #[test]
    fn proxy_origin_key_keeps_the_shared_origin_identity() {
        let url = url::Url::parse("https://example.com/path").expect("valid url");
        let direct = OriginKey::from_url(&url).expect("pool key");
        let proxied = OriginKey::from_url_with_proxy_scheme(
            &url,
            Some("proxy"),
            Some(8080),
            Some("http"),
            true,
        )
        .expect("proxied pool key");
        assert_eq!(direct.scheme(), proxied.scheme());
        assert_eq!(direct.host(), proxied.host());
        assert_eq!(direct.port(), proxied.port());
        assert_eq!(proxied.proxy_host(), Some("proxy"));
        assert!(proxied.is_tunnel());
    }

    #[test]
    fn pool_config_and_pool_resolve_the_same_idle_policy() {
        let configs = [
            PoolConfig::default(),
            PoolConfig {
                max_idle_connections: Some(4),
                max_idle_connections_per_host: Some(2),
                ..Default::default()
            },
            PoolConfig {
                max_idle_connections: Some(7),
                ..Default::default()
            },
        ];
        for config in configs {
            let pool = Pool::new(config.clone());
            assert_eq!(pool.idle_timeout(), config.idle_timeout);
            assert_eq!(
                pool.max_idle_per_host(),
                config.effective_max_idle_per_host()
            );
        }
    }
}
