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
//! Local TCP server for connection and streaming tests.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Configuration for a test server.
pub struct TestServerConfig {
    /// Whether responses close the connection.
    pub close_connection: bool,
    /// Response delay in milliseconds.
    pub response_delay_ms: u64,
    /// Whether to consume request bodies.
    pub consume_body: bool,
    /// Optional response body; defaults to `OK`.
    pub response_body: Option<Vec<u8>>,
    /// Whether to use chunked transfer encoding.
    pub chunked: bool,
    /// Delay between chunks in milliseconds.
    pub chunk_delay_ms: u64,
    /// Number of chunks sent before the optional stall.
    pub chunk_stall_after: Option<usize>,
    /// Stall duration in milliseconds.
    pub chunk_stall_ms: u64,
    /// Optional redirect status and `Location` value.
    pub redirect: Option<(u16, String)>,
}

impl Default for TestServerConfig {
    fn default() -> Self {
        Self {
            close_connection: false,
            response_delay_ms: 0,
            consume_body: true,
            response_body: None,
            chunked: false,
            chunk_delay_ms: 0,
            chunk_stall_after: None,
            chunk_stall_ms: 0,
            redirect: None,
        }
    }
}

/// A running local TCP test server.
pub struct TestServer {
    port: u16,
    #[allow(dead_code)]
    connections_accepted: Arc<AtomicUsize>,
    #[allow(dead_code)]
    requests_served: Arc<AtomicUsize>,
    #[allow(dead_code)]
    open_connections: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl TestServer {
    /// Starts a server on a random port.
    ///
    /// # Panics
    /// Panics if binding fails.
    pub fn start(config: &TestServerConfig) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("failed to bind");
        let port = listener.local_addr().unwrap().port();
        let connections_accepted = Arc::new(AtomicUsize::new(0));
        let requests_served = Arc::new(AtomicUsize::new(0));
        let open_connections = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));

        let ca = connections_accepted.clone();
        let rs = requests_served.clone();
        let oc = open_connections.clone();
        let sd = shutdown.clone();
        let close = config.close_connection;
        let delay = config.response_delay_ms;
        let consume = config.consume_body;
        let resp_body = config.response_body.clone();
        let chunked = config.chunked;
        let chunk_delay = config.chunk_delay_ms;
        let chunk_stall_after = config.chunk_stall_after;
        let chunk_stall_ms = config.chunk_stall_ms;
        let redirect = config.redirect.clone();

        let handle = thread::spawn(move || {
            while !sd.load(Ordering::Relaxed) {
                if let Ok((stream, _)) = listener.accept() {
                    ca.fetch_add(1, Ordering::SeqCst);
                    oc.fetch_add(1, Ordering::SeqCst);
                    let rs = rs.clone();
                    let oc = oc.clone();
                    let conn_config = ConnectionConfig {
                        close_connection: close,
                        response_delay_ms: delay,
                        consume_body: consume,
                        response_body: resp_body.clone(),
                        chunked,
                        chunk_delay_ms: chunk_delay,
                        redirect: redirect.clone(),
                    };
                    thread::spawn(move || {
                        handle_connection(
                            stream,
                            &conn_config,
                            chunk_stall_after,
                            chunk_stall_ms,
                            &rs,
                        );
                        oc.fetch_sub(1, Ordering::SeqCst);
                    });
                } else if sd.load(Ordering::Relaxed) {
                    break;
                } else {
                    thread::sleep(Duration::from_millis(10));
                }
            }
        });

        Self {
            port,
            connections_accepted,
            requests_served,
            open_connections,
            shutdown,
            handle: Some(handle),
        }
    }

    /// Returns the listening port.
    #[allow(dead_code)]
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Returns the server's base URL.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    /// Returns the accepted connection count.
    #[allow(dead_code)]
    #[must_use]
    pub fn connections_accepted(&self) -> usize {
        self.connections_accepted.load(Ordering::SeqCst)
    }

    /// Returns the number of requests served.
    #[allow(dead_code)]
    #[must_use]
    pub fn requests_served(&self) -> usize {
        self.requests_served.load(Ordering::SeqCst)
    }

    /// Returns the number of open connections.
    #[allow(dead_code)]
    #[must_use]
    pub fn open_connections(&self) -> usize {
        self.open_connections.load(Ordering::SeqCst)
    }

    /// Shuts down the server and waits for its accept loop.
    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn send_redirect(
    stream: &mut std::net::TcpStream,
    status: u16,
    location: &str,
    close_connection: bool,
) -> bool {
    let status_text = match status {
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        _ => "Redirect",
    };
    let conn = if close_connection {
        "close"
    } else {
        "keep-alive"
    };
    let response = format!(
        "HTTP/1.1 {status} {status_text}\r\nLocation: {location}\r\n\
         Connection: {conn}\r\nContent-Length: 0\r\n\r\n"
    );
    if stream.write_all(response.as_bytes()).is_err() {
        return false;
    }
    if stream.flush().is_err() {
        return false;
    }
    if close_connection {
        let _ = stream.shutdown(std::net::Shutdown::Both);
        false
    } else {
        true
    }
}

fn send_chunked(
    stream: &mut std::net::TcpStream,
    body: &[u8],
    conn: &str,
    chunk_delay_ms: u64,
    chunk_stall_after: Option<usize>,
    chunk_stall_ms: u64,
) -> bool {
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\
         Connection: {conn}\r\nTransfer-Encoding: chunked\r\n\r\n"
    );
    if stream.write_all(header.as_bytes()).is_err() {
        return false;
    }
    let chunk_size = 3;
    for (chunks_sent, chunk) in body.chunks(chunk_size).enumerate() {
        if chunk_delay_ms > 0 {
            thread::sleep(Duration::from_millis(chunk_delay_ms));
        }
        if let Some(stall_after) = chunk_stall_after {
            if chunks_sent == stall_after && chunk_stall_ms > 0 {
                thread::sleep(Duration::from_millis(chunk_stall_ms));
            }
        }
        if stream
            .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
            .is_err()
        {
            return false;
        }
        if stream.write_all(chunk).is_err() {
            return false;
        }
        if stream.write_all(b"\r\n").is_err() {
            return false;
        }
    }
    stream.write_all(b"0\r\n\r\n").is_ok() && stream.flush().is_ok()
}

fn send_normal(stream: &mut std::net::TcpStream, body: &[u8], conn: &str) -> bool {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\
         Connection: {conn}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(response.as_bytes()).is_ok()
        && stream.write_all(body).is_ok()
        && stream.flush().is_ok()
}

fn handle_connection(
    stream: std::net::TcpStream,
    config: &ConnectionConfig,
    chunk_stall_after: Option<usize>,
    chunk_stall_ms: u64,
    requests_served: &Arc<AtomicUsize>,
) {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(5))).ok();

    let mut reader = BufReader::new(stream);

    loop {
        let mut rl = String::new();
        match reader.read_line(&mut rl) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if rl.trim().is_empty() {
            break;
        }

        let mut content_length: usize = 0;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                break;
            }
            let lower = line.to_lowercase();
            if lower.starts_with("content-length:") {
                if let Some(val) = line.split(':').nth(1) {
                    content_length = val.trim().parse().unwrap_or(0);
                }
            }
        }

        if config.consume_body && content_length > 0 {
            let mut body = vec![0u8; content_length];
            let mut total = 0usize;
            while total < content_length {
                match std::io::Read::read(&mut reader, &mut body[total..]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => total += n,
                }
            }
        }

        requests_served.fetch_add(1, Ordering::SeqCst);

        if config.response_delay_ms > 0 {
            thread::sleep(Duration::from_millis(config.response_delay_ms));
        }

        let stream = reader.get_mut();

        if let Some((status, ref location)) = config.redirect {
            if !send_redirect(stream, status, location, config.close_connection) {
                break;
            }
            continue;
        }

        let body = config.response_body.as_deref().unwrap_or(b"OK");
        let conn = if config.close_connection {
            "close"
        } else {
            "keep-alive"
        };

        let ok = if config.chunked {
            send_chunked(
                stream,
                body,
                conn,
                config.chunk_delay_ms,
                chunk_stall_after,
                chunk_stall_ms,
            )
        } else {
            send_normal(stream, body, conn)
        };

        if !ok || config.close_connection {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            break;
        }
    }
}

struct ConnectionConfig {
    close_connection: bool,
    response_delay_ms: u64,
    consume_body: bool,
    response_body: Option<Vec<u8>>,
    chunked: bool,
    chunk_delay_ms: u64,
    redirect: Option<(u16, String)>,
}
