//! Streaming response FFI functions.
//!
//! Provides streaming body access via a chunk-at-a-time interface.
//! The response headers are available immediately; body chunks arrive
//! as the network delivers them.

use std::ptr;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use futures_util::StreamExt;
use tokio::sync::{mpsc, watch};

use crate::handle::{ClientHandle, ErrorHandle, RequestHandle};
use crate::runtime::blocking_send;

/// Receiver slot state for a streaming response.
///
/// `next` moves the receiver to `InProgress` while it waits; terminal
/// outcomes move the slot to `Finished` so later `next` calls return null
/// without overwriting the recorded terminal error.
enum RxState {
    Ready(mpsc::Receiver<Result<Bytes, eggfetch_core::Error>>),
    InProgress,
    Finished,
}

/// State shared between a streaming handle and any in-flight `next` call.
///
/// `Arc`-shared so [`eggfetch_response_stream_free`] only releases the
/// caller's reference: a concurrently parked `next` keeps its own clone,
/// so freeing the handle can never tear down state that call still uses.
struct StreamState {
    /// Body chunk source, behind a mutex so `next` and `cancel` never form
    /// aliasing `&mut` borrows when called concurrently from different
    /// threads. `next` moves the receiver to `InProgress` while waiting so
    /// a concurrent `next` returns null instead of interleaving chunk reads.
    rx: Mutex<RxState>,
    /// Description of the error that ended the stream early, if any.
    /// Set when the producer observes a mid-stream failure; query via
    /// [`eggfetch_response_stream_error`]. Behind a mutex for the same
    /// aliasing reason as `rx`.
    last_error: Mutex<Option<String>>,
    /// Cancellation flag. Writers set it via
    /// [`eggfetch_response_stream_cancel`]; the parked reader and the
    /// producer task observe it through the paired watch receivers.
    cancel_tx: watch::Sender<bool>,
}

impl StreamState {
    fn new(rx: mpsc::Receiver<Result<Bytes, eggfetch_core::Error>>) -> Self {
        let (cancel_tx, _) = watch::channel(false);
        Self {
            rx: Mutex::new(RxState::Ready(rx)),
            last_error: Mutex::new(None),
            cancel_tx,
        }
    }

    fn subscribe(&self) -> watch::Receiver<bool> {
        self.cancel_tx.subscribe()
    }

    fn finish(&self) {
        if let Ok(mut guard) = self.rx.lock() {
            *guard = RxState::Finished;
        }
    }
}

/// Opaque handle to a streaming response.
///
/// Headers and status are available immediately. Use
/// [`eggfetch_response_stream_next`] to read body chunks.
/// Free with [`eggfetch_response_stream_free`].
pub struct StreamingResponseHandle {
    status: u16,
    url: String,
    headers: Vec<(String, String)>,
    state: Arc<StreamState>,
}

/// A single chunk from a streaming response.
///
/// `data` points to `len` bytes of valid memory.
/// Free with [`eggfetch_stream_chunk_free`].
pub struct StreamChunk {
    /// Pointer to the chunk data. null if the chunk is empty.
    pub data: *mut u8,
    /// Length of the chunk data in bytes.
    pub len: usize,
}

/// Send a request and return a streaming response handle.
///
/// Headers are available immediately; read body chunks with
/// [`eggfetch_response_stream_next`]. On failure sets `*err_out` and returns
/// null.
/// # Safety
/// `client` must be valid; `request` is consumed; `err_out` may be null.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_client_send_streaming(
    client: *const ClientHandle,
    request: *mut RequestHandle,
    err_out: *mut *mut ErrorHandle,
) -> *mut StreamingResponseHandle {
    crate::ffi_guard!(
        {
            if !err_out.is_null() {
                let err = eggfetch_core::Error::Connect("panic at FFI boundary".into());
                *err_out = Box::into_raw(crate::handle::error_to_handle(&err));
            }
            ptr::null_mut()
        },
        {
            if client.is_null() {
                if !request.is_null() {
                    drop(Box::from_raw(request));
                }
                if !err_out.is_null() {
                    let err = eggfetch_core::Error::Connect("null client handle".into());
                    *err_out = Box::into_raw(crate::handle::error_to_handle(&err));
                }
                return ptr::null_mut();
            }
            let Some(request) = request.as_mut() else {
                if !err_out.is_null() {
                    let err = eggfetch_core::Error::Connect("null request handle".into());
                    *err_out = Box::into_raw(crate::handle::error_to_handle(&err));
                }
                return ptr::null_mut();
            };

            let client_clone = (*client).client.clone();
            let request_box = Box::from_raw(request);
            let Some(rb) = request_box.0 else {
                if !err_out.is_null() {
                    let err = eggfetch_core::Error::RequestBuild(
                        "request handle already consumed".into(),
                    );
                    *err_out = Box::into_raw(crate::handle::error_to_handle(&err));
                }
                return ptr::null_mut();
            };

            let (tx, rx) = mpsc::channel(16);
            let state = Arc::new(StreamState::new(rx));
            let mut cancel_watch = state.subscribe();

            // Strict policies this build cannot honor fail closed before connecting.
            if crate::handle::reject_missing_capability(client, err_out) {
                return ptr::null_mut();
            }

            let result = blocking_send(async move {
                let mut resp = Box::pin(rb.send()).await?;
                let status = resp.status().as_u16();
                let url = resp.url().to_string();
                let headers: Vec<(String, String)> = resp
                    .headers()
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.as_str().to_owned(),
                            String::from_utf8_lossy(v.as_bytes()).into_owned(),
                        )
                    })
                    .collect();

                let stream = resp.bytes_stream()?;

                tokio::spawn(async move {
                    let mut stream = stream;
                    while let Some(chunk) = stream.next().await {
                        if *cancel_watch.borrow_and_update() {
                            break;
                        }
                        match chunk {
                            Ok(data) => {
                                if tx.send(Ok(data)).await.is_err() {
                                    break;
                                }
                            }
                            Err(e) => {
                                let _ = tx.send(Err(e)).await;
                                break;
                            }
                        }
                    }
                    drop(client_clone);
                });

                Ok::<_, eggfetch_core::Error>(StreamingResponseHandle {
                    status,
                    url,
                    headers,
                    state,
                })
            })
            .and_then(std::convert::identity);

            match result {
                Ok(handle) => Box::into_raw(Box::new(handle)),
                Err(ref e) => {
                    if !err_out.is_null() {
                        *err_out = Box::into_raw(crate::handle::error_to_handle(e));
                    }
                    ptr::null_mut()
                }
            }
        }
    )
}

/// Free a streaming response handle.
///
/// Cancels the stream and releases this handle's `Arc` reference; a parked
/// [`eggfetch_response_stream_next`] keeps the state alive and observes the
/// cancellation when it returns. Using the pointer after free is forbidden.
///
/// # Safety
/// `handle` must be valid or null; passing null is a no-op.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_response_stream_free(handle: *mut StreamingResponseHandle) {
    crate::ffi_guard!((), {
        if !handle.is_null() {
            let h = Box::from_raw(handle);
            // See `cancel`: record the flag even with no live receivers.
            h.state.cancel_tx.send_replace(true);
            // Dropping `h` releases only the caller's Arc reference; a
            // parked `next` holds its own clone of `h.state`.
        }
    });
}

/// Get the HTTP status code of a streaming response.
///
/// Returns 0 if handle is null.
///
/// # Safety
///
/// `handle` must be a valid, non-freed streaming response handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_response_stream_status(
    handle: *const StreamingResponseHandle,
) -> u16 {
    crate::ffi_guard!(0, { handle.as_ref().map_or(0, |h| h.status) })
}

/// Get the response URL as a newly allocated C string.
///
/// Returns null if handle is null or the URL contains an interior null
/// byte. Caller must free with [`crate::handle::eggfetch_string_free`].
///
/// # Safety
///
/// `handle` must be a valid, non-freed streaming response handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_response_stream_url(
    handle: *const StreamingResponseHandle,
) -> *mut std::os::raw::c_char {
    crate::ffi_guard!(ptr::null_mut(), {
        let Some(handle) = handle.as_ref() else {
            return ptr::null_mut();
        };
        crate::handle::FfiString::from_string(handle.url.clone())
            .map_or_else(ptr::null_mut, crate::handle::FfiString::into_raw)
    })
}

/// Get the number of response headers.
///
/// Returns 0 if handle is null.
///
/// # Safety
///
/// `handle` must be a valid, non-freed streaming response handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_response_stream_header_count(
    handle: *const StreamingResponseHandle,
) -> usize {
    crate::ffi_guard!(0, { handle.as_ref().map_or(0, |h| h.headers.len()) })
}

/// Get a response header by index.
///
/// On success sets `*name_out` and `*value_out` to newly allocated C strings
/// freed with [`crate::handle::eggfetch_string_free`]. Returns 0 on success,
/// -1 on invalid index, null handle, or interior null byte.
/// # Safety
/// `handle` must be valid; `name_out` and `value_out` must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_response_stream_header(
    handle: *const StreamingResponseHandle,
    index: usize,
    name_out: *mut *mut std::os::raw::c_char,
    value_out: *mut *mut std::os::raw::c_char,
) -> i32 {
    crate::ffi_guard!(-1, {
        let Some(handle) = handle.as_ref() else {
            return -1;
        };
        if name_out.is_null() || value_out.is_null() {
            return -1;
        }
        let Some((name, value)) = handle.headers.get(index) else {
            return -1;
        };
        let Some(name_str) = crate::handle::FfiString::from_string(name.clone()) else {
            return -1;
        };
        let Some(value_str) = crate::handle::FfiString::from_string(value.clone()) else {
            return -1;
        };
        *name_out = name_str.into_raw();
        *value_out = value_str.into_raw();
        0
    })
}

/// Read the next chunk from the streaming response.
///
/// Blocks until a chunk is available, the stream ends, or cancellation wakes
/// it, returning null in those cases. Check
/// [`eggfetch_response_stream_error`] for a recorded failure. Only one `next`
/// call reads at a time; free chunks with [`eggfetch_stream_chunk_free`].
/// # Safety
/// `handle` must be a valid, non-freed streaming response handle.
#[no_mangle]
#[allow(
    clippy::too_many_lines,
    reason = "FFI stream cancellation, ownership, and error state must stay in one transition"
)]
pub unsafe extern "C" fn eggfetch_response_stream_next(
    handle: *mut StreamingResponseHandle,
) -> *mut StreamChunk {
    crate::ffi_guard!(ptr::null_mut(), {
        // What a parked receive resolved to. The receiver comes back
        // only when the stream should continue after this chunk.
        struct RecvOutcome {
            chunk: Option<Result<Bytes, eggfetch_core::Error>>,
            rx: Option<mpsc::Receiver<Result<Bytes, eggfetch_core::Error>>>,
        }
        let Some(handle) = handle.as_ref() else {
            return ptr::null_mut();
        };
        // Clone the shared state up-front: everything below works only
        // with this Arc, so a concurrent `free` releasing the caller's
        // reference cannot invalidate memory this call still touches.
        let state = Arc::clone(&handle.state);

        // Move the receiver out of the slot so a concurrent `next` sees
        // `InProgress` and returns null instead of interleaving reads.
        let mut rx = {
            let Ok(mut guard) = state.rx.lock() else {
                if let Ok(mut last) = state.last_error.lock() {
                    *last = Some("stream receiver mutex poisoned".to_owned());
                }
                return ptr::null_mut();
            };
            match std::mem::replace(&mut *guard, RxState::InProgress) {
                RxState::Ready(rx) => rx,
                RxState::InProgress => {
                    // Another `next` is parked; record contention so hosts
                    // can distinguish it from clean EOF.
                    drop(guard);
                    if let Ok(mut last) = state.last_error.lock() {
                        *last = Some("concurrent stream read in progress".to_owned());
                    }
                    return ptr::null_mut();
                }
                RxState::Finished => {
                    *guard = RxState::Finished;
                    return ptr::null_mut();
                }
            }
        };

        // Observe any cancellation that already happened before we start
        // waiting, then select on the watch so a later cancel cannot be
        // lost between the check and the park.
        let mut cancelled = state.subscribe();
        let outcome: Option<RecvOutcome> = if *cancelled.borrow_and_update() {
            None
        } else {
            Some(
                match blocking_send(async move {
                    tokio::select! {
                        chunk = rx.recv() => RecvOutcome { chunk, rx: Some(rx) },
                        () = async { let _ = cancelled.changed().await; } => {
                            RecvOutcome { chunk: None, rx: None }
                        }
                    }
                }) {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        // Terminal: record the cause so the host can distinguish
                        // this from clean EOF via `eggfetch_response_stream_error`.
                        if let Ok(mut last) = state.last_error.lock() {
                            *last = Some(error.to_string());
                        }
                        state.finish();
                        return ptr::null_mut();
                    }
                },
            )
        };

        let (chunk, rx) = match outcome {
            // Pre-existing or in-flight cancellation: the receiver was
            // dropped inside the future (or never moved), ending it.
            None
            | Some(RecvOutcome {
                chunk: None,
                rx: None,
            }) => {
                if let Ok(mut last) = state.last_error.lock() {
                    *last = Some("stream cancelled".to_owned());
                }
                state.finish();
                return ptr::null_mut();
            }
            Some(RecvOutcome { chunk, rx }) => (chunk, rx),
        };

        match chunk {
            Some(Ok(data)) => {
                // Deliver a chunk that raced with cancellation now; the next call
                // reports cancellation via the watch check.
                let len = data.len();
                let buf = if len > 0 {
                    let Ok(layout) = std::alloc::Layout::array::<u8>(len) else {
                        // No allocation happened: restore the receiver so a
                        // retry can continue the stream.
                        if let Some(rx) = rx {
                            if let Ok(mut guard) = state.rx.lock() {
                                *guard = RxState::Ready(rx);
                            }
                        }
                        if let Ok(mut last) = state.last_error.lock() {
                            *last = Some("out of memory: chunk layout unusable".to_owned());
                        }
                        return ptr::null_mut();
                    };
                    let buf = std::alloc::alloc(layout);
                    if buf.is_null() {
                        // Allocation failed: restore the receiver so a retry
                        // can continue with the *next* chunk (this chunk's
                        // bytes are dropped with `data`).
                        if let Some(rx) = rx {
                            if let Ok(mut guard) = state.rx.lock() {
                                *guard = RxState::Ready(rx);
                            }
                        }
                        if let Ok(mut last) = state.last_error.lock() {
                            *last = Some("out of memory allocating chunk buffer".to_owned());
                        }
                        return ptr::null_mut();
                    }
                    std::ptr::copy_nonoverlapping(data.as_ptr(), buf, len);
                    buf
                } else {
                    ptr::null_mut()
                };
                // Successful delivery clears any stale error so hosts that
                // check the slot after every call do not see a previous
                // failure (e.g. a retried OOM) alongside a valid chunk.
                if let Ok(mut last) = state.last_error.lock() {
                    last.take();
                }
                // The stream continues: hand the receiver back for the
                // next call.
                if let Some(rx) = rx {
                    match state.rx.lock() {
                        Ok(mut guard) => *guard = RxState::Ready(rx),
                        Err(_) => {
                            // Poisoned lock: record why so the final null is not
                            // mistaken for clean EOF.
                            if let Ok(mut last) = state.last_error.lock() {
                                *last = Some("stream receiver mutex poisoned".to_owned());
                            }
                        }
                    }
                }
                Box::into_raw(Box::new(StreamChunk { data: buf, len }))
            }
            Some(Err(e)) => {
                // Record the failure so hosts can distinguish a truncated
                // stream from a clean end-of-body via
                // `eggfetch_response_stream_error`.
                if let Ok(mut last) = state.last_error.lock() {
                    *last = Some(e.to_string());
                }
                state.finish();
                ptr::null_mut()
            }
            None => {
                state.finish();
                ptr::null_mut()
            }
        }
    })
}

/// Get the error that ended the stream early, if any.
///
/// Returns null on a clean end, before completion, or for an invalid handle;
/// otherwise a newly allocated C string the caller frees with
/// [`crate::handle::eggfetch_string_free`].
///
/// # Safety
/// `handle` must be a valid, non-freed streaming response handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_response_stream_error(
    handle: *const StreamingResponseHandle,
) -> *mut std::os::raw::c_char {
    crate::ffi_guard!(ptr::null_mut(), {
        let Some(handle) = handle.as_ref() else {
            return ptr::null_mut();
        };
        let Ok(last) = handle.state.last_error.lock() else {
            return ptr::null_mut();
        };
        match last.as_ref() {
            Some(message) => crate::handle::FfiString::from_string(message.clone())
                .map_or_else(ptr::null_mut, crate::handle::FfiString::into_raw),
            None => ptr::null_mut(),
        }
    })
}

/// Free a stream chunk.
///
/// # Safety
///
/// - `chunk` must have been returned by [`eggfetch_response_stream_next`].
/// - Passing a null pointer is a no-op.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_stream_chunk_free(chunk: *mut StreamChunk) {
    crate::ffi_guard!((), {
        if !chunk.is_null() {
            let c = Box::from_raw(chunk);
            if !c.data.is_null() && c.len > 0 {
                // A chunk this API allocated always had a computable
                // layout, so failure here implies caller corruption;
                // leak rather than abort the host process.
                if let Ok(layout) = std::alloc::Layout::array::<u8>(c.len) {
                    std::alloc::dealloc(c.data, layout);
                }
            }
        }
    });
}

/// Cancel an in-progress streaming response.
///
/// Subsequent [`eggfetch_response_stream_next`] calls return null. A parked
/// reader wakes immediately through the cancellation watch; may be called from
/// any thread while `next` is blocked.
///
/// # Safety
/// `handle` must be a valid, non-freed streaming response handle.
#[no_mangle]
pub unsafe extern "C" fn eggfetch_response_stream_cancel(handle: *mut StreamingResponseHandle) {
    crate::ffi_guard!((), {
        let Some(handle) = handle.as_ref() else {
            return;
        };
        // Publish on the watch receiver to wake a parked `next`; `send_replace`
        // records the flag even with no live receivers.
        handle.state.cancel_tx.send_replace(true);
    });
}
