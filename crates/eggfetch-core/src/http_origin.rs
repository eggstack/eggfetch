//! Canonical HTTP(S) origin handling for native `http::Uri` and high-level URLs.
//! Native callers supply ASCII/punycode hosts; this module does no IDNA conversion.
//! Caller-supplied destinations must use their logical origin's effective port.

use std::net::SocketAddr;

use crate::error::{Error, Result};

/// Transport scheme for a native origin.
///
/// Only HTTP and HTTPS are accepted; anything else is rejected before I/O.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum HttpScheme {
    /// Cleartext HTTP (default port 80).
    Http,
    /// TLS HTTPS (default port 443).
    Https,
}

impl HttpScheme {
    /// Canonical lowercase scheme string.
    #[must_use]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }

    /// Effective default port for the scheme.
    #[must_use]
    pub(crate) fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
        }
    }

    /// Whether this scheme requires TLS.
    #[must_use]
    pub(crate) fn is_https(self) -> bool {
        matches!(self, Self::Https)
    }
}

/// Canonical origin identity: scheme, lowercased host, and effective port.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct HttpOrigin {
    scheme: HttpScheme,
    host: String,
    port: u16,
}

impl HttpOrigin {
    /// Derive a native origin from an `http::Uri`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUrl`] for a missing scheme or authority,
    /// [`Error::Unsupported`] for a non-HTTP(S) scheme or a missing
    /// authority, and [`Error::InvalidUrl`] for userinfo or an empty host.
    pub(crate) fn from_uri(uri: &http::Uri) -> Result<Self> {
        let scheme_str = uri.scheme_str().ok_or_else(|| {
            Error::InvalidUrl(
                "native request URI must be absolute with http or https scheme".into(),
            )
        })?;
        let scheme = if scheme_str.eq_ignore_ascii_case("http") {
            HttpScheme::Http
        } else if scheme_str.eq_ignore_ascii_case("https") {
            HttpScheme::Https
        } else {
            return Err(Error::Unsupported(
                "native request URI must use http or https and include an authority".into(),
            ));
        };

        let authority = uri.authority().ok_or_else(|| {
            Error::Unsupported(
                "native request URI must use http or https and include an authority".into(),
            )
        })?;
        let authority_str = authority.as_str();
        // `http::Uri` accepts userinfo (`user[:pass]@host`); the high-level
        // API rejects it and the native path must too.
        if authority_str.contains('@') {
            return Err(Error::InvalidUrl(
                "URL userinfo is not supported; configure authentication explicitly".into(),
            ));
        }

        let host = uri.host().ok_or_else(|| {
            Error::Unsupported(
                "native request URI must use http or https and include an authority".into(),
            )
        })?;
        if host.is_empty() {
            return Err(Error::Unsupported(
                "native request URI must use http or https and include an authority".into(),
            ));
        }
        // `Uri::host` brackets IPv6 literals; strip the brackets for storage.
        let canonical_host = canonical_host(host);
        if canonical_host.is_empty() {
            return Err(Error::Unsupported(
                "native request URI must use http or https and include an authority".into(),
            ));
        }

        // `Uri` may discard malformed explicit ports; inspect authority to reject them.
        // Otherwise an invalid port could silently fall back to the scheme default.
        let has_explicit_port = if authority_str.starts_with('[') {
            match authority_str.find(']') {
                Some(end) => authority_str[end + 1..].starts_with(':'),
                None => {
                    return Err(Error::InvalidUrl(
                        "native request URI has an invalid authority".into(),
                    ));
                }
            }
        } else {
            authority_str.contains(':')
        };
        let port = if let Some(port) = uri.port_u16() {
            port
        } else {
            if has_explicit_port || uri.port().is_some() {
                return Err(Error::InvalidUrl(
                    "native request URI has an invalid port".into(),
                ));
            }
            scheme.default_port()
        };
        Ok(Self {
            scheme,
            host: canonical_host,
            port,
        })
    }

    /// Derive a native origin from high-level `url::Url` components.
    ///
    /// This adapter lives behind the high-level URL feature and reduces
    /// immediately to the same canonical component representation so the
    /// high-level and native paths share pool and route identity.
    #[cfg(feature = "high-level-url")]
    pub(crate) fn from_url(url: &url::Url) -> Option<Self> {
        let scheme = if url.scheme().eq_ignore_ascii_case("http") {
            HttpScheme::Http
        } else if url.scheme().eq_ignore_ascii_case("https") {
            HttpScheme::Https
        } else {
            return None;
        };
        let host = canonical_host(url.host_str()?);
        if host.is_empty() {
            return None;
        }
        let port = url.port_or_known_default()?;
        Some(Self { scheme, host, port })
    }

    /// Canonical scheme string (`http` or `https`).
    #[must_use]
    pub(crate) fn scheme_str(&self) -> &'static str {
        self.scheme.as_str()
    }

    /// Canonical (lowercased, bracket-stripped) host.
    #[must_use]
    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    /// Effective port (explicit or default-for-scheme).
    #[must_use]
    pub(crate) fn port_ref(&self) -> u16 {
        self.port
    }

    /// Whether this origin requires TLS.
    #[must_use]
    pub(crate) fn is_https(&self) -> bool {
        self.scheme.is_https()
    }

    /// Canonical origin string (`scheme://host:port`) for route-cache
    /// identity. The port is always explicit so default and explicit-default
    /// forms share one key.
    #[must_use]
    pub(crate) fn origin_string(&self) -> String {
        format_origin(self.scheme.as_str(), &self.host, self.port)
    }
}

impl std::fmt::Display for HttpOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.origin_string())
    }
}

/// Canonicalize a host by stripping IPv6 brackets and lowercasing.
fn canonical_host(host: &str) -> String {
    host.strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host)
        .to_ascii_lowercase()
}

/// Format `scheme://host:port` as an origin or route-cache key.
pub(crate) fn format_origin(scheme: &str, host: &str, port: u16) -> String {
    let host = canonical_host(host);
    if host.contains(':') {
        format!("{scheme}://[{host}]:{port}")
    } else {
        format!("{scheme}://{host}:{port}")
    }
}

/// Origin string for a URL, falling back to full text for invalid components.
#[cfg(feature = "proxy")]
pub(crate) fn url_origin_string(url: &url::Url) -> String {
    match (url.host_str(), url.port_or_known_default()) {
        (Some(host), Some(port)) => format_origin(url.scheme(), host, port),
        // Fail closed: never pool distinct invalid origins under a shared ""/0 key.
        _ => url.as_str().to_owned(),
    }
}

/// Validation context used to select an effective-port error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EffectivePortSubject {
    /// A caller-supplied resolved destination for the request's own origin.
    ResolvedDestination,
    /// A caller-supplied proxied destination for the request's own origin.
    ProxiedDestination,
    /// A caller-supplied resolved peer for the proxy endpoint.
    #[cfg_attr(
        not(feature = "proxy"),
        allow(
            dead_code,
            reason = "the proxy-peer subject only exists in the proxy profile"
        )
    )]
    ResolvedProxyPeer,
}

impl EffectivePortSubject {
    /// Return the error for a subject whose URL is not usable HTTP(S).
    pub(crate) fn requires_http_url(self) -> Error {
        match self {
            Self::ResolvedDestination => Error::InvalidResolvedTarget(
                "resolved destinations require an HTTP or HTTPS URL".into(),
            ),
            Self::ProxiedDestination => Error::InvalidResolvedTarget(
                "proxied destinations require an HTTP or HTTPS URL".into(),
            ),
            Self::ResolvedProxyPeer => Error::InvalidProxyUrl(
                "resolved proxy peers require the proxy URL's effective port".into(),
            ),
        }
    }

    /// The error produced when a supplied address uses a different port.
    pub(crate) fn port_mismatch(self, expected_port: u16) -> Error {
        match self {
            Self::ResolvedDestination => Error::InvalidResolvedTarget(format!(
                "all resolved destinations must use the URL's effective port {expected_port}"
            )),
            Self::ProxiedDestination => Error::InvalidResolvedTarget(format!(
                "all proxied destinations must use the URL's effective port {expected_port}"
            )),
            Self::ResolvedProxyPeer => Error::InvalidProxyUrl(format!(
                "all resolved proxy peers must use the proxy URL's effective port {expected_port}"
            )),
        }
    }
}

/// Validate that supplied addresses use the expected port.
///
/// # Errors
/// Returns the subject-specific error if an address uses another port.
pub(crate) fn validate_effective_port(
    subject: EffectivePortSubject,
    addresses: &[SocketAddr],
    expected_port: u16,
) -> Result<()> {
    if addresses
        .iter()
        .any(|address| address.port() != expected_port)
    {
        return Err(subject.port_mismatch(expected_port));
    }
    Ok(())
}

/// Validate that supplied addresses use the URL's effective port.
///
/// # Errors
/// Returns the subject-specific error for an unknown or mismatched port.
#[cfg(feature = "high-level-url")]
pub(crate) fn validate_url_effective_port(
    subject: EffectivePortSubject,
    url: &url::Url,
    addresses: &[SocketAddr],
) -> Result<()> {
    let expected_port = url
        .port_or_known_default()
        .ok_or_else(|| subject.requires_http_url())?;
    validate_effective_port(subject, addresses, expected_port)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(uri: &str) -> HttpOrigin {
        let parsed: http::Uri = uri.parse().expect("valid test URI");
        HttpOrigin::from_uri(&parsed).expect("origin parses")
    }

    #[test]
    fn http_default_port() {
        let o = origin("http://example.com/");
        assert_eq!(o.scheme_str(), "http");
        assert_eq!(o.host(), "example.com");
        assert_eq!(o.port_ref(), 80);
    }

    #[test]
    fn https_default_port() {
        let o = origin("https://example.com/");
        assert_eq!(o.scheme_str(), "https");
        assert_eq!(o.host(), "example.com");
        assert_eq!(o.port_ref(), 443);
    }

    #[test]
    fn explicit_non_default_port_preserved() {
        let o = origin("http://example.com:8080/path?q=1");
        assert_eq!(o.port_ref(), 8080);
        assert_eq!(o.host(), "example.com");
    }

    #[test]
    fn explicit_default_port_preserved() {
        let o = origin("http://example.com:80/");
        assert_eq!(o.port_ref(), 80);
        let implicit = origin("http://example.com/");
        assert_eq!(o, implicit);
    }

    #[test]
    fn ipv4_authority() {
        let o = origin("http://127.0.0.1:8080/");
        assert_eq!(o.host(), "127.0.0.1");
        assert_eq!(o.port_ref(), 8080);
    }

    #[test]
    fn ipv6_without_port() {
        let o = origin("http://[::1]/");
        assert_eq!(o.host(), "::1");
        assert_eq!(o.port_ref(), 80);
    }

    #[test]
    fn ipv6_with_port() {
        let o = origin("https://[2001:db8::1]:8443/path");
        assert_eq!(o.host(), "2001:db8::1");
        assert_eq!(o.port_ref(), 8443);
    }

    #[test]
    fn format_origin_brackets_and_lowercases_ipv6() {
        assert_eq!(format_origin("http", "::1", 80), "http://[::1]:80");
        assert_eq!(
            format_origin("https", "[2001:DB8::1]", 443),
            "https://[2001:db8::1]:443"
        );
        assert_eq!(
            format_origin("http", "example.com", 80),
            "http://example.com:80"
        );
    }

    #[cfg(feature = "high-level-url")]
    #[test]
    fn ipv6_url_origin_matches_uri_origin() {
        let url = url::Url::parse("http://[::1]:80/").unwrap();
        let from_url = HttpOrigin::from_url(&url).unwrap();
        let uri_origin = origin("http://[::1]:80/");
        assert_eq!(from_url, uri_origin);
        assert_eq!(from_url.host(), "::1");
        assert_eq!(from_url.origin_string(), "http://[::1]:80");

        let upper = url::Url::parse("http://[2001:DB8::1]:8080/").unwrap();
        let origin = HttpOrigin::from_url(&upper).unwrap();
        assert_eq!(origin.host(), "2001:db8::1");
        assert_eq!(origin.origin_string(), "http://[2001:db8::1]:8080");
    }

    #[cfg(all(feature = "high-level-url", feature = "proxy"))]
    #[test]
    fn url_origin_string_brackets_and_lowercases_ipv6() {
        let url = url::Url::parse("http://[2001:DB8::1]:8080/").unwrap();
        assert_eq!(url_origin_string(&url), "http://[2001:db8::1]:8080");
    }

    #[test]
    fn missing_scheme_rejected() {
        let uri: http::Uri = "/just/a/path".parse().expect("path-only URI");
        let err = HttpOrigin::from_uri(&uri).unwrap_err();
        assert!(matches!(err, Error::InvalidUrl(_)), "got {err:?}");
    }

    #[test]
    fn missing_authority_rejected() {
        match "http:/only-path".parse::<http::Uri>() {
            Err(_) => {}
            Ok(uri) => {
                assert!(uri.authority().is_none());
                let err = HttpOrigin::from_uri(&uri).unwrap_err();
                assert!(
                    matches!(err, Error::Unsupported(_)),
                    "expected unsupported, got {err:?}"
                );
            }
        }
    }

    #[test]
    fn unsupported_scheme_rejected() {
        let uri: http::Uri = "ftp://example.com/file".parse().expect("ftp URI");
        let err = HttpOrigin::from_uri(&uri).unwrap_err();
        assert!(matches!(err, Error::Unsupported(_)), "got {err:?}");
    }

    #[test]
    fn userinfo_rejected() {
        let uri: http::Uri = "http://user:pass@example.com/"
            .parse()
            .expect("userinfo URI parses in http crate");
        let err = HttpOrigin::from_uri(&uri).unwrap_err();
        assert!(
            matches!(err, Error::InvalidUrl(_)),
            "expected userinfo rejection, got {err:?}"
        );
    }

    #[test]
    fn user_without_password_rejected() {
        let uri: http::Uri = "http://user@example.com/"
            .parse()
            .expect("userinfo URI parses in http crate");
        let err = HttpOrigin::from_uri(&uri).unwrap_err();
        assert!(matches!(err, Error::InvalidUrl(_)), "got {err:?}");
    }

    #[test]
    fn empty_host_rejected() {
        match "http:///path".parse::<http::Uri>() {
            Err(_) => {}
            Ok(uri) => {
                let err = HttpOrigin::from_uri(&uri).unwrap_err();
                assert!(
                    matches!(err, Error::Unsupported(_) | Error::InvalidUrl(_)),
                    "got {err:?}"
                );
            }
        }
    }

    #[test]
    fn malformed_port_rejected() {
        for candidate in ["http://example.com:notaport/", "http://example.com:99999/"] {
            match candidate.parse::<http::Uri>() {
                Err(_) => {}
                Ok(uri) => {
                    let err = HttpOrigin::from_uri(&uri).unwrap_err();
                    assert!(
                        matches!(err, Error::InvalidUrl(_)),
                        "expected invalid port for {candidate}, got {err:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn path_query_ignored_for_identity() {
        let a = origin("https://example.com/a?b=1");
        let b = origin("https://example.com/other");
        assert_eq!(a, b);
    }

    #[test]
    fn host_lowercased_for_identity() {
        let lower = origin("http://example.com/");
        let upper = origin("http://EXAMPLE.COM/");
        assert_eq!(lower, upper);
    }
}
