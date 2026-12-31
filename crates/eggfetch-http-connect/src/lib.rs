//! Reusable HTTP/1 CONNECT wire mechanics over a caller-owned async stream.
//!
//! Serializes `CONNECT` request bytes and parses bounded response heads,
//! preserving read-ahead bytes for the tunnel. Dialing, TLS, retries, status
//! policy, and timeouts stay with the caller; see [`ConnectTarget`],
//! [`encode_connect_request`], and `read_connect_response_head`.

mod complete;
mod error;
mod request;
mod response;
mod target;

pub use complete::{
    parse_connect_response_head, CompleteConnectResponse, ConnectHeadSyntax, ConnectHttpVersion,
};
pub use error::ConnectError;
pub use request::{basic_auth_value, encode_connect_request, ConnectRequest};
#[cfg(feature = "async-io")]
pub use response::read_connect_response_head;
pub use response::{ConnectResponseHead, ConnectResponseLimits};
pub use target::ConnectTarget;
