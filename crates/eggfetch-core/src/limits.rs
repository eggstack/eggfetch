//! Logical request concurrency and physical idle-connection limits.

use std::time::Duration;

use crate::pool::PoolConfig;

/// Logical request concurrency and physical idle-connection limits.
///
/// New in-flight names take precedence over compatibility aliases.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Limits {
    /// Compatibility alias for the global logical request limit.
    pub max_connections: Option<usize>,
    /// Compatibility alias for the per-origin logical request limit.
    pub max_connections_per_host: Option<usize>,
    /// Maximum concurrent logical requests.
    pub max_in_flight_requests: Option<usize>,
    /// Maximum concurrent logical requests per origin.
    pub max_in_flight_requests_per_origin: Option<usize>,
    /// Maximum number of idle connections across all origins.
    pub max_idle_connections: Option<usize>,
    /// Per-origin idle cap, falling back to [`Self::max_idle_connections`].
    pub max_idle_connections_per_host: Option<usize>,
    /// Duration after which idle connections are closed.
    pub keepalive_expiry: Option<Duration>,
}

impl Limits {
    /// Effective global logical-request limit (new name wins).
    #[must_use]
    pub fn effective_max_in_flight(&self) -> Option<usize> {
        self.max_in_flight_requests.or(self.max_connections)
    }

    /// Effective per-origin logical-request limit (new name wins).
    #[must_use]
    pub fn effective_max_in_flight_per_origin(&self) -> Option<usize> {
        self.max_in_flight_requests_per_origin
            .or(self.max_connections_per_host)
    }
}

impl Limits {
    /// Create limits with HTTPX-compatible defaults.
    #[must_use]
    pub fn compat() -> Self {
        Self {
            max_connections: Some(100),
            max_connections_per_host: None,
            max_in_flight_requests: None,
            max_in_flight_requests_per_origin: None,
            max_idle_connections: Some(20),
            max_idle_connections_per_host: Some(20),
            keepalive_expiry: Some(Duration::from_secs(5)),
        }
    }

    /// Create limits with all fields unset.
    #[must_use]
    pub fn native() -> Self {
        Self::default()
    }
}

impl From<Limits> for PoolConfig {
    fn from(limits: Limits) -> Self {
        Self {
            max_connections: limits.max_connections,
            max_connections_per_host: limits.max_connections_per_host,
            max_in_flight_requests: limits.max_in_flight_requests,
            max_in_flight_requests_per_origin: limits.max_in_flight_requests_per_origin,
            max_idle_connections: limits.max_idle_connections,
            max_idle_connections_per_host: limits.max_idle_connections_per_host,
            idle_timeout: limits.keepalive_expiry,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_limits_are_all_none() {
        let limits = Limits::default();
        assert!(limits.max_connections.is_none());
        assert!(limits.max_connections_per_host.is_none());
        assert!(limits.max_in_flight_requests.is_none());
        assert!(limits.max_in_flight_requests_per_origin.is_none());
        assert!(limits.max_idle_connections.is_none());
        assert!(limits.max_idle_connections_per_host.is_none());
        assert!(limits.keepalive_expiry.is_none());
    }

    #[test]
    fn compat_limits_match_httpx() {
        let limits = Limits::compat();
        assert_eq!(limits.max_connections, Some(100));
        assert!(limits.max_connections_per_host.is_none());
        assert_eq!(limits.max_idle_connections, Some(20));
        assert_eq!(limits.max_idle_connections_per_host, Some(20));
        assert_eq!(limits.keepalive_expiry, Some(Duration::from_secs(5)));
    }

    #[test]
    fn native_limits_are_unlimited() {
        let limits = Limits::native();
        assert_eq!(limits, Limits::default());
    }

    #[test]
    fn limits_into_pool_config() {
        let limits = Limits::compat();
        let config: PoolConfig = limits.into();
        assert_eq!(config.max_connections, Some(100));
        assert!(config.max_connections_per_host.is_none());
        assert_eq!(config.max_idle_connections, Some(20));
        assert_eq!(config.max_idle_connections_per_host, Some(20));
        assert_eq!(config.idle_timeout, Some(Duration::from_secs(5)));
    }

    #[test]
    fn native_limits_into_pool_config() {
        let limits = Limits::native();
        let config: PoolConfig = limits.into();
        assert_eq!(config.max_connections, None);
        assert_eq!(config.max_connections_per_host, None);
        assert_eq!(config.max_in_flight_requests, None);
        assert_eq!(config.max_in_flight_requests_per_origin, None);
        assert_eq!(config.max_idle_connections, None);
        assert_eq!(config.max_idle_connections_per_host, None);
        assert_eq!(config.idle_timeout, None);
    }

    #[test]
    fn new_names_win_over_aliases() {
        let limits = Limits {
            max_connections: Some(10),
            max_in_flight_requests: Some(7),
            max_connections_per_host: Some(5),
            max_in_flight_requests_per_origin: Some(3),
            ..Limits::default()
        };
        assert_eq!(limits.effective_max_in_flight(), Some(7));
        assert_eq!(limits.effective_max_in_flight_per_origin(), Some(3));
        let config: PoolConfig = limits.into();
        assert_eq!(config.effective_max_in_flight(), Some(7));
        assert_eq!(config.effective_max_in_flight_per_origin(), Some(3));
    }

    #[test]
    fn aliases_apply_when_new_names_absent() {
        let limits = Limits {
            max_connections: Some(11),
            max_connections_per_host: Some(4),
            ..Limits::default()
        };
        assert_eq!(limits.effective_max_in_flight(), Some(11));
        assert_eq!(limits.effective_max_in_flight_per_origin(), Some(4));
    }
}
