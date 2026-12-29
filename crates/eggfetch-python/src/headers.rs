//! Python headers wrapper around `http::HeaderMap`.

use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyList, PyString, PyTuple};

/// A case-insensitive HTTP headers container exposed to Python.
#[pyclass(name = "Headers", from_py_object)]
#[derive(Clone)]
pub struct PyHeaders {
    inner: http::HeaderMap,
}

// Manual `Debug` that redacts credential-carrying headers: the derived
// `HeaderMap` debug would dump `authorization`/`cookie` values in clear
// (panic captures, logs), while `__repr__` redacts them.
impl std::fmt::Debug for PyHeaders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let pairs: Vec<(String, String)> = self
            .inner
            .iter()
            .map(|(k, v)| {
                let name = k.as_str();
                let val = if matches!(
                    name,
                    "authorization" | "proxy-authorization" | "cookie" | "set-cookie"
                ) {
                    "<redacted>"
                } else {
                    v.to_str().unwrap_or("<binary>")
                };
                (name.to_owned(), val.to_owned())
            })
            .collect();
        f.debug_struct("PyHeaders").field("inner", &pairs).finish()
    }
}

fn value_to_string(value: &http::HeaderValue) -> String {
    String::from_utf8_lossy(value.as_bytes()).into_owned()
}

impl PyHeaders {
    /// Create a `PyHeaders` from an `http::HeaderMap`.
    pub fn from_header_map(inner: http::HeaderMap) -> Self {
        Self { inner }
    }

    /// Get a reference to the inner `HeaderMap`.
    pub fn inner_ref(&self) -> &http::HeaderMap {
        &self.inner
    }
}

#[pymethods]
impl PyHeaders {
    /// Get a header value by name (case-insensitive).
    ///
    /// Returns the value as a string, or `default` if not present.
    #[pyo3(signature = (name, default=None))]
    fn get<'py>(
        &self,
        py: Python<'py>,
        name: &str,
        default: Option<&Bound<'py, PyAny>>,
    ) -> Bound<'py, PyAny> {
        match self.inner.get(name).map(value_to_string) {
            Some(s) => PyString::new(py, &s).into_any(),
            None => match default {
                Some(d) => d.clone(),
                None => py.None().into_bound(py),
            },
        }
    }

    /// Check if a header name is present (case-insensitive).
    fn __contains__(&self, name: &str) -> bool {
        self.inner.contains_key(name)
    }

    /// Get a header value by name (case-insensitive), raising `KeyError` if absent.
    fn __getitem__(&self, name: &str) -> PyResult<String> {
        self.inner.get(name).map(value_to_string).ok_or_else(|| {
            PyErr::new::<pyo3::exceptions::PyKeyError, _>(format!("header '{name}' not found"))
        })
    }

    /// Returns the number of headers.
    fn __len__(&self) -> usize {
        self.inner.len()
    }

    /// Iterate over header names (one entry per (name, value) pair, so
    /// duplicate headers like `Set-Cookie` appear multiple times; matches
    /// `__len__` and HTTPX per-pair semantics).
    fn __iter__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let names: Vec<String> = self
            .inner
            .iter()
            .map(|(k, _)| k.as_str().to_owned())
            .collect();
        let list = PyList::new(py, names)?;
        py.import("builtins")?.getattr("iter")?.call1((list,))
    }

    /// Returns a list of header names (one entry per pair, duplicates included).
    fn keys(&self, py: Python<'_>) -> PyResult<Py<PyList>> {
        let names: Vec<String> = self
            .inner
            .iter()
            .map(|(k, _)| k.as_str().to_owned())
            .collect();
        Ok(PyList::new(py, names)?.into())
    }

    /// Returns a list of header values.
    fn values(&self, py: Python<'_>) -> PyResult<Py<PyList>> {
        let vals: Vec<String> = self.inner.values().map(value_to_string).collect();
        Ok(PyList::new(py, vals)?.into())
    }

    /// Returns a list of (name, value) tuples.
    fn items(&self, py: Python<'_>) -> PyResult<Py<PyList>> {
        let mut result: Vec<Bound<'_, PyTuple>> = Vec::new();
        for (k, v) in &self.inner {
            let name = k.as_str();
            let val = value_to_string(v);
            result.push(PyTuple::new(py, [name, &val])?);
        }
        Ok(PyList::new(py, result)?.into())
    }

    // Internal adapter boundary: compatibility facades need literal wire
    // octets. Public native string accessors retain their existing contract.
    #[pyo3(name = "_wire_items")]
    fn wire_items<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let pairs = self.inner.iter().map(|(name, value)| {
            (
                PyBytes::new(py, name.as_str().as_bytes()),
                PyBytes::new(py, value.as_bytes()),
            )
        });
        PyList::new(py, pairs)
    }

    /// Get all values for a header name (case-insensitive).
    ///
    /// Returns a list of strings, one per occurrence of the header.
    /// Raises `ValueError` if the header name is invalid.
    fn get_list(&self, name: &str) -> PyResult<Vec<String>> {
        let header_name = http::header::HeaderName::from_bytes(name.as_bytes()).map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyValueError, _>(format!("Invalid header name: {e}"))
        })?;
        let values: Vec<String> = self
            .inner
            .get_all(&header_name)
            .iter()
            .map(value_to_string)
            .collect();
        Ok(values)
    }

    /// String representation for debugging.
    fn __repr__(&self) -> String {
        let pairs: Vec<String> = self
            .inner
            .iter()
            .map(|(k, v)| {
                let name = k.as_str();
                let val = if matches!(
                    name,
                    "authorization" | "proxy-authorization" | "cookie" | "set-cookie"
                ) {
                    "<redacted>"
                } else {
                    v.to_str().unwrap_or("<binary>")
                };
                format!("{name}: {val}")
            })
            .collect();
        format!("Headers({{{}}})", pairs.join(", "))
    }
}
