//! Conversion utilities between Python and Rust types.

use pyo3::exceptions::PyStopAsyncIteration;
use pyo3::prelude::*;
use pyo3::types::{
    PyBool, PyByteArray, PyByteArrayMethods, PyBytes, PyIterator, PyMemoryView, PyTuple,
};

use bytes::Bytes;

use crate::errors::map_err;

/// Convert request-local Python cookies into a destination-scoped header.
///
/// Request cookies are intentionally kept out of the client's persistent jar.
/// The core redirect pipeline can therefore strip the serialized header on a
/// cross-origin hop without accidentally replaying it from client state.
pub(crate) fn python_cookies_to_header(
    cookies: Option<&Bound<'_, PyAny>>,
    target_url: &url::Url,
) -> PyResult<Option<String>> {
    let Some(cookies) = cookies else {
        return Ok(None);
    };
    if cookies.is_none() {
        return Ok(None);
    }
    let jar = eggfetch_core::cookie::CookieJar::new();
    for (name, value) in iter_kv_pairs(cookies, "cookies")? {
        jar.set_default_cookie(name, value)
            .map_err(|e| PyErr::new::<pyo3::exceptions::PyValueError, _>(e.to_string()))?;
    }
    Ok(jar.cookies_for_url(target_url))
}

/// Iterate over key-value pairs from a Python Mapping or sequence of pairs.
///
/// For Mapping objects (dict, etc.), calls `.items()`.
/// For other iterables (list of tuples, etc.), iterates directly.
fn map_kv_pairs<'py, T>(
    obj: &Bound<'py, PyAny>,
    field: &str,
    mut convert: impl FnMut(Bound<'py, PyAny>, Bound<'py, PyAny>) -> PyResult<T>,
) -> PyResult<Vec<T>> {
    // Check the instance (not its type): a metaclass may define
    // `__getitem__` without instances supporting subscription.
    let items = if obj.hasattr("__getitem__")? && obj.hasattr("items")? {
        obj.call_method0("items")?
    } else {
        obj.clone()
    };
    let mut pairs = Vec::new();
    for item in items.try_iter()? {
        let item = item?;
        let tuple: Bound<'_, PyTuple> = item.cast_into::<PyTuple>().map_err(|_| {
            PyErr::new::<pyo3::exceptions::PyTypeError, _>(format!(
                "{field} must be a mapping or sequence of 2-tuples"
            ))
        })?;
        if tuple.len() != 2 {
            return Err(PyErr::new::<pyo3::exceptions::PyTypeError, _>(format!(
                "{field} must be a mapping or sequence of 2-tuples"
            )));
        }
        pairs.push(convert(tuple.get_item(0)?, tuple.get_item(1)?)?);
    }
    Ok(pairs)
}

fn iter_kv_pairs(obj: &Bound<'_, PyAny>, field: &str) -> PyResult<Vec<(String, String)>> {
    map_kv_pairs(obj, field, |key, value| {
        Ok((key.extract()?, value.extract()?))
    })
}

fn header_bytes(obj: &Bound<'_, PyAny>) -> PyResult<Vec<u8>> {
    if let Ok(value) = obj.cast::<PyBytes>() {
        Ok(value.as_bytes().to_vec())
    } else {
        // Keep the native API's existing UTF-8 string behavior.
        obj.extract::<String>().map(String::into_bytes)
    }
}

/// Convert a Python dict/Mapping/sequence-of-pairs to Rust `eggfetch_core::Headers`.
pub fn python_headers_to_rust(
    _py: Python,
    headers: &Bound<'_, PyAny>,
) -> PyResult<eggfetch_core::Headers> {
    let mut rust_headers = http::HeaderMap::new();
    let pairs = map_kv_pairs(headers, "headers", |key, value| {
        Ok((header_bytes(&key)?, header_bytes(&value)?))
    })?;
    for (key, value) in pairs {
        // Match the core's user-input validation before constructing typed
        // header values; obs-text is permitted but all unsafe controls are not.
        let name = http::HeaderName::from_bytes(&key)
            .map_err(|error| map_err(eggfetch_core::Error::InvalidHeaderName(error.to_string())))?;
        if value
            .iter()
            .any(|&byte| (byte < 0x20 && byte != b'\t') || byte == 0x7f)
        {
            return Err(map_err(eggfetch_core::Error::InvalidHeaderValue(
                "header value must not contain control characters".into(),
            )));
        }
        let value = http::HeaderValue::from_bytes(&value).map_err(|error| {
            map_err(eggfetch_core::Error::InvalidHeaderValue(error.to_string()))
        })?;
        // Preserve duplicate values as required by the native header contract.
        rust_headers.append(name, value);
    }
    Ok(rust_headers.into())
}

/// Append query parameters from a Python dict/Mapping/sequence-of-pairs to a `url::Url`.
pub fn python_params_to_url(
    _py: Python,
    url: &mut url::Url,
    params: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let pairs = iter_kv_pairs(params, "params")?;
    for (key, value) in &pairs {
        url.query_pairs_mut().append_pair(key, value);
    }
    Ok(())
}

/// Encode a Python Mapping or sequence-of-pairs as `application/x-www-form-urlencoded` bytes.
///
/// Uses `url::form_urlencoded` for proper percent-encoding of keys and values.
pub fn encode_form_body(_py: Python, data: &Bound<'_, PyAny>) -> PyResult<Vec<u8>> {
    let pairs = iter_kv_pairs(data, "data")?;
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in &pairs {
        serializer.append_pair(key, value);
    }
    Ok(serializer.finish().into_bytes())
}

/// Serialize a Python object to JSON bytes using Python's `json.dumps()`.
///
/// Returns the UTF-8 encoded JSON bytes.
pub fn encode_json_body(py: Python, obj: &Bound<'_, PyAny>) -> PyResult<Vec<u8>> {
    let json_mod = py.import("json")?;
    let json_str: String = json_mod.call_method1("dumps", (obj,))?.extract()?;
    Ok(json_str.into_bytes())
}

/// Validate that only one body kwarg is provided among `content`, `data`, `json`.
pub fn validate_body_kwargs(
    content: Option<&Bound<'_, PyAny>>,
    data: Option<&Bound<'_, PyAny>>,
    json: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    let count = u8::from(content.is_some()) + u8::from(data.is_some()) + u8::from(json.is_some());
    if count > 1 {
        let mut provided = Vec::new();
        if content.is_some() {
            provided.push("content");
        }
        if data.is_some() {
            provided.push("data");
        }
        if json.is_some() {
            provided.push("json");
        }
        return Err(PyErr::new::<pyo3::exceptions::PyTypeError, _>(format!(
            "only one of content, data, or json may be provided; got: {}",
            provided.join(", ")
        )));
    }
    Ok(())
}

/// Validate body kwargs with optional `files=` support.
///
/// `files=` may be combined with `data=` (multipart fields), but conflicts
/// with `content=` and `json=`.
pub fn validate_body_kwargs_with_files(
    content: Option<&Bound<'_, PyAny>>,
    data: Option<&Bound<'_, PyAny>>,
    json: Option<&Bound<'_, PyAny>>,
    files: Option<&Bound<'_, PyAny>>,
) -> PyResult<()> {
    if files.is_some() {
        if content.is_some() {
            return Err(PyErr::new::<pyo3::exceptions::PyTypeError, _>(
                "files= conflicts with content=",
            ));
        }
        if json.is_some() {
            return Err(PyErr::new::<pyo3::exceptions::PyTypeError, _>(
                "files= conflicts with json=",
            ));
        }
    }
    validate_body_kwargs(content, data, json)
}

/// The one-shot classification result for a Python `content=` value.
///
/// Classification obtains an iterator exactly once.  Keeping that iterator
/// in the result avoids probing a one-shot object and then asking it for a
/// second iterator during body construction.
pub(crate) enum PythonBodyKind {
    Buffered(Vec<u8>),
    Sync(Py<PyIterator>),
    Async(Py<PyAny>),
}

/// Classify a Python request body without consuming its first item.
pub(crate) fn classify_python_body(content: &Bound<'_, PyAny>) -> PyResult<PythonBodyKind> {
    if let Ok(string) = content.extract::<String>() {
        return Ok(PythonBodyKind::Buffered(string.into_bytes()));
    }
    if let Some(bytes) = extract_bytes_like(content)? {
        return Ok(PythonBodyKind::Buffered(bytes));
    }
    if content.hasattr("items")? && content.hasattr("__getitem__")? {
        return Err(PyErr::new::<pyo3::exceptions::PyTypeError, _>(
            "content must be bytes, str, or an iterable of bytes",
        ));
    }
    if content.hasattr("__aiter__")? {
        return Ok(PythonBodyKind::Async(
            content.call_method0("__aiter__")?.unbind(),
        ));
    }
    if content.hasattr("__iter__")? {
        return Ok(PythonBodyKind::Sync(content.try_iter()?.unbind()));
    }
    Err(PyErr::new::<pyo3::exceptions::PyTypeError, _>(
        "content must be bytes, str, or an iterable of bytes",
    ))
}

/// Create a `RequestBody` from a Python sync iterable.
///
/// The iterable is consumed lazily when the async body stream is polled. This
/// keeps production tied to transport backpressure while keeping Python code
/// off the Tokio executor thread.
struct PythonBodyIterator {
    iterator: Py<PyIterator>,
}

impl Drop for PythonBodyIterator {
    fn drop(&mut self) {
        // `Python::attach` can panic during interpreter shutdown. Swallow
        // the panic so `Drop` never unwinds, and ignore `close()` errors.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Python::attach(|py| {
                let iterator = self.iterator.bind(py);
                if let Ok(close) = iterator.as_any().getattr("close") {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let _ = close.call0();
                    }));
                }
            });
        }));
    }
}

/// Convert a Python buffer-like value to owned bytes.
pub(crate) fn extract_bytes_like(obj: &Bound<'_, PyAny>) -> PyResult<Option<Vec<u8>>> {
    if let Ok(bytes) = obj.cast::<PyBytes>() {
        return Ok(Some(bytes.as_bytes().to_vec()));
    }
    if let Ok(bytearray) = obj.cast::<PyByteArray>() {
        return Ok(Some(bytearray.to_vec()));
    }
    if let Ok(memoryview) = obj.cast::<PyMemoryView>() {
        return Ok(Some(
            memoryview.call_method0("tobytes")?.extract::<Vec<u8>>()?,
        ));
    }
    Ok(None)
}

/// Create a `RequestBody` from a Python sync iterable.
pub fn python_iterable_to_request_body(
    iterator: Py<PyIterator>,
    length: Option<usize>,
) -> eggfetch_core::RequestBody {
    use futures_util::stream;

    let state = PythonBodyIterator { iterator };
    let stream = stream::unfold(Some((state, length)), |state| async move {
        let (state, remaining) = state?;
        let result = match tokio::task::spawn_blocking(move || {
            let next_chunk = Python::attach(|py| {
                let mut iterator = state.iterator.bind(py).clone();
                match iterator.next() {
                    Some(item) => {
                        let item = item?;
                        if let Some(bytes) = extract_bytes_like(&item)? {
                            Ok(Some(Bytes::from(bytes)))
                        } else if let Ok(string) = item.extract::<String>() {
                            Ok(Some(Bytes::from(string.into_bytes())))
                        } else {
                            Err(PyErr::new::<pyo3::exceptions::PyTypeError, _>(
                                "iterable must yield bytes or str items",
                            ))
                        }
                    }
                    None => Ok(None),
                }
            });
            (state, next_chunk)
        })
        .await
        {
            Ok(result) => result,
            Err(error) => {
                return Some((Err(eggfetch_core::Error::Body(error.to_string())), None));
            }
        };
        let (state, next_chunk) = result;

        match next_chunk {
            Ok(Some(chunk)) => {
                let next = match remaining {
                    Some(n) => match n.checked_sub(chunk.len()) {
                        Some(next) => Some(next),
                        None => {
                            return Some((
                                Err(eggfetch_core::Error::Body(
                                    "stream exceeds declared body length".into(),
                                )),
                                None,
                            ));
                        }
                    },
                    None => None,
                };
                Some((Ok(chunk), Some((state, next))))
            }
            Ok(None) if remaining.is_some_and(|n| n != 0) => Some((
                Err(eggfetch_core::Error::Body(
                    "stream ended before declared body length".into(),
                )),
                None,
            )),
            Ok(None) => None,
            Err(error) => Some((Err(eggfetch_core::Error::Body(error.to_string())), None)),
        }
    });
    eggfetch_core::RequestBody::from_stream(Box::pin(stream), length)
}

/// Create a lazy request body from a Python asynchronous iterable.
///
/// Each `__anext__()` call is scheduled on the event loop captured from the
/// calling asyncio task and awaited only when the transport asks for another
/// body frame. The iterator is therefore never eagerly buffered.
pub fn python_async_iterable_to_request_body(
    py: Python<'_>,
    iterator: Py<PyAny>,
) -> PyResult<eggfetch_core::RequestBody> {
    use futures_util::stream;

    let locals = pyo3_async_runtimes::tokio::get_current_locals(py)?;
    let stream = stream::unfold(Some((iterator, locals)), |state| async move {
        let (iterator, locals) = state?;
        let next_future = Python::attach(|py| {
            let awaitable = iterator.bind(py).call_method0("__anext__")?;
            pyo3_async_runtimes::into_future_with_locals(&locals, awaitable)
        });
        let next_result = match next_future {
            Ok(future) => future.await,
            Err(error) => Err(error),
        };

        match next_result {
            Ok(item) => {
                let chunk = Python::attach(|py| {
                    let item = item.bind(py);
                    if let Some(bytes) = extract_bytes_like(item)? {
                        Ok(Bytes::from(bytes))
                    } else if let Ok(string) = item.extract::<String>() {
                        Ok(Bytes::from(string.into_bytes()))
                    } else {
                        Err(PyErr::new::<pyo3::exceptions::PyTypeError, _>(
                            "async iterable must yield bytes or str items",
                        ))
                    }
                });
                match chunk {
                    Ok(chunk) => Some((Ok(chunk), Some((iterator, locals)))),
                    Err(error) => Some((Err(eggfetch_core::Error::Body(error.to_string())), None)),
                }
            }
            Err(error) => {
                let finished =
                    Python::attach(|py| error.is_instance_of::<PyStopAsyncIteration>(py));
                if finished {
                    None
                } else {
                    Some((Err(eggfetch_core::Error::Body(error.to_string())), None))
                }
            }
        }
    });
    Ok(eggfetch_core::RequestBody::from_stream(
        Box::pin(stream),
        None,
    ))
}

/// Extract an optional float timeout in seconds, rejecting `bool`.
///
/// `extract::<f64>()` coerces `True` to `1.0`; a timeout must be an
/// explicit number, so `True`/`False` raise `TypeError` instead of
/// silently becoming a 1s/0s deadline (mirrors the strict `bool`
/// rejection in `parse_socket_options`).
pub(crate) fn extract_optional_secs(
    value: Option<&Bound<'_, PyAny>>,
    name: &str,
) -> PyResult<Option<f64>> {
    let Some(v) = value else {
        return Ok(None);
    };
    if v.is_instance_of::<PyBool>() {
        return Err(PyErr::new::<pyo3::exceptions::PyTypeError, _>(format!(
            "{name} timeout must be a float (seconds), not bool"
        )));
    }
    let secs: f64 = v.extract().map_err(|_| {
        PyErr::new::<pyo3::exceptions::PyTypeError, _>(format!(
            "{name} timeout must be a float (seconds)"
        ))
    })?;
    Ok(Some(secs))
}

/// Convert a Python timeout value to an optional Rust `eggfetch_core::Timeout`.
pub fn parse_timeout(
    py_timeout: Option<&Bound<'_, PyAny>>,
) -> PyResult<Option<eggfetch_core::Timeout>> {
    match py_timeout {
        None => Ok(None),
        Some(val) => {
            if val.is_none() {
                Ok(None)
            } else if val.is_instance_of::<PyBool>() {
                Err(PyErr::new::<pyo3::exceptions::PyTypeError, _>(
                    "timeout must be a float (seconds) or Timeout object, not bool",
                ))
            } else if let Ok(secs) = val.extract::<f64>() {
                if !secs.is_finite() || secs < 0.0 {
                    return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                        "timeout must be a finite, non-negative number",
                    ));
                }
                let duration = std::time::Duration::try_from_secs_f64(secs).map_err(|_| {
                    PyErr::new::<pyo3::exceptions::PyValueError, _>(
                        "timeout is too large to represent",
                    )
                })?;
                Ok(Some(eggfetch_core::Timeout {
                    pool: Some(duration),
                    connect: Some(duration),
                    write: Some(duration),
                    read: Some(duration),
                    total: None,
                }))
            } else if let Ok(py_timeout_obj) = val.extract::<crate::timeout::PyTimeout>() {
                Ok(Some(py_timeout_obj.inner))
            } else {
                Err(PyErr::new::<pyo3::exceptions::PyTypeError, _>(
                    "timeout must be a float (seconds) or Timeout object",
                ))
            }
        }
    }
}

/// Parse a Python list of socket option tuples into Rust `SocketOption`s.
///
/// Expected format: list of `(level, option, value)` tuples where:
/// - `level` is an int (socket level, e.g., `socket.IPPROTO_TCP`)
/// - `option` is an int (option name, e.g., `socket.TCP_NODELAY`)
/// - `value` is bytes, bytearray, or int (the option value)
pub(crate) fn parse_socket_options(
    py_options: &Bound<'_, PyAny>,
) -> PyResult<Vec<eggfetch_core::SocketOption>> {
    let py = py_options.py();
    let socket = pyo3::types::PyModule::import(py, "socket")?;
    let constant = |name: &str| -> PyResult<i32> { socket.getattr(name)?.extract() };
    let ipproto_tcp = constant("IPPROTO_TCP")?;
    let sol_socket = constant("SOL_SOCKET")?;
    let tcp_nodelay = constant("TCP_NODELAY")?;
    let so_keepalive = constant("SO_KEEPALIVE")?;
    let so_rcvbuf = constant("SO_RCVBUF")?;
    let so_sndbuf = constant("SO_SNDBUF")?;
    let mut options = Vec::new();
    for item in py_options.try_iter()? {
        let item = item?;
        let tuple: Bound<'_, PyTuple> = item.cast_into::<PyTuple>()?;
        if tuple.len() == 4 {
            // Four-element shapes are rejected with `ValueError` for HTTPX
            // facade parity: the null-pointer form is unsupported by the safe
            // socket API, and any other shape is malformed.
            let value = tuple.get_item(2)?;
            if value.is_none() {
                return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                    "four-element socket_options (level, option, None, optlen) are accepted by HTTPX but intentionally unsupported by eggfetch's safe socket API",
                ));
            }
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "four-element socket_options are unsupported; use (level, option, value) triples",
            ));
        }
        if tuple.len() != 3 {
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "socket_options must be a list of (level, option, value) triples",
            ));
        }
        let level_obj = tuple.get_item(0)?;
        let option_obj = tuple.get_item(1)?;
        // Strict int check: reject `True`/`False` (`True == 1` in Python) for
        // level/option; they must be real ints.
        if level_obj.is_instance_of::<pyo3::types::PyBool>()
            || option_obj.is_instance_of::<pyo3::types::PyBool>()
        {
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "socket_options level and option must be ints, not bool",
            ));
        }
        let level: i32 = level_obj.extract().map_err(|_| {
            PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "socket_options level and option must be ints",
            )
        })?;
        let option: i32 = option_obj.extract().map_err(|_| {
            PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "socket_options level and option must be ints",
            )
        })?;
        let value_obj = tuple.get_item(2)?;
        // Ints encode as native-endian bytes like `socket.setsockopt`: signed
        // 32-bit for negatives, full unsigned 32-bit for non-negatives; bool is
        // rejected explicitly (`True == 1` would coerce).
        let value = if value_obj.is_instance_of::<pyo3::types::PyBool>() {
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "socket_options value must be int, bytes, or bytearray, not bool",
            ));
        } else if let Ok(value) = value_obj.extract::<i32>() {
            value.to_ne_bytes().to_vec()
        } else if let Ok(unsigned) = value_obj.extract::<u32>() {
            unsigned.to_ne_bytes().to_vec()
        } else if let Ok(value) = value_obj.cast::<pyo3::types::PyByteArray>() {
            value.to_vec()
        } else {
            value_obj.extract::<Vec<u8>>().map_err(|_| {
                PyErr::new::<pyo3::exceptions::PyValueError, _>(
                    "socket_options value must be int, bytes, or bytearray",
                )
            })?
        };
        let kind = if level == ipproto_tcp && option == tcp_nodelay {
            Some(eggfetch_core::SocketOptionKind::TcpNoDelay)
        } else if level == sol_socket && option == so_keepalive {
            Some(eggfetch_core::SocketOptionKind::KeepAlive)
        } else if level == sol_socket && option == so_rcvbuf {
            Some(eggfetch_core::SocketOptionKind::ReceiveBuffer)
        } else if level == sol_socket && option == so_sndbuf {
            Some(eggfetch_core::SocketOptionKind::SendBuffer)
        } else {
            None
        };
        options.push(eggfetch_core::SocketOption {
            level,
            option,
            value,
            kind,
        });
    }
    Ok(options)
}

/// Convert HTTPX's host-only local address into a native ephemeral bind.
pub(crate) fn parse_local_address(value: &str) -> PyResult<std::net::SocketAddr> {
    let ip: std::net::IpAddr = value.parse().map_err(|_| {
        PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
            "invalid local_address '{value}'; expected an IP address"
        ))
    })?;
    Ok(std::net::SocketAddr::new(ip, 0))
}
