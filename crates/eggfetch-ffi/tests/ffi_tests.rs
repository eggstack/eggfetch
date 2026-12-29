#![allow(
    missing_docs,
    dead_code,
    unused_mut,
    clippy::large_futures,
    clippy::missing_panics_doc,
    clippy::redundant_closure_for_method_calls,
    clippy::inefficient_to_string,
    clippy::manual_let_else,
    clippy::single_char_pattern,
    clippy::match_same_arms,
    clippy::needless_borrow,
    clippy::trim_split_whitespace,
    clippy::too_many_lines,
    clippy::unused_self,
    clippy::items_after_statements,
    clippy::expect_fun_call,
    clippy::len_zero,
    clippy::unnecessary_debug_formatting,
    clippy::format_push_string,
    clippy::new_without_default,
    clippy::map_unwrap_or
)]
//! Integration tests for the eggfetch FFI crate.

use std::ffi::CString;
use std::ptr;

#[test]
fn client_new_and_free() {
    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        assert!(!client.is_null());
        eggfetch_ffi::eggfetch_client_free(client);
        eggfetch_ffi::eggfetch_client_free(ptr::null_mut());
    }
}

#[test]
fn request_header_and_query() {
    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let url = CString::new("http://example.com/test").unwrap();
        let req = eggfetch_ffi::eggfetch_client_get(client, url.as_ptr());
        assert!(!req.is_null());

        let name = CString::new("X-Custom").unwrap();
        let value = CString::new("test-value").unwrap();
        assert_eq!(
            eggfetch_ffi::eggfetch_request_header(req, name.as_ptr(), value.as_ptr()),
            0
        );

        let qkey = CString::new("key").unwrap();
        let qval = CString::new("val").unwrap();
        assert_eq!(
            eggfetch_ffi::eggfetch_request_query(req, qkey.as_ptr(), qval.as_ptr()),
            0
        );

        eggfetch_ffi::eggfetch_request_free(req);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn request_body_str() {
    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let url = CString::new("http://example.com/post").unwrap();
        let req = eggfetch_ffi::eggfetch_client_post(client, url.as_ptr());
        assert!(!req.is_null());

        let body = CString::new("hello world").unwrap();
        assert_eq!(
            eggfetch_ffi::eggfetch_request_body_str(req, body.as_ptr()),
            0
        );

        eggfetch_ffi::eggfetch_request_free(req);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn request_body_bytes() {
    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let url = CString::new("http://example.com/post").unwrap();
        let req = eggfetch_ffi::eggfetch_client_post(client, url.as_ptr());
        assert!(!req.is_null());

        let data = b"binary data";
        assert_eq!(
            eggfetch_ffi::eggfetch_request_body(req, data.as_ptr(), data.len()),
            0
        );

        eggfetch_ffi::eggfetch_request_free(req);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn null_safety() {
    unsafe {
        let url = CString::new("http://example.com").unwrap();
        let req = eggfetch_ffi::eggfetch_client_get(ptr::null(), url.as_ptr());
        assert!(req.is_null());

        let client = eggfetch_ffi::eggfetch_client_new();
        let req = eggfetch_ffi::eggfetch_client_get(client, ptr::null());
        assert!(req.is_null());

        let req = eggfetch_ffi::eggfetch_client_request(client, ptr::null(), url.as_ptr());
        assert!(req.is_null());

        let req = eggfetch_ffi::eggfetch_client_get(client, url.as_ptr());
        let mut err: *mut eggfetch_ffi::ErrorHandle = ptr::null_mut();
        let resp = eggfetch_ffi::eggfetch_client_send(ptr::null(), req, &raw mut err);
        assert!(resp.is_null());
        assert!(!err.is_null());
        eggfetch_ffi::eggfetch_error_free(err);

        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn error_handle() {
    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let url = CString::new("http://invalid.example.test:99999/nope").unwrap();
        let req = eggfetch_ffi::eggfetch_client_get(client, url.as_ptr());
        let mut err: *mut eggfetch_ffi::ErrorHandle = ptr::null_mut();
        let resp = eggfetch_ffi::eggfetch_client_send(client, req, &raw mut err);

        if resp.is_null() {
            assert!(!err.is_null());
            assert_eq!(eggfetch_ffi::eggfetch_error_is_error(err), 1);

            let kind = eggfetch_ffi::eggfetch_error_kind(err);
            assert!(!kind.is_null());
            eggfetch_ffi::eggfetch_string_free(kind);

            let msg = eggfetch_ffi::eggfetch_error_message(err);
            assert!(!msg.is_null());
            eggfetch_ffi::eggfetch_string_free(msg);

            eggfetch_ffi::eggfetch_error_free(err);
        } else {
            eggfetch_ffi::eggfetch_response_free(resp);
        }

        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn error_is_error_null() {
    unsafe {
        assert_eq!(eggfetch_ffi::eggfetch_error_is_error(ptr::null()), 0);
    }
}

#[test]
fn response_null_safety() {
    unsafe {
        assert_eq!(eggfetch_ffi::eggfetch_response_status(ptr::null()), 0);
        assert!(eggfetch_ffi::eggfetch_response_url(ptr::null()).is_null());
        assert_eq!(eggfetch_ffi::eggfetch_response_header_count(ptr::null()), 0);
        assert_eq!(eggfetch_ffi::eggfetch_response_is_success(ptr::null()), 0);
    }
}

#[test]
fn convenience_methods() {
    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let url = CString::new("http://example.com").unwrap();
        let methods: Vec<unsafe extern "C" fn(_, _) -> _> = vec![
            eggfetch_ffi::eggfetch_client_get,
            eggfetch_ffi::eggfetch_client_post,
            eggfetch_ffi::eggfetch_client_put,
            eggfetch_ffi::eggfetch_client_patch,
            eggfetch_ffi::eggfetch_client_delete,
            eggfetch_ffi::eggfetch_client_head,
            eggfetch_ffi::eggfetch_client_options,
        ];

        for method_fn in methods {
            let req = method_fn(client, url.as_ptr());
            assert!(!req.is_null());
            eggfetch_ffi::eggfetch_request_free(req);
        }

        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn string_free_null() {
    unsafe {
        eggfetch_ffi::eggfetch_string_free(ptr::null_mut());
    }
}

#[test]
fn full_request_response() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let _server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let mut buf = vec![0u8; 4096];
        let _n = stream.read(&mut buf).unwrap();

        let response_body = b"Hello, FFI!";
        let header = format!(
            "HTTP/1.1 200 OK\r\n\
             Content-Type: text/plain\r\n\
             X-Test: hello\r\n\
             Content-Length: {}\r\n\
             Connection: close\r\n\
             \r\n",
            response_body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(response_body);
        let _ = stream.flush();
    });

    let url = format!("http://{addr}/test");
    let url_c = CString::new(url).unwrap();

    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let req = eggfetch_ffi::eggfetch_client_get(client, url_c.as_ptr());
        assert!(!req.is_null());

        let mut err: *mut eggfetch_ffi::ErrorHandle = ptr::null_mut();
        let resp = eggfetch_ffi::eggfetch_client_send(client, req, &raw mut err);

        if resp.is_null() {
            let err_msg = if err.is_null() {
                "no error".to_owned()
            } else {
                let msg = eggfetch_ffi::eggfetch_error_message(err);
                let s = if msg.is_null() {
                    "?".to_owned()
                } else {
                    std::ffi::CStr::from_ptr(msg).to_string_lossy().into_owned()
                };
                eggfetch_ffi::eggfetch_string_free(msg);
                eggfetch_ffi::eggfetch_error_free(err);
                s
            };
            panic!("request returned null: err={err_msg}");
        }

        assert_eq!(eggfetch_ffi::eggfetch_response_status(resp), 200);
        assert_eq!(eggfetch_ffi::eggfetch_response_is_success(resp), 1);

        let header_count = eggfetch_ffi::eggfetch_response_header_count(resp);
        assert!(header_count >= 2);

        let mut found_test = false;
        for i in 0..header_count {
            let mut name: *mut std::os::raw::c_char = ptr::null_mut();
            let mut value: *mut std::os::raw::c_char = ptr::null_mut();
            let rc = eggfetch_ffi::eggfetch_response_header(resp, i, &raw mut name, &raw mut value);
            assert_eq!(rc, 0);
            let name_str = CString::from_raw(name).into_string().unwrap();
            let value_str = CString::from_raw(value).into_string().unwrap();
            if name_str.eq_ignore_ascii_case("x-test") {
                assert_eq!(value_str, "hello");
                found_test = true;
            }
        }
        assert!(found_test, "should find X-Test header");

        eggfetch_ffi::eggfetch_response_free(resp);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

/// Helper: start a local TCP server that reads one request and responds
/// with the given body. Returns the bound address.
fn start_echo_server(response_body: &[u8]) -> std::net::SocketAddr {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let body = response_body.to_vec();

    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let mut buf = vec![0u8; 4096];
        let _ = stream.read(&mut buf).unwrap();

        let header = format!(
            "HTTP/1.1 200 OK\r\n\
             Content-Type: text/plain\r\n\
             Content-Length: {}\r\n\
             Connection: close\r\n\
             \r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(&body);
        let _ = stream.flush();
    });

    addr
}

/// Helper: start a local TCP server that responds with chunked transfer encoding.
fn start_chunked_server() -> std::net::SocketAddr {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let mut buf = vec![0u8; 4096];
        let _ = stream.read(&mut buf).unwrap();

        let response = "\
            HTTP/1.1 200 OK\r\n\
            Content-Type: text/plain\r\n\
            Transfer-Encoding: chunked\r\n\
            Connection: close\r\n\
            \r\n\
            5\r\n\
            Hello\r\n\
            6\r\n\
            , worl\r\n\
            2\r\n\
            d!\r\n\
            0\r\n\
            \r\n";
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    });

    addr
}

#[test]
fn client_builder_lifecycle() {
    unsafe {
        let builder = eggfetch_ffi::eggfetch_client_builder_new();
        assert!(!builder.is_null());

        let client = eggfetch_ffi::eggfetch_client_builder_build(builder);
        assert!(!client.is_null());
        eggfetch_ffi::eggfetch_client_builder_free(builder);

        eggfetch_ffi::eggfetch_client_free(client);
        eggfetch_ffi::eggfetch_client_builder_free(ptr::null_mut());
    }
}

#[test]
fn client_builder_timeout() {
    unsafe {
        let builder = eggfetch_ffi::eggfetch_client_builder_new();
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_timeout(builder, 30),
            0
        );
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_connect_timeout(builder, 5),
            0
        );
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_read_timeout(builder, 10),
            0
        );
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_write_timeout(builder, 10),
            0
        );

        let client = eggfetch_ffi::eggfetch_client_builder_build(builder);
        assert!(!client.is_null());
        eggfetch_ffi::eggfetch_client_builder_free(builder);

        let url = CString::new("http://example.com").unwrap();
        let req = eggfetch_ffi::eggfetch_client_get(client, url.as_ptr());
        assert!(!req.is_null());
        eggfetch_ffi::eggfetch_request_free(req);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn client_builder_redirects() {
    unsafe {
        let builder = eggfetch_ffi::eggfetch_client_builder_new();
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_follow_redirects(builder, 1),
            0
        );
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_max_redirects(builder, 10),
            0
        );

        let client = eggfetch_ffi::eggfetch_client_builder_build(builder);
        assert!(!client.is_null());
        eggfetch_ffi::eggfetch_client_builder_free(builder);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn client_builder_user_agent() {
    unsafe {
        let builder = eggfetch_ffi::eggfetch_client_builder_new();
        let agent = CString::new("eggfetch-ffi/0.1").unwrap();
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_user_agent(builder, agent.as_ptr()),
            0
        );

        let client = eggfetch_ffi::eggfetch_client_builder_build(builder);
        assert!(!client.is_null());
        eggfetch_ffi::eggfetch_client_builder_free(builder);

        let url = CString::new("http://example.com").unwrap();
        let req = eggfetch_ffi::eggfetch_client_get(client, url.as_ptr());
        assert!(!req.is_null());
        eggfetch_ffi::eggfetch_request_free(req);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn client_builder_http_version() {
    unsafe {
        let builder = eggfetch_ffi::eggfetch_client_builder_new();
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_http_version(builder, 0),
            0
        );
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_http_version(builder, 2),
            0
        );
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_http_version(builder, -1),
            -1
        );

        let client = eggfetch_ffi::eggfetch_client_builder_build(builder);
        assert!(!client.is_null());
        eggfetch_ffi::eggfetch_client_builder_free(builder);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn client_builder_decompression() {
    unsafe {
        let builder = eggfetch_ffi::eggfetch_client_builder_new();
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_automatic_decompression(builder, 1),
            0
        );
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_max_decoded_body_size(builder, 1024 * 1024),
            0
        );
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_max_decompression_ratio(builder, 20.0),
            0
        );

        let client = eggfetch_ffi::eggfetch_client_builder_build(builder);
        assert!(!client.is_null());
        eggfetch_ffi::eggfetch_client_builder_free(builder);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn client_builder_invalid_decompression_ratio_keeps_builder_usable() {
    unsafe {
        let builder = eggfetch_ffi::eggfetch_client_builder_new();
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                eggfetch_ffi::eggfetch_client_builder_max_decompression_ratio(builder, bad),
                -1,
                "ratio {bad} must be rejected"
            );
        }
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_max_decompression_ratio(builder, 20.0),
            0
        );
        let client = eggfetch_ffi::eggfetch_client_builder_build(builder);
        assert!(
            !client.is_null(),
            "builder must remain usable after invalid ratios"
        );
        eggfetch_ffi::eggfetch_client_builder_free(builder);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn client_builder_pool() {
    unsafe {
        let builder = eggfetch_ffi::eggfetch_client_builder_new();
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_max_idle_connections(builder, 100),
            0
        );
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_max_idle_connections_per_host(builder, 10),
            0
        );

        let client = eggfetch_ffi::eggfetch_client_builder_build(builder);
        assert!(!client.is_null());
        eggfetch_ffi::eggfetch_client_builder_free(builder);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn client_builder_double_build_returns_null_and_keeps_handle_freeable() {
    unsafe {
        let builder = eggfetch_ffi::eggfetch_client_builder_new();

        let client = eggfetch_ffi::eggfetch_client_builder_build(builder);
        assert!(!client.is_null());
        eggfetch_ffi::eggfetch_client_free(client);

        // The builder handle stays valid after a build: a second build
        // returns null (programmer error) without dangling, and the
        // handle is released by exactly one builder_free.
        assert!(eggfetch_ffi::eggfetch_client_builder_build(builder).is_null());
        eggfetch_ffi::eggfetch_client_builder_free(builder);
    }
}

#[test]
fn client_builder_insecure_tls() {
    unsafe {
        let builder = eggfetch_ffi::eggfetch_client_builder_new();
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_danger_accept_invalid_certs(builder, 1),
            0
        );

        let client = eggfetch_ffi::eggfetch_client_builder_build(builder);
        assert!(!client.is_null());
        eggfetch_ffi::eggfetch_client_builder_free(builder);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn client_builder_auth() {
    unsafe {
        let builder = eggfetch_ffi::eggfetch_client_builder_new();
        let user = CString::new("admin").unwrap();
        let pass = CString::new("secret").unwrap();
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_basic_auth(builder, user.as_ptr(), pass.as_ptr()),
            0
        );

        let builder2 = eggfetch_ffi::eggfetch_client_builder_new();
        let token = CString::new("my-token").unwrap();
        assert_eq!(
            eggfetch_ffi::eggfetch_client_builder_bearer_auth(builder2, token.as_ptr()),
            0
        );

        let client = eggfetch_ffi::eggfetch_client_builder_build(builder);
        assert!(!client.is_null());
        eggfetch_ffi::eggfetch_client_builder_free(builder);
        eggfetch_ffi::eggfetch_client_free(client);

        let client2 = eggfetch_ffi::eggfetch_client_builder_build(builder2);
        assert!(!client2.is_null());
        eggfetch_ffi::eggfetch_client_builder_free(builder2);
        eggfetch_ffi::eggfetch_client_free(client2);
    }
}

#[test]
fn request_per_request_timeout() {
    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let url = CString::new("http://example.com").unwrap();
        let req = eggfetch_ffi::eggfetch_client_get(client, url.as_ptr());
        assert!(!req.is_null());

        assert_eq!(eggfetch_ffi::eggfetch_request_timeout(req, 5), 0);

        eggfetch_ffi::eggfetch_request_free(req);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn request_per_request_auth() {
    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let url = CString::new("http://example.com").unwrap();

        let req1 = eggfetch_ffi::eggfetch_client_get(client, url.as_ptr());
        let user = CString::new("user").unwrap();
        let pass = CString::new("pass").unwrap();
        assert_eq!(
            eggfetch_ffi::eggfetch_request_auth_basic(req1, user.as_ptr(), pass.as_ptr()),
            0
        );
        eggfetch_ffi::eggfetch_request_free(req1);

        let req2 = eggfetch_ffi::eggfetch_client_get(client, url.as_ptr());
        let token = CString::new("tok").unwrap();
        assert_eq!(
            eggfetch_ffi::eggfetch_request_auth_bearer(req2, token.as_ptr()),
            0
        );
        eggfetch_ffi::eggfetch_request_free(req2);

        let req3 = eggfetch_ffi::eggfetch_client_get(client, url.as_ptr());
        assert_eq!(eggfetch_ffi::eggfetch_request_without_auth(req3), 0);
        eggfetch_ffi::eggfetch_request_free(req3);

        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn request_decompress_and_redirect() {
    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let url = CString::new("http://example.com").unwrap();
        let req = eggfetch_ffi::eggfetch_client_get(client, url.as_ptr());

        assert_eq!(eggfetch_ffi::eggfetch_request_decompress(req, 0), 0);
        assert_eq!(eggfetch_ffi::eggfetch_request_redirect_policy(req, 1, 5), 0);

        eggfetch_ffi::eggfetch_request_free(req);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn streaming_response_basic() {
    let body = b"Hello, streaming!";
    let addr = start_echo_server(body);

    let url = format!("http://{addr}/test");
    let url_c = CString::new(url).unwrap();

    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let req = eggfetch_ffi::eggfetch_client_get(client, url_c.as_ptr());
        assert!(!req.is_null());

        let mut err: *mut eggfetch_ffi::ErrorHandle = ptr::null_mut();
        let resp = eggfetch_ffi::eggfetch_client_send_streaming(client, req, &raw mut err);

        if resp.is_null() {
            let err_msg = if err.is_null() {
                "no error".to_owned()
            } else {
                let msg = eggfetch_ffi::eggfetch_error_message(err);
                let s = if msg.is_null() {
                    "?".to_owned()
                } else {
                    std::ffi::CStr::from_ptr(msg).to_string_lossy().into_owned()
                };
                eggfetch_ffi::eggfetch_string_free(msg);
                eggfetch_ffi::eggfetch_error_free(err);
                s
            };
            panic!("streaming request returned null: err={err_msg}");
        }

        assert_eq!(eggfetch_ffi::eggfetch_response_stream_status(resp), 200);

        let mut collected = Vec::new();
        loop {
            let chunk = eggfetch_ffi::eggfetch_response_stream_next(resp);
            if chunk.is_null() {
                break;
            }
            let chunk_ref = &*chunk;
            if !chunk_ref.data.is_null() && chunk_ref.len > 0 {
                let slice = std::slice::from_raw_parts(chunk_ref.data, chunk_ref.len);
                collected.extend_from_slice(slice);
            }
            eggfetch_ffi::eggfetch_stream_chunk_free(chunk);
        }

        assert_eq!(collected, body);

        eggfetch_ffi::eggfetch_response_stream_free(resp);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn streaming_response_chunked() {
    let addr = start_chunked_server();

    let url = format!("http://{addr}/test");
    let url_c = CString::new(url).unwrap();

    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let req = eggfetch_ffi::eggfetch_client_get(client, url_c.as_ptr());
        assert!(!req.is_null());

        let mut err: *mut eggfetch_ffi::ErrorHandle = ptr::null_mut();
        let resp = eggfetch_ffi::eggfetch_client_send_streaming(client, req, &raw mut err);

        if resp.is_null() {
            let err_msg = if err.is_null() {
                "no error".to_owned()
            } else {
                let msg = eggfetch_ffi::eggfetch_error_message(err);
                let s = if msg.is_null() {
                    "?".to_owned()
                } else {
                    std::ffi::CStr::from_ptr(msg).to_string_lossy().into_owned()
                };
                eggfetch_ffi::eggfetch_string_free(msg);
                eggfetch_ffi::eggfetch_error_free(err);
                s
            };
            panic!("streaming chunked request returned null: err={err_msg}");
        }

        assert_eq!(eggfetch_ffi::eggfetch_response_stream_status(resp), 200);

        let mut collected = Vec::new();
        loop {
            let chunk = eggfetch_ffi::eggfetch_response_stream_next(resp);
            if chunk.is_null() {
                break;
            }
            let chunk_ref = &*chunk;
            if !chunk_ref.data.is_null() && chunk_ref.len > 0 {
                let slice = std::slice::from_raw_parts(chunk_ref.data, chunk_ref.len);
                collected.extend_from_slice(slice);
            }
            eggfetch_ffi::eggfetch_stream_chunk_free(chunk);
        }

        assert_eq!(collected, b"Hello, world!");

        eggfetch_ffi::eggfetch_response_stream_free(resp);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn streaming_response_headers() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let _server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let mut buf = vec![0u8; 4096];
        let _ = stream.read(&mut buf).unwrap();

        let response = "\
            HTTP/1.1 200 OK\r\n\
            Content-Type: text/plain\r\n\
            X-Custom: streaming-test\r\n\
            Transfer-Encoding: chunked\r\n\
            Connection: close\r\n\
            \r\n\
            5\r\n\
            Hello\r\n\
            0\r\n\
            \r\n";
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    });

    let url = format!("http://{addr}/test");
    let url_c = CString::new(url).unwrap();

    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let req = eggfetch_ffi::eggfetch_client_get(client, url_c.as_ptr());

        let mut err: *mut eggfetch_ffi::ErrorHandle = ptr::null_mut();
        let resp = eggfetch_ffi::eggfetch_client_send_streaming(client, req, &raw mut err);

        assert!(!resp.is_null(), "streaming headers test: request failed");

        assert_eq!(eggfetch_ffi::eggfetch_response_stream_status(resp), 200);

        let header_count = eggfetch_ffi::eggfetch_response_stream_header_count(resp);
        assert!(header_count >= 2);

        let mut found_custom = false;
        for i in 0..header_count {
            let mut name: *mut std::os::raw::c_char = ptr::null_mut();
            let mut value: *mut std::os::raw::c_char = ptr::null_mut();
            let rc = eggfetch_ffi::eggfetch_response_stream_header(
                resp,
                i,
                &raw mut name,
                &raw mut value,
            );
            assert_eq!(rc, 0);
            let name_str = CString::from_raw(name).into_string().unwrap();
            let value_str = CString::from_raw(value).into_string().unwrap();
            if name_str.eq_ignore_ascii_case("x-custom") {
                assert_eq!(value_str, "streaming-test");
                found_custom = true;
            }
        }
        assert!(found_custom, "should find X-Custom header");

        // Drain the body
        while !eggfetch_ffi::eggfetch_response_stream_next(resp).is_null() {}

        eggfetch_ffi::eggfetch_response_stream_free(resp);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn streaming_cancel() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    // Server that streams slowly
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let _server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
        let mut buf = vec![0u8; 4096];
        let _ = stream.read(&mut buf).unwrap();

        let response = "\
            HTTP/1.1 200 OK\r\n\
            Content-Type: text/plain\r\n\
            Transfer-Encoding: chunked\r\n\
            Connection: close\r\n\
            \r\n\
            5\r\n\
            Hello\r\n\
            0\r\n\
            \r\n";
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    });

    let url = format!("http://{addr}/test");
    let url_c = CString::new(url).unwrap();

    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let req = eggfetch_ffi::eggfetch_client_get(client, url_c.as_ptr());

        let mut err: *mut eggfetch_ffi::ErrorHandle = ptr::null_mut();
        let resp = eggfetch_ffi::eggfetch_client_send_streaming(client, req, &raw mut err);

        assert!(!resp.is_null(), "streaming cancel test: request failed");

        // Cancel immediately
        eggfetch_ffi::eggfetch_response_stream_cancel(resp);

        // Subsequent reads should return null
        let chunk = eggfetch_ffi::eggfetch_response_stream_next(resp);
        assert!(chunk.is_null());
        // Repeated terminal reads must not overwrite the cancellation error.
        assert!(eggfetch_ffi::eggfetch_response_stream_next(resp).is_null());
        let msg = eggfetch_ffi::eggfetch_response_stream_error(resp);
        assert!(!msg.is_null(), "cancellation must stay recorded");
        let text = CString::from_raw(msg).into_string().unwrap();
        assert!(text.contains("cancelled"), "unexpected error: {text}");

        eggfetch_ffi::eggfetch_response_stream_free(resp);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn streaming_cancel_wakes_blocked_next() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    // Server that sends response headers and then goes idle: the body
    // never arrives, so a parked `next` can only be woken by `cancel`.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let server_done = Arc::new(AtomicBool::new(false));
    let server_flag = server_done.clone();
    let _server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = vec![0u8; 4096];
        let _ = stream.read(&mut buf).unwrap();
        let response = "\
            HTTP/1.1 200 OK\r\n\
            Content-Type: text/plain\r\n\
            Transfer-Encoding: chunked\r\n\
            \r\n";
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        while !server_flag.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
    });

    let url = format!("http://{addr}/idle");
    let url_c = CString::new(url).unwrap();

    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let req = eggfetch_ffi::eggfetch_client_get(client, url_c.as_ptr());

        let mut err: *mut eggfetch_ffi::ErrorHandle = ptr::null_mut();
        let resp = eggfetch_ffi::eggfetch_client_send_streaming(client, req, &raw mut err);
        assert!(!resp.is_null(), "idle-stream test: request failed");

        // Raw handle pointers are not `Send`; this cross-thread watchdog
        // scenario is exactly the invited usage the cancellation API
        // documents, so the test moves the pointer explicitly.
        #[derive(Clone, Copy)]
        struct SendPtr(*mut eggfetch_ffi::StreamingResponseHandle);
        unsafe impl Send for SendPtr {}

        // Park a reader on the idle stream in another thread.
        let resp_for_reader = SendPtr(resp);
        let reader = {
            // Bind the wrapper (not its raw-pointer field) so the move
            // closure captures the `Send` newtype.
            let handle_ptr = resp_for_reader;
            std::thread::spawn(move || {
                // Reference the wrapper as a whole so the closure
                // captures the `Send` newtype rather than its raw field.
                let handle = handle_ptr;
                let start = Instant::now();
                let chunk = eggfetch_ffi::eggfetch_response_stream_next(handle.0);
                (chunk.is_null(), start.elapsed())
            })
        };

        // Give the reader time to park, then cancel from this thread —
        // simulating a watchdog. The parked `next` must return promptly
        // instead of waiting for a chunk the idle server never sends.
        std::thread::sleep(Duration::from_millis(300));
        eggfetch_ffi::eggfetch_response_stream_cancel(resp);

        let (was_null, elapsed) = reader.join().unwrap();
        assert!(was_null, "parked next must end on cancellation");
        assert!(
            elapsed < Duration::from_secs(3),
            "cancel must wake a blocked next promptly, took {elapsed:?}"
        );

        // The failure must be distinguishable from clean EOF.
        let msg = eggfetch_ffi::eggfetch_response_stream_error(resp);
        assert!(!msg.is_null(), "cancellation must be reported via error");
        let text = CString::from_raw(msg).into_string().unwrap();
        assert!(text.contains("cancelled"), "unexpected error: {text}");

        eggfetch_ffi::eggfetch_response_stream_free(resp);
        eggfetch_ffi::eggfetch_client_free(client);
        server_done.store(true, Ordering::SeqCst);
    }
}

#[test]
fn streaming_null_safety() {
    unsafe {
        assert_eq!(
            eggfetch_ffi::eggfetch_response_stream_status(ptr::null()),
            0
        );
        assert!(eggfetch_ffi::eggfetch_response_stream_url(ptr::null()).is_null());
        assert_eq!(
            eggfetch_ffi::eggfetch_response_stream_header_count(ptr::null()),
            0
        );
        assert!(eggfetch_ffi::eggfetch_response_stream_next(ptr::null_mut()).is_null());
        assert!(eggfetch_ffi::eggfetch_response_stream_error(ptr::null()).is_null());
        eggfetch_ffi::eggfetch_response_stream_free(ptr::null_mut());
        eggfetch_ffi::eggfetch_stream_chunk_free(ptr::null_mut());
        eggfetch_ffi::eggfetch_response_stream_cancel(ptr::null_mut());
    }
}

#[test]
fn streaming_error_distinguishable_from_clean_eof() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    // Server announces more body than it sends, then slams the socket
    // shut: the client must surface a mid-stream error instead of
    // silently treating truncation as end-of-body.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let _server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let mut buf = vec![0u8; 4096];
        let _n = stream.read(&mut buf).unwrap();

        let response = "\
            HTTP/1.1 200 OK\r\n\
            Content-Type: text/plain\r\n\
            Content-Length: 100\r\n\
            \r\n\
            partial";
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        drop(stream);
    });

    let url = format!("http://{addr}/test");
    let url_c = CString::new(url).unwrap();

    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let req = eggfetch_ffi::eggfetch_client_get(client, url_c.as_ptr());

        let mut err: *mut eggfetch_ffi::ErrorHandle = ptr::null_mut();
        let resp = eggfetch_ffi::eggfetch_client_send_streaming(client, req, &raw mut err);
        assert!(!resp.is_null(), "truncated-stream test: request failed");

        let mut got_chunk = false;
        loop {
            let chunk = eggfetch_ffi::eggfetch_response_stream_next(resp);
            if chunk.is_null() {
                break;
            }
            got_chunk = true;
            eggfetch_ffi::eggfetch_stream_chunk_free(chunk);
        }
        assert!(got_chunk, "should receive the partial chunk before the cut");

        // A repeated read after the terminal error returns null without
        // replacing the recorded failure with contention.
        assert!(eggfetch_ffi::eggfetch_response_stream_next(resp).is_null());

        let error_msg = eggfetch_ffi::eggfetch_response_stream_error(resp);
        assert!(
            !error_msg.is_null(),
            "truncated stream must expose an error, not look like clean EOF"
        );
        let msg_str = std::ffi::CStr::from_ptr(error_msg)
            .to_string_lossy()
            .into_owned();
        eggfetch_ffi::eggfetch_string_free(error_msg);
        assert_ne!(msg_str, "");
        assert_ne!(msg_str, "concurrent stream read in progress");

        eggfetch_ffi::eggfetch_response_stream_free(resp);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn streaming_error_null_after_clean_eof() {
    let addr = start_echo_server(b"complete body");

    let url = format!("http://{addr}/test");
    let url_c = CString::new(url).unwrap();

    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let req = eggfetch_ffi::eggfetch_client_get(client, url_c.as_ptr());

        let mut err: *mut eggfetch_ffi::ErrorHandle = ptr::null_mut();
        let resp = eggfetch_ffi::eggfetch_client_send_streaming(client, req, &raw mut err);
        assert!(!resp.is_null());

        while !eggfetch_ffi::eggfetch_response_stream_next(resp).is_null() {}

        assert!(eggfetch_ffi::eggfetch_response_stream_next(resp).is_null());
        assert!(eggfetch_ffi::eggfetch_response_stream_error(resp).is_null());

        eggfetch_ffi::eggfetch_response_stream_free(resp);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn error_handle_message_and_kind() {
    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let url = CString::new("http://invalid.example.test:99999/nope").unwrap();
        let req = eggfetch_ffi::eggfetch_client_get(client, url.as_ptr());
        let mut err: *mut eggfetch_ffi::ErrorHandle = ptr::null_mut();
        let resp = eggfetch_ffi::eggfetch_client_send(client, req, &raw mut err);

        if resp.is_null() {
            assert!(!err.is_null());

            let kind = eggfetch_ffi::eggfetch_error_kind(err);
            assert!(!kind.is_null());
            let kind_str = CString::from_raw(kind);
            assert!(!kind_str.to_string_lossy().is_empty());

            let msg = eggfetch_ffi::eggfetch_error_message(err);
            assert!(!msg.is_null());
            let msg_str = CString::from_raw(msg);
            assert!(!msg_str.to_string_lossy().is_empty());

            eggfetch_ffi::eggfetch_error_free(err);
        } else {
            eggfetch_ffi::eggfetch_response_free(resp);
        }

        eggfetch_ffi::eggfetch_client_free(client);
    }
}

#[test]
fn response_body_text() {
    let addr = start_echo_server(b"hello text");

    let url = format!("http://{addr}/test");
    let url_c = CString::new(url).unwrap();

    unsafe {
        let client = eggfetch_ffi::eggfetch_client_new();
        let req = eggfetch_ffi::eggfetch_client_get(client, url_c.as_ptr());

        let mut err: *mut eggfetch_ffi::ErrorHandle = ptr::null_mut();
        let resp = eggfetch_ffi::eggfetch_client_send(client, req, &raw mut err);

        assert!(!resp.is_null());

        let text = eggfetch_ffi::eggfetch_response_text(resp);
        assert!(!text.is_null());
        let text_str = CString::from_raw(text);
        assert_eq!(text_str.to_string_lossy().as_ref(), "hello text");

        eggfetch_ffi::eggfetch_response_free(resp);
        eggfetch_ffi::eggfetch_client_free(client);
    }
}
