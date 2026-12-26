//! Python trace callback bridge.
//!
//! Bridges HTTPX's `(event_name: str, info: dict)` trace callable to core's
//! typed `TraceEvent`/`TraceObserver`. Python callables never enter the core
//! (only `PyTraceObserver` does); events arrive in transport order under the
//! GIL, async callables are rejected as `NotAwaited`, and callback exceptions
//! are captured in a shared slot and surfaced through the request future.

use std::fmt;
use std::sync::{Arc, Mutex};

use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use eggfetch_core::trace::{event_to_httpcore_name, OnEventAction, TraceEvent, TraceObserver};

/// Errors raised by a user-supplied trace callback.
#[derive(Debug)]
pub(crate) enum TraceBridgeError {
    /// The Python callable raised an exception.
    Callback(PyErr),
    /// The callable was an async (coroutine) function invoked without
    /// awaiting, which violates the httpcore callback contract.
    NotAwaited,
}

impl fmt::Display for TraceBridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Callback(_) => f.write_str("trace callback raised an exception"),
            Self::NotAwaited => f.write_str(
                "async trace callback was not awaited; sync transport cannot drive coroutines",
            ),
        }
    }
}

impl std::error::Error for TraceBridgeError {}

/// Shared error slot between the observer and the request future.
///
/// Core's `TraceObserver::on_event` returns `()` and cannot abort the
/// future directly, so callback errors are recorded here and read by
/// the request future after dispatch completes.
#[derive(Clone)]
pub(crate) struct CallbackErrorSlot {
    inner: Arc<Mutex<Option<TraceBridgeError>>>,
}

impl CallbackErrorSlot {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(None)),
        }
    }

    fn record(&self, err: TraceBridgeError) {
        if let Ok(mut guard) = self.inner.lock() {
            // Preserve the first error so callers see the originating
            // failure rather than a later side-effect.
            if guard.is_none() {
                *guard = Some(err);
            }
        }
    }

    pub(crate) fn take(&self) -> Option<TraceBridgeError> {
        self.inner.lock().ok().and_then(|mut g| g.take())
    }
}

impl Default for CallbackErrorSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for CallbackErrorSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallbackErrorSlot").finish()
    }
}

/// A trace observer that invokes a Python callable for each event.
pub(crate) struct PyTraceObserver {
    callback: Py<PyAny>,
    error_slot: CallbackErrorSlot,
    is_async: bool,
}

impl fmt::Debug for PyTraceObserver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PyTraceObserver")
            .field("callback", &"<py callable>")
            .finish()
    }
}

impl PyTraceObserver {
    /// Async callables (detected via `inspect.iscoroutinefunction`, plus
    /// `__call__` for instances with `async def __call__`) cannot be driven
    /// from the synchronous core `TraceObserver`, so we record a
    /// `NotAwaited` error eagerly. Both sync `Client` and `AsyncClient`
    /// reject coroutine callbacks with `TypeError` before dispatch.
    pub(crate) fn new(py: Python<'_>, callback: Bound<'_, PyAny>) -> (Self, CallbackErrorSlot) {
        // `inspect.iscoroutinefunction` misses instances with `async def
        // __call__` and partial chains; check both the callback and its
        // `__call__`.
        let is_async = is_coroutine_callable(py, &callback);
        let error_slot = CallbackErrorSlot::new();
        if is_async {
            error_slot.record(TraceBridgeError::NotAwaited);
        }
        let observer = Self {
            callback: callback.unbind(),
            error_slot: error_slot.clone(),
            is_async,
        };
        (observer, error_slot)
    }
}

impl TraceObserver for PyTraceObserver {
    fn on_event(&self, event: &TraceEvent) -> OnEventAction {
        // Async callback: slot already records `NotAwaited`; skip the call
        // (which would create a discarded coroutine) and abort event delivery.
        if self.is_async {
            return OnEventAction::Abort;
        }

        // Acquire the GIL only at the callback delivery point.  We do
        // not block on user code from outside the GIL.  All event-name
        // and info construction happens inside the GIL block.
        let result = Python::attach(|py| {
            let (_prefix, name) = event_to_httpcore_name(event);
            let info_dict = match build_info_dict(py, event) {
                Ok(d) => d,
                Err(e) => {
                    return Err(TraceBridgeError::Callback(e));
                }
            };
            let cb = self.callback.bind(py);
            let call_result = cb.call1((name.as_str(), info_dict.unbind()));
            match call_result {
                Ok(value) => {
                    // A sync-called async callable returns an awaitable that
                    // can never be driven here; report it instead of dropping
                    // a coroutine silently.
                    if is_awaitable(py, &value) {
                        let _ = value.call_method0("close");
                        Err(TraceBridgeError::NotAwaited)
                    } else {
                        Ok(())
                    }
                }
                Err(e) => Err(TraceBridgeError::Callback(e)),
            }
        });

        match result {
            Ok(()) => OnEventAction::Continue,
            Err(err) => {
                self.error_slot.record(err);
                OnEventAction::Abort
            }
        }
    }
}

/// Build the info dict for a [`TraceEvent`] using the `httpcore 1.0.9`
/// vocabulary in `compat/httpx/0.28.1/trace-vocabulary.md`.
///
/// Only keys defined for that event are emitted; extras like `request` or
/// `return_value` are not synthesized because the native binding holds no
/// HTTPX `Request` object and Python objects never enter `eggfetch-core`.
fn build_info_dict<'py>(py: Python<'py>, event: &TraceEvent) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    match event {
        TraceEvent::ConnectTcp { host, port, .. } => {
            dict.set_item("host", host.clone())?;
            dict.set_item("port", *port)?;
        }
        TraceEvent::ConnectUnixSocket { path, .. } => {
            dict.set_item("path", path.clone())?;
        }
        TraceEvent::StartTls {
            server_hostname, ..
        } => {
            dict.set_item("server_hostname", server_hostname.clone())?;
        }
        TraceEvent::Retry { delay_ms, .. } => {
            dict.set_item("delay_ms", *delay_ms)?;
        }
        TraceEvent::Close { .. }
        | TraceEvent::SendRequestBody { .. }
        | TraceEvent::ReceiveResponseBody { .. }
        | TraceEvent::ResponseClosed { .. } => {}
        TraceEvent::SendRequestHeaders { method, target, .. } => {
            dict.set_item("method", method.clone())?;
            dict.set_item("target", target.clone())?;
        }
        TraceEvent::ReceiveResponseHeaders { status, .. } => {
            dict.set_item("status", *status)?;
        }
    }
    Ok(dict)
}

/// Convert a [`TraceBridgeError`] into a Python exception suitable for
/// surfacing through the request future.
///
/// Callback errors map to `RuntimeError` with the captured message;
/// the not-awaited error is reported as `TypeError` because the bug is
/// in how the callable was supplied (coroutine callbacks are rejected on
/// both sync and async APIs).
pub(crate) fn bridge_error_to_pyerr(err: TraceBridgeError) -> PyErr {
    match err {
        TraceBridgeError::Callback(pyerr) => pyerr,
        TraceBridgeError::NotAwaited => PyTypeError::new_err(
            "async trace callback was not awaited; sync transport cannot drive coroutines. \
             Use AsyncClient for async trace callbacks.",
        ),
    }
}

/// Drain a callback error slot into a Python exception, if any.
pub(crate) fn take_callback_error(slot: &CallbackErrorSlot) -> Option<PyErr> {
    slot.take().map(bridge_error_to_pyerr)
}

fn is_coroutine_function(py: Python<'_>, obj: &Bound<'_, PyAny>) -> bool {
    py.import("inspect")
        .ok()
        .and_then(|m| m.getattr("iscoroutinefunction").ok())
        .and_then(|func| func.call1((obj.clone(),)).ok())
        .and_then(|r| r.is_truthy().ok())
        .unwrap_or(false)
}

fn is_coroutine_callable(py: Python<'_>, callback: &Bound<'_, PyAny>) -> bool {
    if is_coroutine_function(py, callback) {
        return true;
    }
    // Instances with `async def __call__` are not flagged by
    // `iscoroutinefunction(callback)` on all versions; check `__call__`.
    callback
        .getattr("__call__")
        .is_ok_and(|call| is_coroutine_function(py, &call))
}

fn is_awaitable(py: Python<'_>, value: &Bound<'_, PyAny>) -> bool {
    // Prefer `inspect.isawaitable`; fall back to `__await__` presence if
    // `inspect` is unavailable.
    if let Ok(inspect) = py.import("inspect") {
        if let Ok(func) = inspect.getattr("isawaitable") {
            if let Ok(result) = func.call1((value.clone(),)) {
                if let Ok(truthy) = result.is_truthy() {
                    return truthy;
                }
            }
        }
    }
    value.hasattr("__await__").unwrap_or(false)
}

// Rust unit tests need the Python interpreter; equivalent coverage lives in
// the Python API tests under `crates/eggfetch-python/tests/`.
