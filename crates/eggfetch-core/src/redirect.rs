//! Redirect policy, request rewriting, and downgrade checks.

use http::Method;
#[cfg(feature = "high-level-url")]
use url::Url;

#[cfg(feature = "high-level-url")]
use crate::body::RequestBody;
#[cfg(feature = "high-level-url")]
use crate::error::{Error, Result};
#[cfg(feature = "high-level-url")]
use crate::headers::Headers;
#[cfg(feature = "high-level-url")]
use crate::request::Request;

/// Controls whether HTTPS-to-HTTP redirect downgrades are allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RedirectDowngradePolicy {
    /// Allow HTTPS-to-HTTP redirects.
    #[default]
    Allow,
    /// Reject HTTPS -> HTTP redirects before second-hop I/O.
    Deny,
}

/// Configuration for HTTP redirect behavior.
#[derive(Debug, Clone)]
pub struct RedirectPolicy {
    /// Whether to follow redirects at all.
    pub follow: bool,
    /// Maximum number of redirects to follow before erroring.
    pub max_redirects: usize,
    /// Policy for HTTPS-to-HTTP redirect downgrades.
    pub downgrade: RedirectDowngradePolicy,
}

impl Default for RedirectPolicy {
    /// Uses the default redirect policy.
    fn default() -> Self {
        Self {
            follow: false,
            max_redirects: 20,
            downgrade: RedirectDowngradePolicy::Allow,
        }
    }
}

impl RedirectPolicy {
    /// Creates a policy with the given follow setting and redirect limit.
    #[must_use]
    pub fn new(follow: bool, max_redirects: usize) -> Self {
        Self {
            follow,
            max_redirects,
            downgrade: RedirectDowngradePolicy::Allow,
        }
    }

    /// Creates a policy that follows redirects but denies HTTPS downgrades.
    #[must_use]
    pub fn strict(max_redirects: usize) -> Self {
        Self {
            follow: true,
            max_redirects,
            downgrade: RedirectDowngradePolicy::Deny,
        }
    }

    /// Set the downgrade policy, returning the updated policy.
    #[must_use]
    pub fn with_downgrade(mut self, downgrade: RedirectDowngradePolicy) -> Self {
        self.downgrade = downgrade;
        self
    }

    /// Checks whether a resolved hop violates this policy's downgrade rule.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidRedirectLocation`] for a denied downgrade.
    #[cfg(feature = "high-level-url")]
    pub fn check_downgrade(&self, from: &Url, to: &Url) -> Result<()> {
        check_https_downgrade(from, to, self.downgrade)
    }
}

/// Tests whether resolved URLs move from HTTPS to HTTP.
#[must_use]
#[cfg(feature = "high-level-url")]
pub fn is_https_downgrade(from: &Url, to: &Url) -> bool {
    from.scheme() == "https" && to.scheme() == "http"
}

/// Enforces the downgrade policy for a resolved redirect hop.
///
/// # Errors
///
/// Returns [`Error::InvalidRedirectLocation`] for a denied downgrade.
#[cfg(feature = "high-level-url")]
pub fn check_https_downgrade(from: &Url, to: &Url, policy: RedirectDowngradePolicy) -> Result<()> {
    if policy == RedirectDowngradePolicy::Deny && is_https_downgrade(from, to) {
        return Err(Error::InvalidRedirectLocation(
            "redirect downgrade from https to http is not allowed".into(),
        ));
    }
    Ok(())
}

/// Body-specific headers removed when a redirect drops the body.
#[cfg(feature = "high-level-url")]
const BODY_HEADERS: &[&str] = &["content-length", "content-type", "transfer-encoding"];

/// Check if a status code indicates a redirect that should be followed.
#[must_use]
pub fn is_redirect_status(status: http::StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

/// Computes the method for a redirect response per HTTP redirect rules.
#[must_use]
pub fn redirect_method(status: http::StatusCode, current_method: &Method) -> Method {
    match status.as_u16() {
        303 => {
            if current_method == Method::HEAD {
                Method::HEAD
            } else {
                Method::GET
            }
        }
        301 | 302 => {
            if current_method == Method::POST {
                Method::GET
            } else {
                current_method.clone()
            }
        }
        _ => current_method.clone(),
    }
}

/// Returns whether redirect rules remove the request body (RFC 9110 §15.4).
#[must_use]
pub fn drops_body_on_redirect(status: http::StatusCode, current_method: &Method) -> bool {
    if status.as_u16() == 303 {
        return current_method != Method::HEAD;
    }
    let new_method = redirect_method(status, current_method);
    current_method == Method::POST && new_method == Method::GET
}

/// Builds the follow-up request and applies redirect method and header rules.
///
/// HTTPS-to-HTTP downgrades are allowed; use
/// [`build_redirect_request_with_redirect_policy`] to enforce a policy.
///
/// # Errors
///
/// Returns an error for an invalid location, unsupported scheme, or non-replayable body.
#[cfg(feature = "high-level-url")]
pub fn build_redirect_request(
    original: &Request,
    status: http::StatusCode,
    location: &str,
) -> Result<Request> {
    let new_method = redirect_method(status, original.method());
    let drop_body = drops_body_on_redirect(status, original.method());
    build_redirect_request_with_method(
        original,
        location,
        new_method,
        drop_body,
        RedirectDowngradePolicy::Allow,
    )
}

/// Builds a follow-up request while enforcing the policy's downgrade rule.
///
/// # Errors
///
/// Returns redirect construction errors or a denied-downgrade error.
#[cfg(feature = "high-level-url")]
pub fn build_redirect_request_with_redirect_policy(
    original: &Request,
    status: http::StatusCode,
    location: &str,
    policy: &RedirectPolicy,
) -> Result<Request> {
    let new_method = redirect_method(status, original.method());
    let drop_body = drops_body_on_redirect(status, original.method());
    build_redirect_request_with_method(original, location, new_method, drop_body, policy.downgrade)
}

#[cfg(feature = "high-level-url")]
pub(crate) fn build_redirect_request_with_policy(
    original: &Request,
    location: &str,
    new_method: Method,
    drop_body: bool,
    downgrade: RedirectDowngradePolicy,
) -> Result<Request> {
    build_redirect_request_with_method(original, location, new_method, drop_body, downgrade)
}

#[cfg(feature = "high-level-url")]
fn build_redirect_request_with_method(
    original: &Request,
    location: &str,
    new_method: Method,
    drop_body: bool,
    downgrade: RedirectDowngradePolicy,
) -> Result<Request> {
    let new_url = resolve_redirect_url(original.url(), location)?;

    validate_redirect_url(&new_url)?;

    check_https_downgrade(original.url(), &new_url, downgrade)?;

    let mut new_headers = original.headers().clone();
    strip_headers_for_redirect(&mut new_headers, original.url(), &new_url, drop_body);

    let new_body = if drop_body {
        RequestBody::Empty
    } else {
        original.body().try_clone_for_redirect()?
    };

    let mut redirect_request = Request::new(new_method, new_url);
    *redirect_request.headers_mut() = new_headers;
    redirect_request.set_body(new_body);
    // The client negotiates protocol independently for the redirect target.

    Ok(redirect_request)
}

/// Resolve a redirect Location against the original URL.
///
/// Supports absolute URLs, relative paths, and scheme-relative URLs.
#[cfg(feature = "high-level-url")]
fn resolve_redirect_url(base: &Url, location: &str) -> Result<Url> {
    base.join(location)
        .map_err(|e| Error::InvalidRedirectLocation(format!("{e}")))
}

/// Validate that a redirect URL uses an allowed scheme.
#[cfg(feature = "high-level-url")]
fn validate_redirect_url(url: &Url) -> Result<()> {
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::InvalidRedirectLocation(
            "redirect URL userinfo is not supported".into(),
        ));
    }
    match url.scheme() {
        "http" | "https" => Ok(()),
        other => Err(Error::Unsupported(format!(
            "redirect to unsupported scheme '{other}': only http and https are allowed"
        ))),
    }
}

/// Strip sensitive and body-specific headers for a redirect request.
#[cfg(feature = "high-level-url")]
fn strip_headers_for_redirect(
    headers: &mut Headers,
    original_url: &Url,
    new_url: &Url,
    drop_body: bool,
) {
    // Strip auth headers here; the pipeline reapplies credentials only when allowed.
    for name in ["authorization", "proxy-authorization"] {
        headers.remove(name);
    }

    // Cross-origin redirects also strip cookies and source metadata.
    let cross_origin = original_url.origin() != new_url.origin();
    if cross_origin {
        for name in ["cookie", "host", "referer", "origin"] {
            headers.remove(name);
        }
    }

    if drop_body {
        for name in BODY_HEADERS {
            headers.remove(name);
        }
    }
}

#[cfg(all(test, feature = "high-level-url"))]
mod tests {
    use super::*;
    use bytes::Bytes;
    use http::StatusCode;
    use proptest::prelude::*;

    #[test]
    fn redirect_method_303_get() {
        assert_eq!(
            redirect_method(StatusCode::SEE_OTHER, &Method::GET),
            Method::GET
        );
    }

    #[test]
    fn redirect_method_303_post() {
        assert_eq!(
            redirect_method(StatusCode::SEE_OTHER, &Method::POST),
            Method::GET
        );
    }

    #[test]
    fn redirect_method_303_head() {
        assert_eq!(
            redirect_method(StatusCode::SEE_OTHER, &Method::HEAD),
            Method::HEAD
        );
    }

    #[test]
    fn redirect_method_301_post() {
        assert_eq!(
            redirect_method(StatusCode::MOVED_PERMANENTLY, &Method::POST),
            Method::GET
        );
    }

    #[test]
    fn redirect_method_302_post() {
        assert_eq!(
            redirect_method(StatusCode::FOUND, &Method::POST),
            Method::GET
        );
    }

    #[test]
    fn redirect_method_301_get() {
        assert_eq!(
            redirect_method(StatusCode::MOVED_PERMANENTLY, &Method::GET),
            Method::GET
        );
    }

    #[test]
    fn redirect_method_307_post() {
        assert_eq!(
            redirect_method(StatusCode::TEMPORARY_REDIRECT, &Method::POST),
            Method::POST
        );
    }

    #[test]
    fn redirect_method_308_post() {
        assert_eq!(
            redirect_method(StatusCode::PERMANENT_REDIRECT, &Method::POST),
            Method::POST
        );
    }

    #[test]
    fn redirect_method_307_preserves_put() {
        assert_eq!(
            redirect_method(StatusCode::TEMPORARY_REDIRECT, &Method::PUT),
            Method::PUT
        );
    }

    #[test]
    fn is_redirect_status_codes() {
        assert!(is_redirect_status(StatusCode::MOVED_PERMANENTLY));
        assert!(is_redirect_status(StatusCode::FOUND));
        assert!(is_redirect_status(StatusCode::SEE_OTHER));
        assert!(is_redirect_status(StatusCode::TEMPORARY_REDIRECT));
        assert!(is_redirect_status(StatusCode::PERMANENT_REDIRECT));
        assert!(!is_redirect_status(StatusCode::OK));
        assert!(!is_redirect_status(StatusCode::NOT_FOUND));
    }

    #[test]
    fn drops_body_on_301_post() {
        assert!(drops_body_on_redirect(
            StatusCode::MOVED_PERMANENTLY,
            &Method::POST
        ));
    }

    #[test]
    fn drops_body_on_303_post() {
        assert!(drops_body_on_redirect(StatusCode::SEE_OTHER, &Method::POST));
    }

    #[test]
    fn preserves_body_on_307_post() {
        assert!(!drops_body_on_redirect(
            StatusCode::TEMPORARY_REDIRECT,
            &Method::POST
        ));
    }

    #[test]
    fn drops_body_on_303_put() {
        // RFC 9110 §15.4.4: 303 removes the payload for all methods.
        assert!(drops_body_on_redirect(StatusCode::SEE_OTHER, &Method::PUT));
        assert!(drops_body_on_redirect(
            StatusCode::SEE_OTHER,
            &Method::DELETE
        ));
    }

    #[test]
    fn build_redirect_303_put_drops_payload_and_content_headers() {
        let mut req = Request::new(Method::PUT, Url::parse("https://example.com/a").unwrap());
        req.set_body(RequestBody::from(Bytes::from("payload")));
        req.headers_mut().insert("content-length", "7").unwrap();
        req.headers_mut()
            .insert("content-type", "text/plain")
            .unwrap();

        let redirect =
            build_redirect_request(&req, StatusCode::SEE_OTHER, "https://example.com/b").unwrap();

        assert_eq!(*redirect.method(), Method::GET);
        assert!(redirect.body().is_empty());
        assert!(redirect.headers().get("content-length").is_none());
        assert!(redirect.headers().get("content-type").is_none());
    }

    #[test]
    fn build_redirect_cross_origin_strips_host() {
        let mut req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());
        req.headers_mut().insert("host", "internal.corp").unwrap();

        let same_origin =
            build_redirect_request(&req, StatusCode::FOUND, "https://example.com/b").unwrap();
        assert!(same_origin.headers().get("host").is_some());

        let cross_origin =
            build_redirect_request(&req, StatusCode::FOUND, "https://other.com/b").unwrap();
        assert!(cross_origin.headers().get("host").is_none());
    }

    #[test]
    fn preserves_body_on_302_get() {
        assert!(!drops_body_on_redirect(StatusCode::FOUND, &Method::GET));
    }

    #[test]
    fn build_redirect_same_origin_strips_authorization() {
        let mut req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());
        req.headers_mut()
            .insert("authorization", "Bearer tok")
            .unwrap();
        req.headers_mut().insert("cookie", "session=abc").unwrap();

        let redirect =
            build_redirect_request(&req, StatusCode::FOUND, "https://example.com/b").unwrap();

        assert_eq!(*redirect.method(), Method::GET);
        assert_eq!(redirect.url().as_str(), "https://example.com/b");
        assert!(redirect.headers().get("authorization").is_none());
        assert!(redirect.headers().get("cookie").is_some());
    }

    #[test]
    fn build_redirect_cross_origin_strips_auth() {
        let mut req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());
        req.headers_mut()
            .insert("authorization", "Bearer tok")
            .unwrap();
        req.headers_mut().insert("cookie", "session=abc").unwrap();
        req.headers_mut()
            .insert("proxy-authorization", "Basic foo")
            .unwrap();
        req.headers_mut().insert("x-custom", "keep").unwrap();

        let redirect =
            build_redirect_request(&req, StatusCode::FOUND, "https://other.com/b").unwrap();

        assert!(redirect.headers().get("authorization").is_none());
        assert!(redirect.headers().get("cookie").is_none());
        assert!(redirect.headers().get("proxy-authorization").is_none());
        assert!(redirect.headers().get("x-custom").is_some());
    }

    #[test]
    fn build_redirect_301_post_drops_body_headers() {
        let mut req = Request::new(Method::POST, Url::parse("https://example.com/a").unwrap());
        req.set_body(RequestBody::from(Bytes::from("payload")));
        req.headers_mut().insert("content-length", "7").unwrap();
        req.headers_mut()
            .insert("content-type", "text/plain")
            .unwrap();
        req.headers_mut()
            .insert("transfer-encoding", "chunked")
            .unwrap();

        let redirect =
            build_redirect_request(&req, StatusCode::MOVED_PERMANENTLY, "https://example.com/b")
                .unwrap();

        assert_eq!(*redirect.method(), Method::GET);
        assert!(redirect.body().is_empty());
        assert!(redirect.headers().get("content-length").is_none());
        assert!(redirect.headers().get("content-type").is_none());
        assert!(redirect.headers().get("transfer-encoding").is_none());
    }

    #[test]
    fn build_redirect_307_post_preserves_body_headers() {
        let mut req = Request::new(Method::POST, Url::parse("https://example.com/a").unwrap());
        req.set_body(RequestBody::from(Bytes::from("payload")));
        req.headers_mut().insert("content-length", "7").unwrap();
        req.headers_mut()
            .insert("content-type", "text/plain")
            .unwrap();

        let redirect = build_redirect_request(
            &req,
            StatusCode::TEMPORARY_REDIRECT,
            "https://example.com/b",
        )
        .unwrap();

        assert_eq!(*redirect.method(), Method::POST);
        match redirect.body() {
            RequestBody::Bytes(b) => assert_eq!(b, "payload"),
            _ => panic!("expected bytes body"),
        }
        assert!(redirect.headers().get("content-length").is_some());
        assert!(redirect.headers().get("content-type").is_some());
    }

    #[test]
    fn build_redirect_relative_url() {
        let req = Request::new(Method::GET, Url::parse("https://example.com/a/b").unwrap());

        let redirect = build_redirect_request(&req, StatusCode::FOUND, "/c/d").unwrap();

        assert_eq!(redirect.url().as_str(), "https://example.com/c/d");
    }

    #[test]
    fn build_redirect_scheme_relative_url() {
        let req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());

        let redirect = build_redirect_request(&req, StatusCode::FOUND, "//other.com/b").unwrap();

        assert_eq!(redirect.url().as_str(), "https://other.com/b");
    }

    #[test]
    fn build_redirect_rejects_userinfo() {
        let req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());
        let error =
            build_redirect_request(&req, StatusCode::FOUND, "https://user:pass@example.com/b")
                .unwrap_err();
        assert!(matches!(error, Error::InvalidRedirectLocation(_)));
    }

    #[test]
    fn build_redirect_unsupported_scheme_errors() {
        let req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());

        let err = build_redirect_request(&req, StatusCode::FOUND, "ftp://example.com/b");
        assert!(err.is_err());
    }

    #[test]
    fn build_redirect_does_not_preserve_original_version() {
        let mut req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());
        req.set_version(http::Version::HTTP_2);

        let redirect =
            build_redirect_request(&req, StatusCode::FOUND, "https://example.com/b").unwrap();

        assert_ne!(redirect.version(), http::Version::HTTP_2);
        assert_eq!(redirect.version(), http::Version::HTTP_11);
    }

    #[test]
    fn build_redirect_empty_body_preserved() {
        let req = Request::new(Method::POST, Url::parse("https://example.com/a").unwrap());

        let redirect = build_redirect_request(
            &req,
            StatusCode::TEMPORARY_REDIRECT,
            "https://example.com/b",
        )
        .unwrap();

        assert_eq!(*redirect.method(), Method::POST);
        assert!(redirect.body().is_empty());
    }

    #[test]
    fn redirect_policy_default() {
        let policy = RedirectPolicy::default();
        assert!(!policy.follow);
        assert_eq!(policy.max_redirects, 20);
        assert_eq!(policy.downgrade, RedirectDowngradePolicy::Allow);
    }

    #[test]
    fn redirect_policy_new() {
        let policy = RedirectPolicy::new(true, 5);
        assert!(policy.follow);
        assert_eq!(policy.max_redirects, 5);
        assert_eq!(policy.downgrade, RedirectDowngradePolicy::Allow);
    }

    #[test]
    fn redirect_policy_strict_denies_downgrade() {
        let policy = RedirectPolicy::strict(10);
        assert!(policy.follow);
        assert_eq!(policy.max_redirects, 10);
        assert_eq!(policy.downgrade, RedirectDowngradePolicy::Deny);
    }

    #[test]
    fn redirect_policy_with_downgrade() {
        let policy = RedirectPolicy::new(true, 5).with_downgrade(RedirectDowngradePolicy::Deny);
        assert_eq!(policy.downgrade, RedirectDowngradePolicy::Deny);
    }

    #[test]
    fn is_https_downgrade_detects_scheme_change() {
        let https = Url::parse("https://example.com/a").unwrap();
        let https_other = Url::parse("https://other.com/b").unwrap();
        let http = Url::parse("http://example.com/b").unwrap();
        let http_origin = Url::parse("http://example.com/a").unwrap();

        assert!(is_https_downgrade(&https, &http));
        assert!(!is_https_downgrade(&https, &https_other));
        assert!(!is_https_downgrade(&http_origin, &http));
        assert!(!is_https_downgrade(&http_origin, &https));
    }

    #[test]
    fn strict_policy_allows_https_to_https() {
        let policy = RedirectPolicy::strict(5);
        let from = Url::parse("https://example.com/a").unwrap();
        let to = Url::parse("https://other.com/b").unwrap();
        assert!(policy.check_downgrade(&from, &to).is_ok());
    }

    #[test]
    fn strict_policy_allows_relative_https_equivalent() {
        let policy = RedirectPolicy::strict(5);
        let req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());
        let redirect =
            build_redirect_request_with_redirect_policy(&req, StatusCode::FOUND, "/b/c", &policy)
                .expect("relative redirect from https must succeed under Deny");
        assert_eq!(redirect.url().as_str(), "https://example.com/b/c");
    }

    #[test]
    fn strict_policy_allows_scheme_relative_https() {
        let policy = RedirectPolicy::strict(5);
        let req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());
        let redirect = build_redirect_request_with_redirect_policy(
            &req,
            StatusCode::FOUND,
            "//other.com/b",
            &policy,
        )
        .expect("scheme-relative redirect from https resolves to https");
        assert_eq!(redirect.url().as_str(), "https://other.com/b");
    }

    #[test]
    fn strict_policy_rejects_https_to_http() {
        let policy = RedirectPolicy::strict(5);
        let from = Url::parse("https://example.com/a").unwrap();
        let to = Url::parse("http://example.com/b").unwrap();
        let err = policy.check_downgrade(&from, &to).unwrap_err();
        assert!(matches!(err, Error::InvalidRedirectLocation(_)));
        assert_eq!(err.kind(), "invalid_redirect_location");
    }

    #[test]
    fn compat_policy_allows_https_to_http() {
        let policy = RedirectPolicy::new(true, 5);
        let req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());
        let redirect = build_redirect_request_with_redirect_policy(
            &req,
            StatusCode::FOUND,
            "http://example.com/b",
            &policy,
        )
        .expect("compat policy must allow downgrade");
        assert_eq!(redirect.url().scheme(), "http");
    }

    #[test]
    fn compat_build_redirect_request_allows_downgrade() {
        let req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());
        let redirect = build_redirect_request(&req, StatusCode::FOUND, "http://example.com/b")
            .expect("compat entry point allows downgrade");
        assert_eq!(redirect.url().scheme(), "http");
    }

    #[test]
    fn strict_build_redirect_rejects_downgrade_before_dispatch() {
        let policy = RedirectPolicy::strict(5);
        let req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());
        let err = build_redirect_request_with_redirect_policy(
            &req,
            StatusCode::FOUND,
            "http://example.com/b",
            &policy,
        )
        .unwrap_err();
        assert!(matches!(err, Error::InvalidRedirectLocation(_)));
    }

    #[test]
    fn strict_multi_hop_chain_rejects_on_downgrade_hop() {
        let policy = RedirectPolicy::strict(5);
        let first = Request::new(Method::GET, Url::parse("https://a.example/1").unwrap());
        let second = build_redirect_request_with_redirect_policy(
            &first,
            StatusCode::FOUND,
            "https://b.example/2",
            &policy,
        )
        .expect("https -> https hop succeeds");
        assert_eq!(second.url().as_str(), "https://b.example/2");

        let err = build_redirect_request_with_redirect_policy(
            &second,
            StatusCode::FOUND,
            "http://c.example/3",
            &policy,
        )
        .unwrap_err();
        assert!(matches!(err, Error::InvalidRedirectLocation(_)));
    }

    #[test]
    fn strict_cross_origin_https_preserves_header_stripping() {
        let policy = RedirectPolicy::strict(5);
        let mut req = Request::new(Method::GET, Url::parse("https://example.com/a").unwrap());
        req.headers_mut()
            .insert("authorization", "Bearer tok")
            .unwrap();
        req.headers_mut().insert("cookie", "session=abc").unwrap();
        req.headers_mut().insert("x-custom", "keep").unwrap();

        let redirect = build_redirect_request_with_redirect_policy(
            &req,
            StatusCode::FOUND,
            "https://other.com/b",
            &policy,
        )
        .expect("allowed cross-origin https redirect succeeds");

        assert!(redirect.headers().get("authorization").is_none());
        assert!(redirect.headers().get("cookie").is_none());
        assert!(redirect.headers().get("x-custom").is_some());
    }

    proptest::proptest! {
        #[test]
        fn redirect_method_preserves_non_post_on_301_302(method in "[A-Z]{3,7}") {
            use http::Method;
            let m = Method::from_bytes(method.as_bytes());
            if let Ok(m) = m {
                if m != Method::POST {
                    prop_assert_eq!(redirect_method(StatusCode::MOVED_PERMANENTLY, &m), m.clone());
                    prop_assert_eq!(redirect_method(StatusCode::FOUND, &m), m);
                }
            }
        }

        #[test]
        #[allow(
            clippy::if_not_else,
            reason = "the 303 rule is asserted as the two cases the rule distinguishes, and rewriting the HEAD case as a negation would hide it"
        )]
        fn redirect_method_303_always_get(method in "[A-Z]{3,7}") {
            use http::Method;
            let m = Method::from_bytes(method.as_bytes());
            if let Ok(m) = m {
                if m != Method::HEAD {
                    prop_assert_eq!(redirect_method(StatusCode::SEE_OTHER, &m), Method::GET);
                } else {
                    prop_assert_eq!(redirect_method(StatusCode::SEE_OTHER, &m), Method::HEAD);
                }
            }
        }

        #[test]
        fn drops_body_consistent_with_redirect_method(status in "[3][012378][1234567890]", method in "[A-Z]{3,7}") {
            use http::Method;
            let s = StatusCode::from_bytes(status.as_bytes());
            let m = Method::from_bytes(method.as_bytes());
            if let (Ok(s), Ok(m)) = (s, m) {
                let new_method = redirect_method(s, &m);
                let drops = drops_body_on_redirect(s, &m);
                let expected = if s.as_u16() == 303 {
                    m != Method::HEAD
                } else {
                    m == Method::POST && new_method == Method::GET
                };
                prop_assert_eq!(drops, expected);
            }
        }

        #[test]
        fn is_redirect_status_only_matches_3xx(status in 100u16..600) {
            let s = StatusCode::from_u16(status);
            if let Ok(s) = s {
                let is_redirect = is_redirect_status(s);
                let expected = matches!(status, 301 | 302 | 303 | 307 | 308);
                prop_assert_eq!(is_redirect, expected);
            }
        }
    }
}
