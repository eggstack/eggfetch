# Feature Flags

eggfetch-core uses feature flags to make protocol, TLS, and optional
request/response capabilities explicit. The default remains the ordinary
secure HTTP/1.1 client with Rustls, native roots preferred, and packaged
WebPKI roots available as a construction fallback, and preferred hybrid
X25519MLKEM768 key exchange via the shared AWS-LC provider. `--no-default-features`
is a supported API/build profile with no HTTP protocol implementation
selected; requests return a clear unsupported-feature error until `http1` or
`http2` is enabled.

See also: [overview.md](overview.md).

## Current Features

The following features are declared in `crates/eggfetch-core/Cargo.toml`:

```toml
[features]
default = ["http1", "tls-rustls", "tls-native-roots", "tls-aws-lc-pqc"]
transport-http1 = ["hyper/http1", "hyper-util/http1", "hyper-rustls?/http1"]
transport-http2 = ["dep:h2", "hyper/http2", "hyper-util/http2", "hyper-rustls?/http2"]
standard-route = []
advanced-routing = []
native-http1 = ["transport-http1", "standard-route", "advanced-routing"]
native-http2 = ["transport-http2", "standard-route", "advanced-routing"]
standard-http1 = ["transport-http1", "standard-route", "high-level-url"]
standard-http2 = ["transport-http2", "standard-route", "high-level-url"]
http1 = ["native-http1", "high-level-url", "logical-retry", "redirects", "basic-auth"]
http2 = ["native-http2", "high-level-url", "logical-retry", "redirects", "basic-auth"]
high-level-url = ["dep:url", "dep:percent-encoding"]
logical-retry = ["dep:getrandom", "dep:httpdate"]
redirects = []
basic-auth = ["dep:base64"]
tls-rustls = ["dep:hyper-rustls", "dep:pem-rfc7468", "dep:rustls", "dep:tokio-rustls", "dep:webpki-roots", "hyper-rustls/ring", "hyper-rustls/logging", "hyper-rustls/tls12"]
tls-native-roots = ["tls-rustls", "dep:rustls-native-certs"]
tls-aws-lc-pqc = ["tls-rustls", "dep:eggnet-tls", "rustls/aws_lc_rs", "rustls/prefer-post-quantum", "quinn?/rustls-aws-lc-rs"]
http3 = ["http1", "tls-rustls", "dep:quinn", "dep:h3", "dep:h3-quinn", "high-level-url"]
json = ["dep:serde", "dep:serde_json"]
compression-gzip = ["dep:async-compression", "async-compression/gzip", "dep:tokio-util", "tokio/io-util", "dep:flate2"]
compression-brotli = ["dep:async-compression", "async-compression/brotli", "dep:tokio-util", "tokio/io-util", "dep:brotli"]
compression-zstd = ["dep:async-compression", "async-compression/zstd", "dep:tokio-util", "tokio/io-util", "dep:zstd"]
compression-deflate = ["dep:async-compression", "async-compression/deflate", "async-compression/zlib", "dep:tokio-util", "tokio/io-util", "dep:flate2"]
cookies = ["dep:cookie", "high-level-url"]
multipart = ["dep:getrandom"]
proxy = ["native-http1", "tls-rustls", "tokio/io-util", "high-level-url", "dep:eggfetch-http-connect", "dep:base64"]
tracing = ["dep:tracing"]
test-util = ["tokio/test-util"]
```

`http1`/`http2` are compatibility aliases: they preserve the existing
high-level string/URL API plus logical retry, redirect following, and Basic
auth. The `proxy` feature selects `native-http1` rather than the `http1`
alias, so a consumer that only wants proxy support does not also compile
in the logical-retry, redirect, and Basic-auth policy bundle. `transport-http1`/`transport-http2` are primitive Hyper protocol
slices; `standard-route` is the ordinary DNS -> TCP/TLS path;
`advanced-routing` owns custom Dialer, DirectConnector / local-address /
socket options, resolved-target/pinned-address cache, SNI-override cache,
and UDS. `native-http1`/`native-http2` preserve their historical behavior
(transport + both route capabilities) for low-level `http::Request`/
`http::Uri` embedding; selecting them without `high-level-url` omits the
`url`/`idna`/ICU closure. `standard-http1`/`standard-http2` are lean
high-level recipes (transport + standard route + URL API without advanced
routing and without the policy bundle). `logical-retry`, `redirects`, and
`basic-auth` are coarse capability features: the lean profile selects
`standard-http1` without them for a single-attempt Bearer-only standard-route
client. Native callers own any IDNA/punycode conversion before constructing
`http::Uri`.

## Default Features

```toml
default = ["http1", "tls-rustls", "tls-native-roots", "tls-aws-lc-pqc"]
```

The defaults advertise HTTP/1.1, Rustls TLS, native-root loading and preferred
hybrid TLS (with verified classical compatibility). Cookies
are deliberately not enabled by the core default feature set; the Python
binding enables them for its public cookie API. `http1` can be selected alone
for a cleartext-only build. `tls-rustls` without `tls-native-roots` uses the
packaged WebPKI roots deterministically; `tls-native-roots` adds system-store
loading and is included in the default profile.

## Supported Core Profiles

These recipes make the intended capability boundary explicit. Unless noted,
the profiles exclude `http2`, `http3`, `json`, all compression features,
`cookies`, `multipart`, `proxy`, `tracing`, and `test-util`.

| Profile | Cargo recipe | Includes |
| --- | --- | --- |
| Ordinary default | `eggfetch-core = { version = "0.5" }` | H1, Rustls, native roots preferred with WebPKI construction fallback, preferred hybrid TLS |
| H1 cleartext | `default-features = false, features = ["http1"]` | HTTP/1.1 only; HTTPS is unavailable |
| H1 deterministic HTTPS | `default-features = false, features = ["http1", "tls-rustls"]` | H1, Rustls, packaged WebPKI roots; no system-store loading |
| H1 native-root HTTPS | `default-features = false, features = ["http1", "tls-rustls", "tls-native-roots"]` | H1, Rustls, native roots with WebPKI construction fallback; classical provider profile with default trust selection |
| H1 + native Rust JSON | `default-features = false, features = ["http1", "tls-rustls", "json"]` | Deterministic H1 HTTPS plus Serde request/response helpers; JSON is not in the default graph |
| H1 updater transport | `default-features = false, features = ["http1", "tls-rustls", "tls-native-roots", "proxy"]` | H1, Rustls, native roots with WebPKI fallback, explicit proxy routing (incl. opt-in `ProxyEnvironment`); excludes http2/http3/compression/cookies/multipart/json/tracing |
| H1 lean Bearer client | `default-features = false, features = ["standard-http1", "tls-rustls"]` | H1 standard-route, Rustls, packaged WebPKI roots, high-level URL API with Bearer auth, timeouts, body limits, pooling, TLS, and typed failures; omits advanced routing (`advanced-routing`: custom Dialer, resolved-target pinning, SNI override, local-address/socket options, UDS) and policy (`logical-retry`, `redirects`, `basic-auth`). 3xx returns without a second hop; each request dispatches once under the outer total deadline. |

Add `http2` to an H1/TLS profile for HTTP/2 ALPN and multiplexing. The
`http3` feature implies `http1` and `tls-rustls` but not `tls-native-roots`;
HTTP/3 remains experimental. The `proxy` feature likewise implies H1 and
Rustls because HTTPS proxy endpoints and tunnels need them. Add
`tls-native-roots` explicitly when those profiles should prefer the platform
trust store.

Native embedding slices (manual, not Tier 2 gates): replace `http1` with
`native-http1` (and `http2` with `native-http2`) and omit `high-level-url`
to build the `Client::execute_http_body`/`NativeHttpService` transport
without `url`, `idna`, ICU, or `percent-encoding`.

Proxy-only slice (manual, not a gated profile): select
`default-features = false, features = ["native-http1", "tls-rustls", "proxy"]`
for proxy routing without the `logical-retry`/`redirects`/`basic-auth`
policy bundle. It keeps `high-level-url` (the proxy feature lists it
explicitly), so the `url`/IDNA/ICU closure is still present; only the policy
bundle is gone. Because `proxy` keeps `high-level-url`, the string-URL
`RequestBuilder` API is usable in this slice; cookie handling and HTTP/3
still need the `cookies` and `http3` features. In the minimal slice above,
which omits `high-level-url`, built-in proxy, cookies, HTTP/3, and the
string-URL `RequestBuilder` API are all unavailable.
For the leanest standard-route native transport without advanced routing,
select `transport-http1` + `standard-route` (e.g.
`default-features = false, features = ["transport-http1", "standard-route", "tls-rustls"]`);
`native-http1` retains advanced routing for compatibility.

### Gate coverage

Every supported profile is compiled in isolation by the Tier 1 contract matrix
(`scripts/check.sh`, `tier1_rust_api_contracts`) and frozen by the Rust
public-surface oracle (`scripts/check_rust_public_api.py`, Tier 2). No
supported profile is covered only as a side effect of `--all-features`.

| Profile | Tier 1 contract matrix | Tier 2 public-surface oracle | Other gates |
| --- | --- | --- | --- |
| `default` (`http1`, `tls-rustls`, `tls-native-roots`, `tls-aws-lc-pqc`) | yes | yes | Tier 1 workspace tests and clippy run `--all-features`; Tier 2 feature matrix runs `cargo check --all-features` |
| `http1,tls-rustls` | yes | yes | Tier 2 feature matrix and the feature-gated tests (compression, proxy) build on this feature set |
| `http2,tls-rustls` | yes | yes | — |
| `standard-http1,tls-rustls` (lean) | yes | yes | Tier 1 lean behavioral suites `lean_policy_tests` and `lean_route_tests` run under this profile; the whole core test suite also compiles under this profile (each target that needs an excluded feature carries a file-level `#![cfg(...)]` gate) |
| `standard-http2,tls-rustls` (lean) | yes | yes | — |
| `native-http1,tls-rustls` | yes | yes | — |
| `native-http2,tls-rustls` | yes | yes | — |
| `--all-features` | yes | yes | Tier 1 workspace tests and clippy run `--all-features`; Tier 2 feature matrix runs `cargo check --all-features` |

The contract matrix runs the `public_api_contracts` fixture, which owns
compile shape, not runtime behavior. The lean behavioral suites are the only
core suites whose *behavior* runs under the lean profile; the remaining core
test targets now also *compile* under it. Every target that exercises a
feature the lean profile excludes carries a file-level `#![cfg(...)]` gate
naming exactly that feature (`redirects`, `logical-retry`,
`advanced-routing`), so the target compiles to an empty test binary in a
profile that omits it and is unchanged in the default profile and under
`--all-features`. The gate is per-file and feature-specific, never a blanket
profile check.

The oracle freezes each profile's public surface in
`compat/rust-public-api/<profile>.txt`. The H1 and H2 members of each family
differ only in the selected transport, which is private, so their snapshots are
byte-identical: `http1`/`http2`, `standard-http1`/`standard-http2`, and
`native-http1`/`native-http2`. The lean and native families are not identical
to each other, so the oracle does discriminate profile surfaces.

## Feature Reference

### http1

**Status:** implemented.
High-level HTTP/1.1 surface: `native-http1` transport plus `high-level-url`
string/URL API plus `logical-retry`, `redirects`, and `basic-auth` policy
capabilities. For the transport-only slice without `url`, select
`native-http1` directly. For a Bearer-only single-attempt standard-route
client without advanced routing or retry/redirect/Basic machinery, select
`standard-http1` + `tls-rustls`. `http1` alone (without TLS) is cleartext-only.

### http2

**Status:** implemented.
High-level HTTP/2 surface: `native-http2` transport plus `high-level-url`
plus `logical-retry`, `redirects`, and `basic-auth` (same policy bundle as
`http1`).
When enabled, the client can negotiate HTTP/2 via ALPN for HTTPS connections. The `HttpVersionPolicy` enum controls which protocol versions are advertised. `Auto` (default) advertises both `h2` and `http/1.1`; `Http2Only` advertises only `h2`; `Http1Only` advertises only `http/1.1`. Without this feature, `Http2Only` and `Auto` silently downgrade to `Http1Only`. The Python crate exposes `Client(http2=True)` and `AsyncClient(http2=True)` for enabling HTTP/2 negotiation, and `Client(http1=False, http2=True)` / `AsyncClient(http1=False, http2=True)` for HTTP/2-only prior-knowledge mode.

### native-http1 / native-http2

**Status:** implemented.
Low-level transport slices for `http::Request`/`http_body::Body` embedding
(`Client::execute_http_body`, `NativeHttpService`). They preserve the
historical behavior (primitive transport + standard route + advanced
routing) without the high-level URL layer. Select without `high-level-url`
for minimal embedding builds without `url`/`idna`/ICU. Existing
`http1`/`http2` names retain their high-level behavior; use the `native-*`
names only when explicitly omitting the URL layer but retaining advanced
routing. For standard-route-only native transport without advanced routing,
select `transport-http1`/`transport-http2` + `standard-route` directly.

### transport-http1 / transport-http2

**Status:** implemented.
Primitive Hyper protocol slices owning only the `hyper`/`hyper-util`/
`hyper-rustls` protocol flags. Every H1/H2 route builds on these. Combined
with `standard-route` (and optionally `high-level-url` via `standard-http1`/
`standard-http2`) for lean standard-route clients, or with `native-http1`/
`native-http2` for full compatibility profiles.

### standard-route / advanced-routing

**Status:** implemented.
Routing capability markers. `standard-route` is the ordinary DNS -> TCP/TLS
Hyper path (typed DNS/refused/connect provenance, connect/total/read/write
timeouts, pooling, TLS verification, body caps, cancellation).
`advanced-routing` owns custom `Dialer`, DirectConnector / local-address /
socket-option route, resolved-target/pinned-address cache, SNI-override
cache, and UDS. `native-http1`/`native-http2` enable both; the lean profile
enables only `standard-route`. Advanced builder methods (`dialer`,
`local_address`, `socket_options`, `uds_path`, `resolved_addresses`) and the
`Dialer`/`SocketOption` re-exports are absent without `advanced-routing`;
pinned/SNI hints supplied via `TransportHints` fail closed with
`Unsupported` in lean profiles.

### standard-http1 / standard-http2

**Status:** implemented.
Lean high-level recipes: `transport-http1`/`transport-http2` + `standard-route`
+ `high-level-url`, without `advanced-routing` and without the
`logical-retry`/`redirects`/`basic-auth` policy bundle. Select with
`tls-rustls` for HTTPS. Each request dispatches once (`pipeline::lean::send_lean`)
under the outer total deadline; 3xx returns without following and with empty
history. Keeps Bearer auth, timeouts, body limits, pooling, TLS, and typed
failures.

### high-level-url

**Status:** implemented.
High-level string/URL request semantics backed by `url` (plus
`percent-encoding` for proxy auth decoding). Required by `Request`,
`RequestBuilder`, `Response`, redirects, cookies, and built-in proxy/HTTP/3
routing. Native callers provide a valid `http::Uri` and own any
IDNA/punycode conversion; the native path performs none.

A consumer that wants the *builder* API without this feature uses the
[Native request builder](#native-request-builder) instead.

### Native request builder

**Status:** implemented (no feature gate).
`Client::get_uri`, `Client::post_uri`, and `Client::request_uri` build a
request from an already-parsed `http::Uri` and return a
`NativeRequestBuilder`. The builder and its `Client` entry points are
available in every profile, including the minimal native slice, so a
consumer can build and dispatch a request without the `url`/`idna`/ICU
closure that `high-level-url` pulls in.

The native builder dispatches through the same frame-preserving transport as
`Client::execute_http_body`: exactly one attempt, no redirects, no logical
retries, no cookies, no authentication, no response decompression, and no
decoded-body limits. The built-in proxy and HTTP/3 routes reject native
frame bodies, and the caller owns IDNA/punycode conversion before
constructing the `http::Uri`.

The native builder is a separate type from the high-level
`RequestBuilder` on purpose. The high-level builder owns URL semantics
(query pairs, relative redirect resolution, cookie and proxy matching by
URL) and returns the high-level `Response`; the native builder owns only
the wire-level request and returns a plain `http::Response`. Keeping them
separate means a native consumer does not pull in the URL layer, and it
keeps the existing high-level signatures intact.

`NativeRequestBuilder::without_retry()` and
`NativeRequestBuilder::redirect_policy()` are available here for the same
reason they are available on the high-level builder: the native transport
already satisfies both assertions (one attempt, no redirect following), so
the setters let one request-building code path express the same
single-attempt contract in every profile.

### logical-retry

**Status:** implemented.
Logical retry orchestration: `RetryPolicy`/`RetryPolicyBuilder`,
`BackoffPolicy`/`MethodPolicy`/`StatusPolicy`, backoff/jitter
(`getrandom`), `Retry-After` HTTP-date parsing (`httpdate`), replay checks,
and the `ClientBuilder::retry` / `RequestBuilder::retry` APIs plus the
`pipeline::retry` loop. Enabled by the `http1`/`http2` compatibility
aliases; omitted by the lean profile, which dispatches once under the outer
total deadline. Hyper's distinct canceled-idle-request retry
(`retry_canceled_requests`) is transport policy and remains available in all
profiles.

`RequestBuilder::without_retry()` is available in every profile. It is a
disable switch, so a caller must be able to express "this request is not
retried" even where the retry engine is compiled out. With `logical-retry`
enabled it suppresses the client-level policy exactly as before; without it
there is no retry engine to disable, so the request is already dispatched
once and the call is a semantic no-op. The backing state is an always-present
`Request::retry_disabled` flag, which the gated retry loop consults.

### redirects

**Status:** implemented.
Redirect-following loop, hop reconstruction (`advance_redirect_hop`),
history (`Response::history`), and the `RedirectPolicy` /
`ClientBuilder::follow_redirects` / `max_redirects` / `redirect_policy` /
`RequestBuilder::redirect_policy` APIs. Enabled by the `http1`/`http2`
compatibility aliases; omitted by the lean profile, which returns 3xx
responses as ordinary responses with no second hop and no history.

`RedirectPolicy`/`RedirectDowngradePolicy` and
`RequestBuilder::redirect_policy()` are available in every profile. The
policy is a disable switch, so a caller must be able to name it and attach
it even where the redirect loop is compiled out. With `redirects` enabled the
override is honored exactly as before; without it there is no redirect loop,
so a stored policy has no effect and a 3xx response is returned unchanged.
The client-level `ClientBuilder::redirect_policy` stays gated on `redirects`,
because the client-level policy is the redirect loop's own default.

### basic-auth

**Status:** implemented.
Basic auth (`BasicAuth`, `AuthScheme::basic`, `AuthScheme::Basic`) and the
core `base64` dependency. Enabled by the `http1`/`http2` compatibility
aliases; omitted by the lean Bearer-only profile. Bearer auth
(`BearerAuth`, `AuthScheme::bearer`) needs no Base64 and remains available
without this feature. Proxy auth (`ProxyAuth`, CONNECT helpers) is owned
by the `proxy` feature's own `base64` edge plus the separate
`eggfetch-http-connect` crate.

### http3

**Status:** implemented (experimental).
Enables HTTP/3 support over QUIC. When enabled, the client can negotiate HTTP/3 using the `quinn` crate for QUIC transport and the `h3` crate for the HTTP/3 protocol layer. `HttpVersionPolicy::Http3Only` routes direct QUIC (strict); `Auto { allow_http3: true }` discovers via authenticated Alt-Svc (no fresh entry = H1/H2). QUIC mandates TLS 1.3, so this feature explicitly implies `http1` and `tls-rustls` for discovery/fallback and TLS. 0-RTT (early data) is disabled. The Python crate exposes `Client(http3=True)` and `AsyncClient(http3=True)`, plus `H3Error`, `H3ConnectError`, and `H3ProtocolError` exception types; native `http3=True` is strict H3, `http3=False` opts out, and omitting `http1`/`http2`/`http3` enables learned Alt-Svc discovery for subsequent requests. This feature is experimental; API surfaces may change as the QUIC/h3 ecosystem matures.

Hardened lifecycle policy (see [core-tls-proxy-protocols.md](core-tls-proxy-protocols.md)): bounded 64-entry per-origin QUIC cache with `OnceCell`-shared init and stale-eviction reconnect, multi-address fallback under one shared connect budget, phase-correct connect/total/read/write timeouts, keepalive-derived QUIC idle (default 30 s), pool-derived stream caps, no transport-level retries, plus separate bounded Alt-Svc cache/suppressor, pre-commit replayable-only safe fallback via `H3DispatchError`, and GOAWAY draining (pinned h3 0.0.8 `is_closing()`/`is_h3_no_error()`). `TransportMetrics::h3_diagnostics()` exposes bounded copied Quinn snapshots for HTTP/3 builds; unavailable stream counts are reported as `None`. Tests: `tests/h3_hardening.rs` + `tests/h3_alt_svc_discovery.rs` + `tests/h3_interop_qualification.rs` (GET/HEAD/upload/streaming/multiplex/trailers/early-close/soak/boundedness) plus unit tests in `transport/http3.rs` + `transport/alt_svc.rs` + `transport/metrics.rs` (loopback only). The implementation-neutral corpus, independent-server runner and qualification-only impairment matrix live in `qualification/http3/` and `scripts/`; external absence is an explicit unsupported result. Fuzz: `fuzz/fuzz_targets/fuzz_alt_svc.rs` (parser/cache + suppressor transitions). Graduation: retained experimental this milestone (see "Production Graduation Decision" in core-tls-proxy-protocols.md).

This feature also carries the experimental caller-owned datagram routing seam (ADR-0007): `ClientBuilder::datagram_dialer` installs a `DatagramDialer`, and every HTTP/3 generation — explicit `Http3Only` or Alt-Svc discovered — is then established over one fixed-target `DatagramRoute` instead of a direct QUIC endpoint. Configuring a dialer creates no direct UDP socket, so a failed or refused route cannot silently downgrade. Eggfetch keeps the whole QUIC/TLS stack; the seam carries datagrams only (no handshake, no certificate material, no QUIC frames), and SNI/certificate validation stay bound to the logical origin. `DatagramRoute::recv` returns `(len, source)`; the private bridge drops off-peer sources before feeding Quinn. Connection-kind dial failures map to fixed-text `H3Connect` (provider messages are not embedded). Rust-only: no Python, FFI, or Node exposure. See "Caller-owned datagram routing (experimental)" in [core-tls-proxy-protocols.md](core-tls-proxy-protocols.md); tests: `tests/h3_datagram_route.rs` plus crate-private `transport/datagram` unit tests.

### CLI crate features (`eggfetch-cli`)

**Status:** implemented.
`eggfetch-cli` forwards its protocol capability to the core with two
crate features: `http2 = ["eggfetch-core/http2"]` and
`http3 = ["eggfetch-core/http3"]`, and adds a third opt-in feature,
`tracing = ["eggfetch-core/tracing", "dep:tracing"]`, for the diagnostics
channel described below. The CLI's `default` feature set enables `http3` and `tls-aws-lc-pqc`,
so the stock binary includes explicit HTTP/3 and preferred hybrid TLS, but
not HTTP/2. It retains `cookies`, `multipart`, and `proxy` from the core
dependency. Its no-flag routing behavior remains ordinary TCP. The CLI reads its compiled capability with
`cfg!(feature = "http2")` / `cfg!(feature = "http3")` rather than repeating a
hand-maintained list of core features, so the binary reports what it can
actually do.

`--http2` and `--http3` are strict protocol controls: when the built binary
does not have the matching capability, the request fails closed before any
connection is attempted, with an error that names the missing capability
(`HTTP/2 is not supported by this build: the built binary was compiled
without the http2 feature`) and exit code 5. The CLI never silently
downgrades to HTTP/1.1. A build compiled with `--features http2` or
`--features http3` supports the matching flag. The engine-level negotiation
downgrade of `HttpVersionPolicy::Auto` (and of `Http2Only`/`Http3Only` for
native Rust callers) is a separate contract and is not reachable from the CLI
flags. See "Protocol and compression support" in
[cli.md](cli.md).

The CLI's `tracing` feature is the CLI's consumer of the engine's optional
diagnostics channel. The engine emits `tracing` events for conditions an
operator should be able to see — a dropped non-UTF-8 header value, a skipped
malformed cookie, a trust-store substitution — and the engine deliberately
leaves the subscriber to the embedder. The CLI is a binary, so with the
feature enabled it installs a subscriber that writes those diagnostics to
stderr, one line each, with credentials redacted the same way the CLI
redacts its own error output. With the feature disabled no subscriber is
installed and the drops are silent, exactly as before. The feature adds no
package to the dependency graph — `tracing` is already in the workspace
through the core — and the published default binary keeps its current
dependency set. Tests: `crates/eggfetch-cli/tests/tracing_diagnostics.rs`
pins both halves of the difference against the same fixture.

### tls-rustls

**Status:** implemented.
Enables the Rustls transport configuration. Native roots are preferred at
runtime and packaged WebPKI roots are used only when native roots are
unavailable. Verification failures never trigger the fallback. This feature
also supports custom CA bundles via `TrustStore`,
client certificates via `ClientIdentity`, TLS version policy via `TlsVersion`,
verification toggle via `TlsConfigBuilder::danger_accept_invalid_certs(true)`,
SNI configuration, and additive native roots via
`TlsConfigBuilder::additional_ca_certificate_path/pem/der`. The Python crate exposes `verify=` and `cert=` kwargs
for TLS configuration. The Rustls transport and its configuration dependencies
are enabled only by `tls-rustls`. Without that feature, HTTPS is rejected at
the transport boundary; cleartext H1 remains available when `http1` is
selected.

### tls-native-roots

**Status:** implemented. Implies `tls-rustls` and enables system/native trust
store loading. The default profile includes it. Without this feature,
`NativeOnly` fails clearly at TLS configuration construction and the default
`NativeWithWebPkiFallback` policy resolves to packaged WebPKI roots. The
native store is never tried after certificate-chain or hostname verification
failure.

### json

**Status:** implemented (optional). Enables serde and serde_json and adds
RequestBuilder::json() plus Response::json(). Request JSON is serialized
into a replayable byte body and sets Content-Type: application/json only
when the caller has not supplied a content type. Response JSON consumes the
body once through the normal decoded-body/limit path and does not require a
particular media type. JSON errors have distinct json_serialize and
json_deserialize kinds. The feature remains opt-in and is not in default;
Python continues to expose its own json.dumps() boundary. The native
`Response::json()` path does not cache or re-read the body, and request-level
decoded-body limits are available independently of this feature.

### Resolved destination routing

This is a native API capability rather than a Cargo feature. A request can use
RequestBuilder::resolved_addresses() to provide a non-empty set of validated
SocketAddr values. Direct routing uses exactly that set without DNS and
preserves logical URL/Host/TLS identity. Same-origin redirects retain the
snapshot; cross-origin redirects, proxies, UDS, and HTTP/3 fail closed. The
caller owns address validation and redirect policy; this primitive is not an
SSRF policy engine.

### compression-gzip

**Status:** implemented.
Enables gzip decompression of response bodies. This is behind a feature flag to avoid pulling in compression dependencies for users who do not need them. Uses `async-compression` for streaming decode and `flate2` for buffered decode. Enables `Content-Encoding: gzip` transparent decompression.

### compression-brotli

**Status:** implemented.
Enables Brotli decompression of response bodies. Uses `async-compression` for streaming decode. Enables `Content-Encoding: br` transparent decompression.

### compression-zstd

**Status:** implemented.
Enables Zstandard decompression of response bodies. Uses `async-compression` for streaming decode. Enables `Content-Encoding: zstd` transparent decompression.

### compression-deflate

**Status:** implemented.
Enables deflate decompression of response bodies. Uses `async-compression` for streaming decode. HTTP deflate is typically zlib-wrapped; this decoder handles the standard format. Enables `Content-Encoding: deflate` transparent decompression.

### cookies

**Status:** implemented.
Enables cookie jar support for persistent cookies across requests. Provides RFC 6265 cookie parsing, domain/path matching, cookie jar with thread-safe storage, and automatic Set-Cookie ingestion on responses. The Python crate exposes `client.cookies`, `response.cookies`, and a `cookies=` kwarg for initial cookies.

Python request-local `cookies=` values are serialized into the request header,
are not persisted in the client jar, and are removed on cross-origin redirects.

### multipart

**Status:** implemented.
Enables streaming multipart/form-data request bodies. Provides `Multipart`, `Part`, `PartBody`, and `Boundary` types with a builder API, a streaming encoder backed by a state machine, known-length calculation when all parts have known sizes, boundary generation and validation, and per-part headers and content types. The Python crate exposes `files=` kwarg support including bytes, tuples, path-backed `File` wrapper, and mixed `data=` + `files=`.

Python `files=` accepts bytes, `(filename, data)` tuples, `(filename, data, content_type)` triples, `(filename, data, content_type, headers)` quads, and `eggfetch.File(path)` objects. Files are read via synchronous std::fs (blocking in GIL context) for path-backed parts. Cancellation safely drops file handles and streams.

Boundary generation uses `getrandom` to seed its internal xorshift PRNG.
The feature owns `dep:getrandom` jointly with `logical-retry` (Cargo
unification keeps randomness when either capability is selected); builds
with neither feature omit core's direct `getrandom` edge (transitive
`getrandom` via ring/Rustls for TLS crypto remains).

### proxy

**Status:** implemented.
Enables HTTP proxy and SOCKS5 proxy support in eggfetch-core. The feature
implies `native-http1` and `tls-rustls` because HTTPS proxy endpoints,
CONNECT tunnels, and HTTPS-over-SOCKS require the Rustls transport. It
implies `native-http1` rather than the `http1` alias, so a consumer that
selects only `proxy` does not also compile in the `logical-retry`,
`redirects`, and `basic-auth` policy bundle: the proxy transport uses none
of them. The `http1`/`http2` aliases still carry the full policy bundle, so
the CLI and Python adapters are unchanged. Provides HTTP
proxying, HTTPS CONNECT tunneling, SOCKS5 tunneling (socks5:// and socks5h://),
proxy authentication, per-request and per-client proxy configuration via
`ClientBuilder::proxy()` and `RequestBuilder::proxy()`, and `NO_PROXY`-style
bypass behavior. The Python crate exposes `Client(proxy=...)`,
`AsyncClient(proxy=...)`, and per-request `proxy=` kwarg. The feature flag is
required for proxy functionality; it pulls in tunnel and proxy-protocol
dependencies, including the shared `eggfetch-http-connect` CONNECT wire
crate (absent from non-proxy profiles) and its own `dep:base64` edge for
`Proxy-Authorization` encoding (independent of `basic-auth`).

### tracing

**Status:** implemented (optional `tracing` dependency gate).
Enables structured logging via the tracing ecosystem. This is opt-in to avoid pulling in logging dependencies for users who do not need them.

### test-util

**Status:** implemented.
Enables `tokio/test-util` for deterministic time testing. This feature is for internal use only and should not be enabled by downstream consumers. It allows tests to control time progression for timeout-related scenarios.

## Rules

- Do not add a feature just to silence a clippy lint.
- Do not enable optional behavior in `default` without discussion.
- Every feature must have a clear purpose and be documented here.
- Features that are not core to HTTP/1.1 client behavior stay optional.

## Validation matrix

The repository validates the following core combinations via Tier 2
(`./scripts/check.sh extended`: `tier2_feature_matrix` + `tier2_feature_tests`)
before a release. This list must match `scripts/check.sh` exactly — do not
add combinations here without updating the script (and vice versa):

```text
cargo check -p eggfetch-core --no-default-features
cargo check -p eggfetch-core --no-default-features --features http1
cargo check -p eggfetch-core --no-default-features --features http1,tls-rustls
cargo check -p eggfetch-core --no-default-features --features http1,tls-rustls,tls-native-roots
cargo check -p eggfetch-core --all-features
cargo test -p eggfetch-core --no-default-features --features http1,tls-rustls,compression-gzip
cargo test -p eggfetch-core --no-default-features --features http1,tls-rustls,compression-brotli
cargo test -p eggfetch-core --no-default-features --features http1,tls-rustls,compression-zstd
cargo test -p eggfetch-core --no-default-features --features http1,tls-rustls,compression-deflate
cargo test -p eggfetch-core --no-default-features --features http1,tls-rustls,proxy
```

Manual (not Tier 1 or Tier 2 gates) compile checks for other combinations:

```text
cargo check -p eggfetch-core --no-default-features --features http1,tls-rustls,multipart,proxy
cargo check -p eggfetch-core --no-default-features --features http1,tls-rustls,http3
cargo test -p eggfetch-core --no-default-features --features http1,tls-rustls,http3
cargo check -p eggfetch-core --no-default-features --features transport-http1,standard-route,high-level-url,tls-rustls
```

The lean and native profiles, including their HTTP/2 members, are covered by
the Tier 1 contract matrix and the Tier 2 public-surface oracle; see "Gate
coverage" above.
