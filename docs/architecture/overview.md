# Architecture Overview

eggfetch is a Rust-native async HTTP client engine with Python bindings, a CLI tool, C ABI bindings, and a Node.js prototype. The core crate owns all HTTP behavior except the small shared CONNECT wire primitive; every other crate is a thin adapter that delegates to it.

This document is the bird's-eye view: what each discrete module, tool, and capability does, how they fit together, and where to go for a focused review. Each section ends with a link to a dedicated deep-dive document in this directory.

## Table of Contents

- [Design Principles](#design-principles)
- [Workspace Layout](#workspace-layout)
- [Crate Dependency Graph](#crate-dependency-graph)
- [How to Use This Documentation](#how-to-use-this-documentation)
- [Modules](#modules)
  - [eggfetch-http-connect (the shared CONNECT wire primitive)](#eggfetch-http-connect-the-shared-connect-wire-primitive)
  - [eggfetch-core (the engine)](#eggfetch-core-the-engine)
  - [eggfetch-cli (the CLI)](#eggfetch-cli-the-cli)
  - [eggfetch-python + compat facades](#eggfetch-python--compat-facades-the-python-bindings)
  - [eggfetch-ffi (the C ABI)](#eggfetch-ffi-the-c-abi)
  - [eggfetch-node (the Node.js prototype)](#eggfetch-node-the-nodejs-prototype)
  - [eggfetch-bench (benchmarks)](#eggfetch-bench-benchmarks)
- [Tools](#tools)
  - [Validation entry point (`scripts/check.sh`)](#validation-entry-point-scriptschecksh)
  - [Compatibility tooling (`compat/` + `scripts/`)](#compatibility-tooling-compat--scripts)
  - [Fuzzing (`fuzz/`)](#fuzzing-fuzz)
  - [HTTP/3 qualification (`qualification/http3/` + `scripts/h3_*.py`)](#http3-qualification-qualificationhttp3--scriptsh3_py)
  - [Examples (`examples/`)](#examples-examples)
  - [Skill workflows (`.skills/`)](#skill-workflows-skills)
- [Capabilities](#capabilities)
  - [Protocols (H1/H2/H3)](#protocols-h1h2h3)
  - [Pooling, timeouts, observability](#pooling-timeouts-observability)
  - [TLS, proxy, SOCKS, UDS](#tls-proxy-socks-uds)
  - [Auth, redirect, retry](#auth-redirect-retry)
  - [Cookies, multipart, compression](#cookies-multipart-compression)
  - [Streaming, trailers, upgrades (101/SSE/WS)](#streaming-trailers-upgrades-101ssews)
  - [HTTPX compatibility facades](#httpx-compatibility-facades)
  - [Security posture](#security-posture)
- [Deep-Dive Index](#deep-dive-index)
- [Cross-Cutting Concerns](#cross-cutting-concerns)
- [Request Lifecycle (Summary)](#request-lifecycle-summary)
- [Key External Dependencies](#key-external-dependencies)
- [Current Status](#current-status)

## Design Principles

1. **Single networking implementation** — all HTTP logic lives in `eggfetch-core` plus the small `eggfetch-http-connect` CONNECT wire primitive it owns. CLI, Python, FFI, and Node never touch the network directly.
2. **Async-first** — the Rust engine is async-only (tokio). Synchronous APIs are adapter-layer concerns that block on the async engine (Python sync releases the GIL; Node prototype uses `spawn_blocking` over FFI).
3. **Feature-gated modularity** — default is HTTP/1.1 + Rustls TLS with the high-level URL API plus logical retry, redirect following, and Basic auth. HTTP/2, HTTP/3, cookies, compression, multipart, and proxy are opt-in via Cargo features; the `proxy` feature selects `native-http1` rather than the `http1` alias, so proxy support does not pull the logical-retry/redirect/Basic-auth policy bundle; `native-http1`/`native-http2` without `high-level-url` select the low-level `http::Request` transport without `url`/`idna`/ICU (retaining advanced routing). The lean Bearer-only profile selects `standard-http1` + `tls-rustls` (transport + standard route + URL API without `advanced-routing` or the `logical-retry`/`redirects`/`basic-auth` policy bundle) for single-attempt 3xx-passthrough standard-route clients.
4. **Security by default** — `unsafe_code = "forbid"` workspace-wide (only `eggfetch-ffi` and `eggfetch-node` override to `"allow"` for FFI/N-API), credential redaction, CR/LF injection prevention, fail-closed TLS translation.
5. **Typed reconstruction, no silent drops** — request rebuilds for retry/redirect go through exhaustive helpers (`RequestParts::retry_request`, `advance_redirect_hop`); a new field must fail to compile, never be silently dropped. (`into_request` is a test-only round-trip anchor, not a live dispatch path.)

## Workspace Layout

```
eggfetch/
├── Cargo.toml          # Workspace root (resolver v3, 7 member crates)
├── crates/
│   ├── eggfetch-http-connect/  Shared CONNECT wire primitive (no sockets/TLS/retry)
│   ├── eggfetch-core/      Async HTTP engine — all networking lives here
│   ├── eggfetch-cli/       CLI binary — argument parsing, output formatting
│   ├── eggfetch-python/    Python bindings via PyO3/maturin (+ compat facades;
│   │                       neutral `_ssl_context` interop and shared prep)
│   ├── eggfetch-ffi/       C ABI bindings — opaque handle pattern
│   ├── eggfetch-node/      Node.js N-API prototype (wraps FFI)
│   └── eggfetch-bench/     Criterion benchmarks (not published)
├── compat/                 Versioned compatibility profiles (httpx/0.28.1,
│                            httpx2/2.12.0, httpx/1.0-preview) + downstream
│                            fixtures, shim, and controlled-replacement suites
├── docs/
│   ├── architecture/       This directory — internal architecture docs
│   ├── concepts/           User-facing concept guides (lifecycle, TLS, proxy…)
│   ├── python|rust|cli|   Per-surface user guides
│   ├── reference/          Compatibility/feature/error matrices
│   └── verification-policy.md  Normative CI/verification/release policy
├── examples/               Python sync/async consumer examples
│                           (`python_sync.py`, `python_async.py`); core Rust
│                           quickstart lives at
│                           `crates/eggfetch-core/examples/quickstart.rs`
├── fuzz/                   cargo-fuzz (12 targets) + corpus + regressions
├── plans/                  Milestone plans and roadmap (historical record)
├── qualification/http3/    H3 machine-readable corpus + runners (opt-in)
├── qualification/embedded/ Tiny downstream footprint fixtures (opt-in, non-product)
├── qualification/embedded-custom-dialer/ External-style native transport fixture
├── qualification/native-http-body-tls/ External-style frame/TLS fixture
├── qualification/native-tower-service/ External-style Tower/Tonic 0.14.6 fixture
└── scripts/                check.sh tiers, manifest/compare, H3 + embedded runners,
                            doc checkers, wheel/package validators
```

## Crate Dependency Graph

```
eggfetch-http-connect
        |
        v
eggfetch-core  ←  eggfetch-cli
               ←  eggfetch-python (via PyO3)
               ←  eggfetch-ffi  ←  eggfetch-node (via napi-rs)
eggfetch-bench → eggfetch-core (dev-only harness, not published)
```

**Hard rules** (see `AGENTS.md`): `eggfetch-core` has no PyO3/clap/CLI parsing; `eggfetch-cli`/`eggfetch-python` have no direct hyper/tokio TCP — all I/O through core. `eggfetch-http-connect` is the only exception: it owns generic CONNECT wire bytes with no sockets, TLS, retry, or client policy. No parallel sync networking path; Python sync blocks on the async engine with GIL released.

## How to Use This Documentation

This `overview.md` is the entry point. For a focused review of any component, follow the links in the [Deep-Dive Index](#deep-dive-index). Each deep-dive document is self-contained and links back here.

**Review workflow:**

1. Start here for the bird's eye view of all modules, tools, and capabilities.
2. Pick a component from the Deep-Dive Index to understand implementation details.
3. For cross-cutting concerns (security, features, dependencies), see [Cross-Cutting Concerns](#cross-cutting-concerns).

**Navigation between docs:** Every deep-dive document links back to this overview. Cross-references between related deep-dives are included where relevant (e.g., `core-engine.md` links to `core-body-streaming.md` for body details).

## Modules

### eggfetch-http-connect (the shared CONNECT wire primitive)

Small publishable crate with no sockets, TLS, retry, or client policy. It owns CONNECT authority formatting (`ConnectTarget`), byte-oriented request serialization (`encode_connect_request`, `basic_auth_value`), caller-provided response limits (`ConnectResponseLimits`), bounded response-head parsing over a caller-owned `BufReader` (`read_connect_response_head`, behind the default `async-io` feature), and a runtime-free complete-head parser (`parse_connect_response_head` returning a `CompleteConnectResponse` with `ConnectHeadSyntax`, `ConnectHttpVersion`, and the exact consumed boundary). With `--no-default-features` the crate has no Tokio dependency; default consumers keep `async-io`. It is owned by the `proxy` feature (absent from non-proxy profiles); `eggfetch-core` wraps it with proxy dialing/TLS, phase timeouts, exact status policy, rejection bodies, origin TLS, and pooling. See `crates/eggfetch-http-connect/src/lib.rs`.

### eggfetch-core (the engine)

All HTTP behavior lives here (top-level modules plus `transport/`, `stream/`, and `pipeline/` trees), except the CONNECT wire bytes owned by `eggfetch-http-connect`. This is the single authority for networking — no other adapter crate performs I/O.

| Module | Public? | Purpose |
|--------|---------|---------|
| `client` | Yes | `Client`, `ClientBuilder` — entry point for all requests. Holds hyper client families (standard, direct/specialized, UDS, SOCKS, SNI-override, resolved-destination, forward/CONNECT, H3) plus pool and config. Builder pattern with comprehensive configuration. |
| `request` | Yes (requires `high-level-url`) | `Request`, `RequestBuilder`, `ProxyOverride` — fluent string-URL construction (`header()`, `query()`, `body()`, `json()`, `timeout()`, `auth()`, `decompress()`, `proxy(&Proxy)` / `without_proxy()` / `proxy_target_addresses()`, `retry()`, `resolved_addresses()` — the last requires `advanced-routing` and is absent from lean profiles). `without_retry()` and `redirect_policy()` are available in every profile; they are disable switches, so a caller must be able to express them where the corresponding capability is compiled out. `send()` delegates to the crate-internal client dispatch. Protocol-neutral `ResolvedTarget`/`TransportHints`/`NativeRequestOptions` live in `transport_hints` so the native slice compiles without `url`; hints survive retry reconstruction, while same-origin redirects retain `resolved_target` + `proxied_target` and clear `target`/`sni_hostname`/`trace`, and cross-origin redirects fail closed. See also the `transport_hints` row below. |
| `response` | Yes (requires `high-level-url`) | `Response`, `HistoryEntry` — status, version, headers, URL, body, redirect history, trailers (`trailers()` after EOF). Consumption: `bytes()`, `text()`, `bytes_stream()`, `raw_bytes_stream()`, `text_lines()`. |
| `body` | Yes | `RequestBody`, `ResponseBody`, `NativeResponseBody`, `BoxBytesStream`, `SharedTrailers` — single-consumption body model. Request: `Empty \| Bytes \| Stream`. Response: `Buffered \| Streaming \| EncodedStreaming \| Consumed`. Streaming bodies hold an `Arc<PoolGuard>` lease (internal crate-private `PoolGuardArc` alias) until terminal `Err`/EOF via the fused `LeasedResponseStream`; buffered bodies drop the lease at finalization, before the caller reads. Trailers populate without buffering via shared store. Per-chunk timeouts are enforced by the crate-private `BodyTimeoutStream` (via `body_timeout_stream`) / `WriteTimeoutStream` (via `write_timeout_stream`) wrappers. |
| `native_request` | Yes | `NativeRequestBuilder` — URL-free request builder over a caller-supplied `http::Uri` (`Client::get_uri()` / `post_uri()` / `request_uri()`). Dispatches through the native frame-preserving transport: exactly one attempt, no redirects, no logical retries, no cookies, no authentication, no response decompression. The caller owns IDNA/punycode conversion. |
| `service` | Yes | `NativeHttpService` — always-ready `tower_service::Service` adapter over native frame execution. |
| `headers` | Yes | `Headers` — case-insensitive header map wrapper around `http::HeaderMap`. |
| `error` | Yes | `Error` enum, `RequestFailure` opt-in detail wrapper, `NetworkFailureKind` classifier, and `Result<T>` alias. Comprehensive taxonomy (`InvalidUrl` … `Http2*`, `H3*`, `ResolvedTargetRedirect`, JSON errors, `TraceCallbackAborted`) with `kind()` returning static strings for programmatic matching. |
| `auth` | Yes | `AuthScheme`, `BasicAuth` (requires `basic-auth`), `BearerAuth` — CR/LF injection prevention, redacted `Debug`/`Display`. Precedence: request > disabled > client > none. Bearer needs no Base64 and stays available in the lean profile. |
| `compression` | Yes | `ContentCoding`, `DecompressionLimit` — streaming decompression (gzip, brotli, zstd, deflate). Zip-bomb protection via max decoded size and ratio. |
| `cookie` | Yes | `CookieJar`, `Cookie`, `SameSite` — RFC 6265 jar with domain/path matching, cross-origin stripping, thread-safe storage. (cfg `cookies`) |
| `http_version` | Yes | `HttpVersionPolicy` — HTTP/1.1, HTTP/2, HTTP/3 negotiation (`Http1Only` / `Auto` / `Http2Only` / `Http3Only`). H2 gating is on `transport-http2` (reachable via the `http2` alias or `native-http2`/`standard-http2`); without it `Http2Only`/`Auto` downgrade to H1. |
| `limits` | Yes | `Limits` — logical in-flight limits (`max_in_flight_requests*`, aliases `max_connections*`) + physical idle caps. |
| `multipart` | Yes | `Multipart`, `Boundary`, `Part`, `PartBody`, `MultipartEncoder` — streaming multipart/form-data with known-length optimization. (cfg `multipart`) |
| `network_stream` | Yes | `NetworkStream`, `UpgradedStream`, `UpgradedStreamVariant` (`Tcp`/`Tls`/`Adapter`), `ConnectionMetadata`, `TlsInfo`, `ExtraInfo` — writable IO for 101 only; direct upgrades carry real addrs/TLS, UDS reports `Unix` without IPs, opaque stays unavailable. |
| `pool` | Yes | `Pool`, `PoolConfig`, `PoolGuard`, `PoolMetrics` — semaphore-based concurrency limiter keyed by crate-internal `OriginKey` (`(scheme, host, port)` + proxy route `(proxy scheme/host/port, is_tunnel)`; host lowercased, default ports normalized; `None` origin when only the global permit is taken). Native origins come from crate-internal `http_origin::HttpOrigin` (`http::Uri`); the high-level `OriginKey::from_url` adapter reduces to the same components. |
| `transport/metrics` | Yes | `TransportMetrics`, `TransportSnapshot` (+ `H3CloseKind`, `H3CloseSummary`, `H3ConnectionDiagnostic`, `H3RouteKind` under `http3`) — connector/DNS/TLS, UDS/proxy, physical admission waits/timeouts/live/high-water, established I/O inactivity timeouts, H3 creation/eviction, Alt-Svc learned/expired/cleared/rejected, H3 attempted/suppressed/fallback/drain/close/reconnect, 101 upgrades. Separate from `PoolMetrics`; physical Hyper reuse is not represented as a logical permit metric. |
| `proxy` | Yes | `Proxy`, `ProxyConfig`, `ProxyAuth`, `NoProxy`, `NoProxyRule`, `ProxyDecision` — HTTP forwarding, HTTPS CONNECT tunneling, SOCKS5. Per-request override model. (cfg `proxy`) |
| `redact` | Yes | `redact_headers()`, `SENSITIVE_HEADERS` plus `redact_url()`/`redact_url_string()` (require `high-level-url`) — centralized secret redaction for all `Debug`/`Display`/error output. |
| `redirect` | Yes | `RedirectPolicy`, `RedirectDowngradePolicy`, `is_redirect_status()`, `redirect_method()`, and `drops_body_on_redirect()` are available in every profile. The URL-based helpers — `check_downgrade()`, `is_https_downgrade()`, `check_https_downgrade()`, `build_redirect_request()`, and `build_redirect_request_with_redirect_policy()` (the live pipeline uses the crate-private `build_redirect_request_with_policy`) — require `high-level-url`. Method rewrites (303→GET), cross-origin header stripping, and body replayability checks run only when the `redirects` pipeline is compiled in; the lean profile returns 3xx without following. |
| `retry` | Yes (requires `logical-retry`) | `RetryPolicy`, `RetryPolicyBuilder`, `BackoffPolicy`, `MethodPolicy`, `StatusPolicy`, `RetryCause` — exponential backoff+jitter, `Retry-After` support. Default retryable methods are `GET`/`HEAD`/`OPTIONS` only (POST/PUT/PATCH/DELETE off by default). Absent in the lean profile, which dispatches once. |
| `timeout` | Yes | `Timeout`, `TimeoutBuilder`, `TimeoutPhase` — 7 phases (Pool, Connect, ProxyConnect, ProxyTls, Write, Read, Total). Request-level overrides merge with client-level per-field. |
| `tls` | Yes | `TlsConfig`, `TlsConfigBuilder`, `TlsVersion`, `TrustStore`, `ClientIdentity` — replacement or additional CA roots, mTLS certs, verification toggle, version bounds. |
| `trace` | Yes | `TraceObserver`, `TraceEvent` — synchronous lifecycle callbacks; coroutine callbacks rejected at adapters. |
| `transport_hints` | Yes | `ResolvedTarget`, `TransportHints`, `NativeRequestOptions` — protocol-neutral wire overrides (SNI hostname, pinned resolved destination, trace) usable without `high-level-url`. |
| `pipeline/` | No (crate-private `mod`) | Lifecycle orchestration split by responsibility (`mod` entry points): `retry` (retry loop/backoff/discard drain, requires `logical-retry`) → either `redirect` (redirect loop, shared hop builder, requires `redirects`) or `lean` (single-hop dispatch when `redirects` is absent) → `prepare` (`PreparedRequest` normalization, pool acquisition) → `route` (crate-private `select_route()`) → `hyper_dispatch` (requires `transport-http1`/`transport-http2`) / `proxy_dispatch` (requires `proxy`) / `h3_dispatch` (requires `http3`) → `finalize` (common post-transport policy, requires `high-level-url`). The redirects-enabled fast path, the redirect-enabled first hop, and the feature-absent `lean` path all share one crate-private `HopBuildParams` builder in `pipeline::hop` (ungated, so the lean profile can use it); the `lean` path differs only in what it does after preparation. Shared discard drain lives in `mod` (requires `logical-retry` or `redirects`). |
| `transport` | Mixed | `mod` (Hyper client aliases), `dialer` (public caller-owned raw-stream seam plus private Hyper adapter), `datagram` (under `http3`: public caller-owned fixed-target `DatagramDialer`/`DatagramRoute` contract plus the crate-private bounded Quinn `AsyncUdpSocket` bridge), `lifecycle` (physical admission and established-I/O guards), `direct`, `direct_connector` (socket options + local bind), `proxy`, `socks` (per-route persistent pools), `uds`, `http3` (QUIC/draining, explicit `H3DispatchError`), `alt_svc` (authenticated cache + suppressor), `connect`, `connect_timeout`, `metrics`, plus crate-internal `hyper_client` (centralized Hyper construction) and `standard_resolver` (typed DNS evidence for failure classification). `direct` owns the shared Hyper response lifecycle (crate-private `finish_hyper_response`, `pub(crate)` `wrap_incoming`, `await_upgrade`). |
| `stream` | No (crate-private `mod`) | Per-chunk timeout wrappers (crate-private `BodyTimeoutStream` via `body_timeout_stream` in `stream::body_timeout`, `WriteTimeoutStream` via `write_timeout_stream` in `stream::write_timeout`). |
| `h2_headers` | No | HTTP/2 forbidden-header stripping. |
| `response_decode` | No | Content-Encoding parsing and decompression dispatch. |

**Deep dive:** [core-engine.md](core-engine.md) · [core-body-streaming.md](core-body-streaming.md) · [core-timeout-pool.md](core-timeout-pool.md) · [core-auth-redirect-retry.md](core-auth-redirect-retry.md) · [core-tls-proxy-protocols.md](core-tls-proxy-protocols.md) · [core-cookies-multipart-compression.md](core-cookies-multipart-compression.md)

### eggfetch-cli (the CLI)

Thin binary over `eggfetch-core` (enables `cookies`, `multipart`, `proxy`,
`http3`, and `tls-aws-lc-pqc`; no compression decoders, no `http2` — it never
sends `Accept-Encoding`). Without a protocol flag the CLI selects
`Auto { allow_http3: false }` (TCP only); `--http3` is strict HTTP/3 and
`--http2` requires a build with that feature.
`main.rs` owns high-level orchestration; private CLI concerns are split across
`args.rs`, `input.rs`, `output.rs`, `files.rs`, and `errors.rs`:

- **Argument parsing**: clap-based (`#[derive(Parser)]`), maps flags to `ClientBuilder`/`RequestBuilder` calls
- **Body modes**: `--body`, `--body-file`, `--json`, `--form`, `--file @path`
- **Output formatting**: human, headers-only, JSON, NDJSON modes; streaming to stdout or file (`-o`)
- **Download mode**: filename derivation from URL/headers (`--download`)
- **Binary encoding**: `--base64` for binary bodies
- **Exit codes**: 8 codes (0=success, 2=usage incl. cert/hostname-verification config errors, 3=connect/TLS/pool/proxy transport, 4=timeout, 5=protocol, 6=status, 7=I/O, 130=interrupted via SIGINT handler) — 7 named constants plus the SIGINT path. `--proxy-auth`/`--no-proxy` require `--proxy`; `--follow`/`--no-follow` use `overrides_with` (both accepted, `--no-follow` wins).
- **Streaming**: body streams to stdout incrementally via `bytes_stream()`
- **Shell completions**: `--generate-completion` for bash/zsh/fish/powershell/elvish

**Deep dive:** [cli.md](cli.md)

### eggfetch-python + compat facades (the Python bindings)

Rust source modules via PyO3/maturin. Enables all core features including HTTP/2, HTTP/3, cookies, multipart, proxy, all compressions, and preferred hybrid TLS.

| Module | Purpose |
|--------|---------|
| `lib.rs` | Module registration + top-level functions (`get`, `post`, `put`, `patch`, `delete`, `head`, `options`, `request`) |
| `client.rs` | `Client` — sync adapter with persistent runtime. Blocks on async with GIL released. |
| `async_client.rs` | `AsyncClient` — async adapter targeting asyncio event loop. |
| `response.rs` | `PyResponse` — buffered response surface. |
| `headers.rs` | `PyHeaders` — header wrapper. |
| `auth.rs` | `BasicAuth`, `BearerAuth`, `NoAuth`. |
| `cookies.rs` | Cookie handling. |
| `proxy.rs` | Proxy configuration. |
| `retry.rs` | Retry configuration. |
| `timeout.rs` | Timeout configuration. |
| `tls.rs` | TLS configuration (`verify`, `cert` kwargs). |
| `multipart.rs` | `File` wrapper for multipart uploads. |
| `streaming.rs` | `StreamingResponse` public PyO3 wiring; private stream state/bridge/decoding and iterator implementations live under `streaming/`. |
| `conversion.rs` | Python↔Rust type conversion (shared by sync/async). |
| `request_preparation.rs` | Shared `prepare_client_config`/`apply_client_config` client setup (shared by sync/async). |
| `extensions.rs` | Request-extension extraction (`target`, `sni_hostname`, `trace`) into core `TransportHints`; native resolved destinations remain Rust-only. |
| `network_stream.rs` | `PyNetworkStream` (sync) / `PyAsyncNetworkStream` (async) behind `EitherNetworkStream`; `start_tls`, `get_extra_info`, and `is_upgraded`. Clones share one stream (Arc/Mutex); leading rewind bytes honored. |
| `trace_bridge.rs` | `PyTraceObserver` — wraps sync Python callables as core `TraceObserver`; rejects coroutines eagerly with `TypeError`. |
| `errors.rs` | Exception hierarchy: `EggfetchError` → `RequestError` (nesting `InvalidUrl`, `TimeoutException`, `NetworkError`, `ProtocolError`, `BodyError`, `ProxyError`, retry/H2/H3 errors) plus `HTTPStatusError`, `UnsupportedKwarg`, stream-state errors. |
| `limits.rs` | `PyLimits` — pool concurrency limits. |

Python package surface (`python/eggfetch/__init__.py` + `compat/`): native `Client`/`AsyncClient`, `Response`, `Headers`, `Cookies`, `Timeout`, `Limits`, auth types, streaming iterators, network-stream wrappers, top-level verbs, and a PEP 561 typing surface, plus versioned facades `eggfetch.compat.httpx` (0.28.1) and `eggfetch.compat.httpx2` (2.12.0). The native typing manifest reviews class members and semantic return contracts in addition to exports; installed-wheel validation checks the same surface. Generic SSL interop is owned by neutral `eggfetch._ssl_context`; the historical HTTPX private path is a shim only. SSE is Python framing over streamed responses; WebSocket uses wsproto over the core 101 `network_stream` — never raw sockets from Python. See [Capabilities](#httpx-compatibility-facades).

**Deep dive:** [python-bindings.md](python-bindings.md)

### eggfetch-ffi (the C ABI)

Sole `unsafe_code = "allow"` crate alongside Node (required for FFI):

| Module | Purpose |
|--------|---------|
| `handle` | Opaque handle type definitions (`*mut ClientHandle`, `*mut RequestHandle`, etc.) |
| `client` | Client creation and configuration |
| `request` | Request building |
| `response` | Response reading |
| `ffi_response` | Response data extraction for FFI |
| `error` | Error inspection |
| `builder` | Builder configuration helpers |
| `runtime` | Global tokio runtime management (`OnceLock<Runtime>`, crate-internal) |
| `streaming` | Streaming body support |
| `lib.rs` (crate root, not a submodule) | C API entry points, string/memory management (`ffi_guard!`), module declarations |

Thread safety: `ClientHandle` is `Send + Sync` (shared). `RequestHandle`, `ResponseHandle`, `ErrorHandle` are single-thread, single-use; `StreamingResponseHandle` shares its body state via `Arc<StreamState>` with cross-thread `cancel`/`next` support. Core defaults are `http1`, `tls-rustls`, `tls-native-roots`, and `tls-aws-lc-pqc`; adapter crates add `cookies`, `proxy`, `compression-gzip`, and their other required capabilities. `http2`/`http3`/`multipart`/more codecs remain opt-in at the core layer.

**Deep dive:** [ffi-and-node.md](ffi-and-node.md)

### eggfetch-node (the Node.js prototype)

Explicitly experimental prototype that wraps the blocking `eggfetch-ffi` surface inside `spawn_blocking` (string-only bodies, buffered responses, unstructured errors, stub declarations):

| Module | Purpose |
|--------|---------|
| `client` | `EggfetchClient` — wraps FFI client (raw-pointer handle) |
| `response` | Buffered response wrapper |
| `lib.rs` (crate root, not a submodule) | N-API module registration |

**Deep dive:** [ffi-and-node.md](ffi-and-node.md)

### eggfetch-bench (benchmarks)

Criterion-based harnesses (not published): shared `BenchServer` blocking test server in `src/lib.rs` plus benchmark-local `BenchProxy` forward fixture in `src/bench_proxy.rs`, three suites and two binaries in `benchmarks/` — `microbench` (core-internal), `e2e` (full-client), `resources` (resource-oriented), and `resource_monitor` (RSS regression monitor binary) + `native_streaming_tail` (manual direct-Hyper/native controls). Core built with `http1`, `http2`, `tls-rustls`, `tls-native-roots` (via default), `json`, `proxy` + cookies/multipart/all compressions.

**Deep dive:** [benchmarks.md](benchmarks.md)

## Tools

Tools are the scripts, suites, and workflows that validate, qualify, and document the modules above. They contain no product networking logic.

### Validation entry point (`scripts/check.sh`)

Single source of validation truth (CI repeats it on ubuntu-latest; see `docs/verification-policy.md`):

- **Tier 1** (`./scripts/check.sh`, required before every commit): the H3 qualification runner's unit self-test (`test_h3_qualification.py`; runner logic only, no H3 conformance claim), `cargo fmt --check`, the lint-suppression guard's own `--self-test` and the guard run (`check_lint_suppressions.sh`), adapter feature ownership (`check_adapter_features.py`), release version/ref validation (`test_validate_release_versions.py`), `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace --exclude eggfetch-python --all-features -- --test-threads=1` (single-threaded: RSS tests are concurrency-sensitive), eight-profile `public_api_contracts` (`cargo test -p eggfetch-core --test public_api_contracts`), the lean profile's behavioral contracts (`cargo test -p eggfetch-core --test lean_policy_tests` and `--test lean_route_tests` under `--no-default-features --features standard-http1,tls-rustls`), the feature-isolated profile whole-suite compile (`cargo check -p eggfetch-core --no-default-features --features standard-http1|standard-http2|native-http1|native-http2,tls-rustls --all-targets` — each profile must compile the whole core test suite, not only the portable behavioral targets), `maturin develop`, native API manifest (`check_native_python_api.py`), Python typing surface + fixtures (`check_python_typing_surface.py`, `check_python_typing.py`), `pytest crates/eggfetch-python/tests/ -q --ignore=…/compat`, compat smoke kernel (`test_imports.py`, `test_client.py`, `test_exceptions.py`, `test_corrective_kernel.py`), and the Node prototype check. Refuses to run outside an active venv with Python 3.10+ and the pinned tooling in `scripts/ci-requirements.txt`.
- **Tier 2** (`extended`, before release): full compat (`EGGFETCH_COMPAT_REQUIRED=1 pytest …/compat/ --strict-markers`), API oracle, feature matrix, feature tests, MSRV, docs, FFI, resource monitor, lifecycle, soak, downstream (release-blocking: fails closed without the operator-supplied artifact manifest), merge-lossless, benchmarks.
- **Tier 3** (`package`, before publish): crate packaging + wheel build/smoke/content validation and installed-wheel typing smoke.
- Helpers in the same directory: `check_doc_examples.py`, `check_doc_links.py`, `check_native_python_api.py`, `check_python_typing_surface.py`, `check_python_typing.py`, `check_wheel_typing.py`, `check_rust_public_api.py` (Tier 2 oracle), `check_lint_suppressions.sh` (scans `crates/` and `fuzz/`; rejects `warnings`, `clippy::all/pedantic/nursery/restriction` anywhere in the lint list of an `allow`, `deny` or `expect` attribute, with or without a `reason = "…"` field; specific lints need justifying comments), `validate_*` (package content, internal deps, release versions, wheel coverage), `wheel_smoke.py`, `stage_c_categories.py`.

**Deep dive:** [build-ci.md](build-ci.md)

### Compatibility tooling (`compat/` + `scripts/`)

- `compat/httpx/0.28.1/` and `compat/httpx2/2.12.0/`: pinned profiles (`profile.toml`), machine-readable API manifests (`reference-api.json`), allowed/resolved difference ledgers, parity cases, upstream test inventory, resource/performance budgets. Never hand-edit generated manifests — regenerate via `scripts/generate_httpx_api_manifest.py` + `scripts/compare_httpx_api_manifest.py`.
- `compat/httpx/1.0-preview/`: reconnaissance only (36-symbol manifest, delta notes, `preview-status.toml`, `redesign-notes.md`). No compatibility promise.
- `compat/downstream/`, `compat/httpx-replacement-source/`, `compat/httpx-shim/`, `compat/httpx-controlled-replacement/`: downstream behavioral fixtures, the single canonical `httpx` package source, and the two distribution packages that ship it (import shim and pinned-wheel replacement suite) with runners `scripts/run_downstream_compat.py`, `scripts/run_isolated_downstream.py`. The two packages carry identical runtime code and both set `__eggfetch_shim__ = True`, so the qualification identity check holds whichever one is installed. The shim's historical SHA log was removed from the profile comments in release-verification M007; the one SHA it named that the HTTPX ledger did not hold, `639bf186a71c054e11278d1b160ffe7a6f172c02`, is an HTTP/3 qualification binding and is recorded in `plans/http3-public-origin-spot-check-ledger.json` and `plans/http3-production-qualification-evidence.md`, not in the HTTPX ledger.

**Deep dive:** [python-bindings.md](python-bindings.md) (facade semantics) · [testing-fuzzing.md](testing-fuzzing.md) (compat suites)

### Fuzzing (`fuzz/`)

12 `cargo-fuzz` targets (`fuzz_alt_svc`, `fuzz_compression`, `fuzz_cookie`, `fuzz_headers`, `fuzz_multipart`, `fuzz_proxy`, `fuzz_proxy_response`, `fuzz_redirect`, `fuzz_retry`, `fuzz_timeout`, `fuzz_tls`, `fuzz_url`) plus `corpus/` seeds and `regressions/`, complemented by proptest property tests in core. Workflow and triage live in the fuzz-testing skill.

**Deep dive:** [testing-fuzzing.md](testing-fuzzing.md)

### HTTP/3 qualification (`qualification/http3/` + `scripts/h3_*.py`)

Machine-readable corpus (`corpus.json`), server manifests (`servers.example.json`), impairment matrix (`impairment-matrix.json`), and runners (`scripts/h3_qualification.py`, `scripts/h3_impairment.py`, `scripts/test_h3_qualification.py`). Deterministic loopback controls run in the normal Rust suite; independent-server, impairment, and public-origin qualification are opt-in and never routine CI gates. Local control-only run: `python3 scripts/h3_qualification.py --local-only --output /tmp/eggfetch-h3-local.json`. Tier 1 runs `scripts/test_h3_qualification.py` as a **runner self-test** only: it is a pure unit test of the runner's manifest and corpus validation, opens no socket, needs no QUIC peer, no `http3` feature and no artifact, and asserts nothing about H3 conformance. H3 stays experimental; the self-test changes no graduation criterion.

**Deep dive:** [core-tls-proxy-protocols.md](core-tls-proxy-protocols.md) (§ "Production Graduation Decision")

### Embedded footprint qualification (`qualification/embedded/` + `scripts/qualify-embedded-footprint.sh`)

Tiny downstream-style fixtures (`qualification/embedded/eggfetch-min`,
`eggfetch-json`, `eggfetch-default`, `reqwest-min`, `reqwest-json`,
`reqwest-default`, plus the control-using
`qualification/embedded-custom-dialer/`) plus a manual runner that gathers `cargo
tree` evidence and stripped release sizes. Opt-in, never a CI gate. The
current evidence record is [embedded-footprint.md](embedded-footprint.md):
full compatibility profiles are not a footprint win, while the lean
`standard-http1` profile is a measured improvement on its target — never
claim slimming beyond that record.

### Native HTTP body and TLS qualification (`qualification/native-http-body-tls/`)

An opt-in independent-crate fixture exercises public `http_body` DATA/trailer
frames, custom dialing, an explicitly selected Rustls provider, and additive
private trust. It is a bounded qualification fixture rather than a routine CI
matrix; run it with `cargo run --manifest-path
qualification/native-http-body-tls/Cargo.toml`.

### Native Tower service qualification (`qualification/native-tower-service/`)

The standalone fixture is pinned to Tonic 0.14.6 and compiles
`NativeHttpService` against the generic `GrpcService` transport boundary using
`tonic::body::Body`, then constructs a client with an explicit origin. It is
external-style qualification only: it enables Tonic `codegen` without Tonic
`transport`/`Channel`, server, or TLS features; Tonic and the full Tower
framework remain outside eggfetch-core; HTTP/2 selection remains ordinary
`HttpVersionPolicy`; and no server or code-generation pipeline is required.
Run it manually with:

```sh
cargo run --manifest-path qualification/native-tower-service/Cargo.toml
```

The fixture's `target/` output is ignored and must not be committed.

### Examples (`examples/` + `crates/eggfetch-core/examples/`)

`examples/python_sync.py` and `examples/python_async.py` — minimal
external-consumer smoke examples for the Python API.
`crates/eggfetch-core/examples/quickstart.rs` — minimal external-consumer
smoke example for the core crate API.

### Skill workflows (`.skills/`)

Task workflows that encode repo policy: `rust-development.md`, `python-bindings.md`, `cli-development.md`, `ffi-development.md`, `fuzz-testing.md`, `security-review.md`, `release-process.md`, `documentation.md`, plus `verification-qualification.md` (Tier 1/2/3 gates + exact-SHA qualification rule; language/crate skills defer to it for validation). Architecture entry point for agents is this overview.

## Capabilities

Capabilities are the user-visible behaviors. Each is implemented once in `eggfetch-core` and surfaced through the adapters above.

### Protocols (H1/H2/H3)

HTTP/1.1 (default), HTTP/2 via ALPN (plus h2c prior knowledge and `Http2Only` enforced at ALPN + `http2_only(true)` + `Connected::negotiated_h2()` layers), and experimental HTTP/3 over QUIC (pinned h3 0.0.8, bounded per-origin cache, shared connect budget with address fallback, phase-correct timeouts, keepalive-derived idle, authenticated Alt-Svc discovery with suppression/safe fallback/draining). CONNECT-proxy origin framing stays H1.1; H2 `stream_id` is metadata-only. H3 graduation gate/blockers: [core-tls-proxy-protocols.md](core-tls-proxy-protocols.md) § "Production Graduation Decision".

**Deep dive:** [core-tls-proxy-protocols.md](core-tls-proxy-protocols.md) · [feature-flags.md](feature-flags.md)

### Pooling, timeouts, observability

Semaphore-based logical in-flight concurrency (`max_in_flight_requests*`, `max_connections*` aliases) with per-origin limits and `PoolMetrics` (waits/cancellations), separate from `TransportMetrics` (connector/DNS/TLS attempts, physical admission/live/high-water and I/O timeout counters, H3 create/evict, Alt-Svc learned/expired/cleared/rejected, H3 attempted/suppressed/fallback/drain/close/reconnect, 101 counts; Quinn RTT/path/route snapshots on H3 builds). Native callers may additionally cap live physical Hyper connections and guard established Hyper I/O inactivity. Phase-aware timeouts: pool, connect, proxy-connect, proxy-TLS, write, read, total — with cancellation safety and per-request merges. Never synthesize native `total` from HTTPX facade timeouts.

**Deep dive:** [core-timeout-pool.md](core-timeout-pool.md)

### TLS, proxy, SOCKS, UDS

rustls with custom CA bundles, mTLS client certs, version policy, verification toggle; `ssl.SSLContext` translation is fail-closed (construction fingerprint; subclasses/unrepresentable state → `TypeError`; proxy TLS comes only from `Proxy(ssl_context=…)`). HTTP forwarding, HTTPS CONNECT tunneling, proxy auth, per-request override, `NO_PROXY` bypass (compat env parser vs richer native `NoProxy::parse()` — intentionally not unified). Forward and compatible CONNECT routes use bounded Hyper pools; SOCKS5 uses per-route persistent Hyper pools. UDS route for local sockets (requires `advanced-routing`; absent from lean profiles). Native callers may supply a client-scoped raw-stream `Dialer` (requires `advanced-routing`); eggfetch retains logical HTTP/TLS identity and rejects incompatible proxy, UDS, resolved-target, socket, and H3 combinations. Transport dispatch order `pipeline::prepare` + `pipeline::route`: UDS → custom dialer → direct → proxy/SOCKS → SNI → H3 → standard, sharing one post-transport policy (`pipeline::finalize`).

**Deep dive:** [core-tls-proxy-protocols.md](core-tls-proxy-protocols.md)

### Auth, redirect, retry

Basic (requires `basic-auth`)/Bearer with redaction and CR/LF rejection; precedence request > disabled > client > none; URL-embedded credentials rejected. Redirects (requires `redirects`): 303→GET rewrites, cross-origin stripping, buffered-body replay (one-shot streams rejected before next hop). Retry (requires `logical-retry`): policy-driven exponential backoff+jitter, `Retry-After`, per-method/status policies (POST/PATCH off by default), replay checks. Advanced routing (requires `advanced-routing`): custom Dialer, resolved-target pinning, SNI override, local-address/socket options, UDS. The lean profile (`standard-http1` + `tls-rustls`, without advanced routing or the three policy features) keeps Bearer auth, timeouts, body limits, pooling, TLS, and typed failures while dispatching once over the standard route and returning 3xx without following.

**Deep dive:** [core-auth-redirect-retry.md](core-auth-redirect-retry.md)

### Cookies, multipart, compression

RFC 6265 jar (domain/path matching, cross-origin stripping, thread-safe), streaming multipart/form-data with known-length optimization and part-header validation, and feature-gated streaming decompression (gzip/brotli/zstd/deflate) with zip-bomb limits (max size + ratio) and chained-decoder caps.

**Deep dive:** [core-cookies-multipart-compression.md](core-cookies-multipart-compression.md)

### Streaming, trailers, upgrades (101/SSE/WS)

Request/response bodies stream without eager buffering (`bytes_stream()`, `text_lines()`, raw-vs-decoded boundary). H1 chunked trailers, H2 trailing HEADERS, H3 trailing headers captured without buffering (`Response::trailers()` after EOF; duplicates preserved as received via `HeaderMap::get_all`). Only 101 responses own a writable `network_stream` in the user-facing `Response` (`response.extensions["network_stream"]`); pooled responses map to `None`, proxy CONNECT tunnels stay internal transport (consume via body iterator, never surfaced as `Upgraded`). `start_tls` allows only inner-`Tcp` variants. Sync `Client.stream()` yields `PyNetworkStream`, async yields `PyAsyncNetworkStream`; clones share one stream. SSE is Python framing over streamed responses; WebSocket uses wsproto over the core 101 stream.

**Deep dive:** [core-body-streaming.md](core-body-streaming.md) · [core-engine.md](core-engine.md) · [python-bindings.md](python-bindings.md)

### HTTPX compatibility facades

Two versioned, independent facades over the single engine that coexist without cross-mutation: `eggfetch.compat.httpx` (0.28.1) and `eggfetch.compat.httpx2` (2.12.0), each Stage C qualified on the exact executable SHA recorded in `plans/httpx-parity-correction-status.md` and `compat/*/profile.toml`; any executable or qualification-input change invalidates qualification. `compat/httpx/1.0-preview/` is reconnaissance only. Key mappings: timeouts map only `connect`/`read`/`write`/`pool` (preserve omitted-vs-`None`; reject bare `Timeout()`); proxy setup uses one monotonic deadline; `Proxy(headers=…)` rides the proxy leg only; sync trace callbacks ok, coroutines rejected. HTTPX2 adds `FunctionAuth`, `Origin`/`URL.origin`, `QUERY`, `Headers` merge operators, `alias_httpx()`, truststore OS-trust default, RFC 9110 renames, SSE (`EventSource`) + optional WS (`pip install httpx2[ws]`). Residuals are documented, not papered over (`docs/residual-differences.md`). See `README.md` § "HTTPX Compatibility" for the full delta list.

**Deep dive:** [python-bindings.md](python-bindings.md)

### Security posture

`cargo-deny` (`deny.toml`), secret redaction in all `Debug`/`Display`/`__repr__`/errors via `eggfetch_core::redact` (`authorization`, `proxy-authorization`, `cookie`, `set-cookie`), threat model, security reviews/findings, incident runbook, release checklist. See [Cross-Cutting Concerns](#cross-cutting-concerns).

## Deep-Dive Index

Each component has a dedicated document for detailed review:

| Component | Document | What It Covers |
|-----------|----------|----------------|
| **Core Engine** | [core-engine.md](core-engine.md) | Client, RequestBuilder, Response, pipeline lifecycle, error taxonomy |
| **Body & Streaming** | [core-body-streaming.md](core-body-streaming.md) | RequestBody, ResponseBody, streaming adapters, pool permit lifecycle |
| **Timeout & Pool** | [core-timeout-pool.md](core-timeout-pool.md) | Phase-aware timeouts, semaphore-based concurrency pool, origin keying |
| **Auth, Redirect & Retry** | [core-auth-redirect-retry.md](core-auth-redirect-retry.md) | Authentication, redirect following, retry with backoff |
| **TLS, Proxy & Protocols** | [core-tls-proxy-protocols.md](core-tls-proxy-protocols.md) | TLS config, HTTP proxy/CONNECT, SOCKS, UDS, HTTP/2, HTTP/3 + graduation gate |
| **Cookies, Multipart & Compression** | [core-cookies-multipart-compression.md](core-cookies-multipart-compression.md) | RFC 6265 cookies, multipart/form-data, decompression |
| **CLI** | [cli.md](cli.md) | Argument model, output modes, exit codes |
| **Python Bindings** | [python-bindings.md](python-bindings.md) | Sync/async adapter, PyO3 bridge, native + HTTPX/HTTPX2 facades, SSE/WS, upgrades |
| **FFI & Node** | [ffi-and-node.md](ffi-and-node.md) | C ABI handles, runtime bridge, N-API prototype |
| **Testing & Fuzzing** | [testing-fuzzing.md](testing-fuzzing.md) | Unit/integration tests, property tests, fuzz targets, compat suites |
| **Benchmarks** | [benchmarks.md](benchmarks.md) | Criterion suites, BenchServer harness, RSS regression monitor |
| **Free-Threaded Performance** | [free-threading-performance.md](free-threading-performance.md) | Measured GIL-versus-free-threaded throughput, scaling and latency evidence |
| **Embedded Footprint** | [embedded-footprint.md](embedded-footprint.md) | Downstream size/dependency evidence (manual, not CI) |
| **Build & CI** | [build-ci.md](build-ci.md) | CI pipeline, lint policy, MSRV, release process |

## Cross-Cutting Concerns

| Concern | Document |
|---------|----------|
| Feature flags reference | [feature-flags.md](feature-flags.md) |
| Dependency policy | [dependency-policy.md](dependency-policy.md) |
| Threat model | [threat-model.md](threat-model.md) |
| Security findings | [security-findings.md](security-findings.md) |
| Security reviews | [security-reviews.md](security-reviews.md) |
| Incident runbook | [incident-runbook.md](incident-runbook.md) |
| Release security checklist | [release-security-checklist.md](release-security-checklist.md) |

Normative verification tiers and complexity budget: `../verification-policy.md`. User-facing concept guides: `../concepts/`; compatibility/feature/error matrices: `../reference/`; known intentional deltas: `../residual-differences.md`.

## Request Lifecycle (Summary)

```
Client::send() [pub(crate); public surface is RequestBuilder::send()]
  → retry loop (`pipeline::retry::send_with_retry` via RequestParts::retry_request, total deadline shrinks)
    → either redirect loop (`pipeline::redirect::send_with_redirects`) or lean single-hop (`pipeline::lean::send_lean` when `redirects` is absent) — both via the shared `pipeline::hop` HopBuildParams builder
      → header merge (client defaults + request overrides)
      → hop build (cookies, auth, hints; retries preserve pins, same-origin redirects retain only the pin)
      → redirect transformation (single advance_redirect_hop step; the lean path has no redirect step)
      → preparation (`pipeline::prepare` → PreparedRequest)
        → accept-encoding / Content-Length / user-agent / H2 stripping / size check
        → proxy resolution + origin keying + pool acquisition
        → write-timeout wrapping + remaining-total/deadline computation
      → transport dispatch (crate-private `pipeline::route::select_route` → UDS / Custom Dialer / Direct / Proxy / SNI / H3 / Standard)
      → common post-transport policy (`pipeline::finalize`: Alt-Svc learning, decompression, decoded-size limit)
      → read timeout + pool lease attachment
```

Without `logical-retry`, `Client::send` enters at the redirect loop (or
at the lean single-hop `pipeline::lean::send_lean` when `redirects` is also
absent, returning 3xx without following and with empty history). The
remaining stages are identical in all profiles: the lean path uses the same
`pipeline::hop` `HopBuildParams` builder as the redirect path and differs only
in the absence of a redirect step.

Compatible forward-proxy and single-target CONNECT clients are cached by
connection-affecting route policy only. The request-local shrinking total
deadline remains outside those reusable connectors at the proxy dispatch
boundary, so stale-connection recovery cannot inherit another request's
timeout.

### Transport Dispatch Order

`send_single_request()` separates preparation from execution. After
`pipeline::prepare` builds a `PreparedRequest`, crate-private `pipeline::route::select_route()`
selects one declarative route (precedence unchanged, directly unit-tested):

1. **Unix Domain Socket** — when `ClientBuilder::uds_path()` is configured
2. **Custom dialer** — when `ClientBuilder::dialer()` is configured; the
   caller-owned stream is used for the logical destination and incompatible
   route controls reject before I/O
3. **Direct (single `TransportRoute::Direct` variant)** — two sub-conditions feed the same route when no proxy applies: (a) **static resolved destination**, when `RequestBuilder::resolved_addresses()` supplies caller-owned destinations used exactly with no DNS lookup (logical URL, Host, TLS certificate identity, and SNI remain authoritative; proxy, UDS, and H3 combinations reject before I/O); (b) **specialized direct**, when a direct connector (socket options / local address) is configured
4. **Proxy / SOCKS** — effective proxy or SOCKS path (SOCKS uses a
   per-route persistent Hyper pool)
5. **SNI override direct** — cached SNI-specific client when
   `TransportHints::sni_hostname` is set
6. **HTTP/3 (QUIC, experimental)** — `Http3Only` always; `Auto { allow_http3: true }` only
   when a fresh Alt-Svc alternative is cached and not suppressed (otherwise
   standard); `Auto { allow_http3: false }` never. Requires the `http3`
   feature (which implies `tls-rustls`). When `ClientBuilder::datagram_dialer()`
   is configured, this arm establishes its QUIC generation over the caller's
   fixed-target `DatagramRoute` rather than a direct endpoint (ADR-0007; see
   [core-tls-proxy-protocols.md](core-tls-proxy-protocols.md) § "Caller-owned
   datagram routing"). Graduation is **retained experimental** this milestone; blockers
   and evidence live in [core-tls-proxy-protocols.md](core-tls-proxy-protocols.md)
   (§ "Production Graduation Decision") and `tests/h3_interop_qualification.rs`.
7. **Standard Hyper direct** — default TCP path (also safe `Auto` fallback
   for pre-commit replayable H3 failures, same deadlines/TLS).

The lean `standard-http1`/`standard-http2` profiles compile only Proxy/SOCKS
(where enabled), H3 (where selected), and Standard; UDS/Custom/Direct/SNI arms and their
clients/caches are absent and pinned/SNI hints fail closed. Note `standard-*` + `proxy`
re-enables `advanced-routing` via `http1`, so that combination is no longer lean.

H3 never bypasses proxy rules because proxy routes are selected first. Static
destinations are deliberately not an SSRF policy: callers must validate their
own address authority and access policy.
All routes share one post-transport policy; UDS and specialized-direct
responses now flow through the same Alt-Svc learning (learnable routes
only), decompression, and lease handling as the standard path.

### Pool Permit Lifecycle

- Streaming response bodies hold a `PoolGuard` (via `Arc`) until terminal `Err`/EOF through the fused lease stream (or drop)
- Buffered responses release the permit at finalization, before the caller reads (they never hold a lease to EOF)
- Pool permits are keyed by origin: `(scheme, host, port)` + optional proxy route

## Key External Dependencies

| Crate | Role |
|-------|------|
| `hyper` 1.x + `hyper-util` | HTTP/1.1 and HTTP/2 engine |
| `hyper-rustls` | TLS connector integration |
| `rustls` 0.23 + `tokio-rustls` | Memory-safe TLS |
| `eggnet-tls` | Shared AWS-LC hybrid TLS provider construction (optional, `tls-aws-lc-pqc`) |
| `tokio` | Async runtime |
| `http` / `http-body` / `http-body-util` | HTTP types |
| `quinn` + `h3` + `h3-quinn` | QUIC/HTTP/3 (optional, pinned h3 0.0.8) |
| `pyo3` + `maturin` | Python bindings |
| `clap` 4 | CLI argument parsing |
| `napi-rs` | Node.js N-API bindings |
| `thiserror` | Error derive macros |
| `async-compression` | Streaming decompression |
| `cookie` | RFC 6265 cookie parsing |

Dependency policy (audits, bans, licenses): [dependency-policy.md](dependency-policy.md) + `deny.toml`.

## Current Status

Milestone scope (A–Z) is complete; the workspace is in corrective/maintenance
mode with current maintainer actions tracked in `plans/README.md`. The
coordinated 0.5.0 release is published (six crates, PyPI, signed `v0.5.0`,
GitHub Release), including the bounded complete CONNECT head parser and
runtime-free `eggfetch-http-connect` profile, preferred hybrid TLS,
experimental HTTP/3 discovery, and the compatibility/security fixes. The
publication closure record is
`plans/closure/release-verification/012-0-5-0-publication.md`; the 0.4.1
release remains the prior published release (`010-0-4-1-publication.md`).
Test counts change with every commit; the evidence bound to the qualified
executable SHA is recorded in
`plans/httpx-parity-correction-status.md`. MSRV is Rust 1.89
(`workspace.package.rust-version`; `rust-toolchain.toml` pins stable for
development, while Tier 2 validates exact Rust 1.89.0). CI enforces
`RUSTFLAGS=-D warnings` with pedantic clippy. Python support is 3.10–3.15
plus free-threaded 3.14t and 3.15t (asyncio only; Trio/AnyIO out of scope).

The `test-util` feature enables `tokio/test-util` for deterministic time testing in timeout-related tests.
