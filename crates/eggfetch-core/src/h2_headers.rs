//! Removes HTTP/2-forbidden headers from requests (RFC 9113 §8.2.2).

use crate::headers::Headers;

/// Connection-specific headers forbidden by HTTP/2.
const H2_FORBIDDEN_HEADERS: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-connection",
    "transfer-encoding",
    "upgrade",
];

/// Remove forbidden headers, retaining `TE` only when its value is `trailers`.
pub(crate) fn strip_h2_forbidden_headers(headers: &mut Headers) {
    for name in H2_FORBIDDEN_HEADERS {
        headers.remove(name);
    }

    if let Some(te_value) = headers.get("te") {
        let te_str = te_value.to_str().unwrap_or("");
        let allowed = te_str
            .split(',')
            .map(|v| v.trim().to_lowercase())
            .all(|v| v == "trailers");
        if !allowed {
            headers.remove("te");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_connection_header() {
        let mut headers = Headers::new();
        headers.insert("connection", "keep-alive").unwrap();
        strip_h2_forbidden_headers(&mut headers);
        assert!(!headers.contains("connection"));
    }

    #[test]
    fn strips_keep_alive_header() {
        let mut headers = Headers::new();
        headers.insert("keep-alive", "timeout=5").unwrap();
        strip_h2_forbidden_headers(&mut headers);
        assert!(!headers.contains("keep-alive"));
    }

    #[test]
    fn strips_proxy_connection_header() {
        let mut headers = Headers::new();
        headers.insert("proxy-connection", "keep-alive").unwrap();
        strip_h2_forbidden_headers(&mut headers);
        assert!(!headers.contains("proxy-connection"));
    }

    #[test]
    fn strips_transfer_encoding_header() {
        let mut headers = Headers::new();
        headers.insert("transfer-encoding", "chunked").unwrap();
        strip_h2_forbidden_headers(&mut headers);
        assert!(!headers.contains("transfer-encoding"));
    }

    #[test]
    fn strips_upgrade_header() {
        let mut headers = Headers::new();
        headers.insert("upgrade", "h2c").unwrap();
        strip_h2_forbidden_headers(&mut headers);
        assert!(!headers.contains("upgrade"));
    }

    #[test]
    fn strips_te_when_not_trailers() {
        let mut headers = Headers::new();
        headers.insert("te", "gzip").unwrap();
        strip_h2_forbidden_headers(&mut headers);
        assert!(!headers.contains("te"));
    }

    #[test]
    fn preserves_te_trailers() {
        let mut headers = Headers::new();
        headers.insert("te", "trailers").unwrap();
        strip_h2_forbidden_headers(&mut headers);
        assert!(headers.contains("te"));
    }

    #[test]
    fn preserves_normal_headers() {
        let mut headers = Headers::new();
        headers.insert("content-type", "application/json").unwrap();
        headers.insert("accept", "*/*").unwrap();
        strip_h2_forbidden_headers(&mut headers);
        assert!(headers.contains("content-type"));
        assert!(headers.contains("accept"));
    }

    #[test]
    fn no_op_on_empty_headers() {
        let mut headers = Headers::new();
        strip_h2_forbidden_headers(&mut headers);
        assert!(headers.is_empty());
    }
}
