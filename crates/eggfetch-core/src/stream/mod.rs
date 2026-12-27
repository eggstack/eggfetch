//! Request-body and response-body timeout adapters.

mod body_timeout;
mod write_timeout;

pub(crate) use body_timeout::{body_timeout_stream, BodyDeadlineGate};
pub(crate) use write_timeout::write_timeout_stream;
