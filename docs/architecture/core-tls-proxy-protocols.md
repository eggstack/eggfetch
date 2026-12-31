# TLS, Proxy & Protocols Deep Dive

This document covers TLS configuration, HTTP proxy support, HTTP/2, and HTTP/3.

See also: [overview.md](overview.md), [core-engine.md](core-engine.md).

## TLS Configuration

### TlsConfig

Builder-pattern configuration for TLS behavior:

```rust
let tls = TlsConfig::builder()
    .ca_certificate_path("ca-bundle.pem")?
    .client_cert_path("cert.pem", "key.pem")?
    .min_tls_version(TlsVersion::Tls12)
    .danger_accept_invalid_certs(false)
    .build();
```

`TlsConfigBuilder::crypto_provider(Arc<CryptoProvider>)` selects a Rustls
provider for this configuration only. It is passed to certificate
verification and client-key loading and never installed as the process-wide
provider. Without an explicit provider, the `tls-aws-lc-pqc` feature resolves
the shared AWS-LC provider with hybrid X25519MLKEM768 preferred and verified
classical compatibility; `PqcPolicy::PreferHybrid` and
`PqcPolicy::RequireHybrid` configure that policy explicitly (requiring TLS 1.3
with X25519MLKEM768 and disabling session resumption for the required policy)
and cannot be combined with a custom provider. Without the feature, eggfetch
retains its process-default/ring fallback behavior. Provider-specific
properties such as FIPS compliance depend on the caller's exact provider
build.
The same completed configuration is used by direct, resolved-target,
custom-dialer, UDS, tunneled-origin, and standard Hyper TLS routes (the
direct/resolved/dialer/UDS connectors require `advanced-routing` and are
absent from lean `standard-http1`/`standard-http2` profiles). The H3
adapter converts that completed Rustls client configuration into Quinn's
QUIC adapter; an incompatible provider/Quinn feature combination fails during
configuration rather than silently falling back to ring.

The external-style
[`native-http-body-tls`](../../qualification/native-http-body-tls/) fixture
qualifies this boundary with an injected AWS-LC provider, mTLS client-key
loading, custom dialing, private-root augmentation, and a process-default
isolation check. Stock artifacts use the shared `eggnet-tls` AWS-LC provider by
default through the `tls-aws-lc-pqc` feature; preferred hybrid TLS is not a
FIPS or CNSA 2.0 compliance claim.

### Trust Store Hierarchy and feature ownership

Resolution order:
1. Custom `TrustStore` (if provided via `TlsConfig`)
2. Operating system native roots (when `tls-native-roots` is enabled)
3. Packaged Mozilla/WebPKI roots (construction fallback, or the deterministic
   default when only `tls-rustls` is enabled)

A custom CA bundle **replaces** all default roots. To retain the selected
native or WebPKI base and add private roots, use
`additional_ca_certificate_path`, `additional_ca_certificate_pem`, or
`additional_ca_certificate_der`. Existing `add_ca_certificate_path` remains
replacement-custom-set behavior for compatibility; it was not repurposed.
Base trust selection completes before additional roots are overlaid, so
`NativeOnly` still fails when native roots are unavailable. Additional
certificate sources are explicit only—there is no environment or filesystem
discovery—and malformed PEM/DER material fails before a request is sent.
Explicit additional certificates are deduplicated by exact DER bytes; a
duplicate in the selected base is harmless and does not change trust meaning.

`tls-rustls` owns the Rustls transport, PEM parsing, and packaged WebPKI roots.
`tls-native-roots` implies it and owns native/system trust-store loading. The
ordinary default is `http1 + tls-rustls + tls-native-roots`, preserving native
roots first with WebPKI construction fallback. `http1` without Rustls is a
cleartext-only profile; HTTPS fails closed with an unsupported TLS error.

All origin TLS routes use the same `TlsConfig::build_rustls_config` root and
verification builder: the standard Hyper connector, specialized direct/SNI
and UDS connectors, proxy-origin CONNECT/SOCKS paths, and H3/QUIC. The
standard connector only adapts that completed config for Hyper ALPN; it does
not call `with_native_roots()` or `with_webpki_roots()` independently. A
native-root construction error may select WebPKI under the fallback policy,
but a chain or hostname verification error is a handshake failure and never
rebuilds the config with another root store. Proxy-endpoint TLS remains
logically separate and uses its explicit proxy policy or the same default
builder primitive.

An origin configuration's additional roots are never implicitly copied to an
HTTPS proxy endpoint. A proxy gets its own explicitly supplied TLS
configuration, or the default proxy trust policy when none is supplied.

httpx2 2.12.0 changed its default verification to OS truststore behavior
(`truststore.SSLContext`); native Rust already follows the same
system-roots-then-WebPKI order, so no native default was weakened. The
0.28.1 facade keeps its qualified `certifi`-default translation; the
httpx2 facade exposes a separate `create_ssl_context(verify=True)` that
prefers `truststore` and falls back to certifi only when unavailable.
Explicit `verify`/`SSLContext`/`cert` conflicts and unrepresentable
`SSLContext` state continue to fail closed; proxy-endpoint TLS stays
isolated from origin trust.

### Client Identity (mTLS)

`ClientIdentity` holds a certificate chain and private key for mutual TLS. Supports PEM-encoded chains. Unencrypted PEM private keys are supported; encrypted keys produce an error at construction time.

### Verification Toggle

`TlsConfigBuilder::danger_accept_invalid_certs(true)` disables certificate verification. This is a deliberate escape hatch with documentation warnings.

### Route-cache TLS identity

Reusable proxy/origin route caches never use the lazily built root-store
pointer as TLS compatibility identity. Each `TlsConfigBuilder::build()`
mints a fresh opaque token; `Clone` shares it, and the consuming
`TlsConfig::danger_accept_invalid_certs` mutator mints a new one. Proxy
(`ProxyConfig::connection_identity`) and CONNECT origin
(`ConnectRouteKey::origin_tls_identity`) keys carry that token, so a weak
clone can never alias a strict route through shared cache ancestry, while
unchanged clones keep pooling. The token carries no key material and never
appears in `Debug`/diagnostics.

### Version Policy

`TlsVersion` configures minimum and maximum supported TLS versions (e.g., TLS 1.2, TLS 1.3). QUIC mandates TLS 1.3.

### Origin TLS shutdown contract

Test and local origins must flush the full response and perform an async TLS
shutdown (rustls `close_notify`) before closing the TCP connection, with a
short linger so the peer can drain. A `write_all` at the TLS layer followed
by a bare stream drop does not prove delivery: unsent kernel/transport bytes
can be discarded on close (deterministically observed as a short body near a
128 KiB total-response boundary on Windows), and the client then — correctly —
reports a body error rather than a short success.

Receiver-side classification is unchanged: a complete `Content-Length` body
remains consumable even when the peer later closes without `close_notify`
(Hyper framing has already completed), a genuinely truncated declared body
remains an error, and close-delimited bodies require a graceful close because
an abrupt EOF is indistinguishable from truncation. The hermetic matrix in
`crates/eggfetch-core/tests/tls_response_completeness.rs` (M006 corrective)
pins graceful, abrupt-after-complete, keep-alive, truncated, and
close-delimited behavior plus raw tokio-rustls and minimal-Hyper isolation
probes.

## HTTP Proxy

### Configuration

`Proxy` supports HTTP forwarding and HTTPS CONNECT tunneling:

```rust
let proxy = Proxy::http("http://proxy.example.com:8080")?;
let client = ClientBuilder::new().proxy(proxy).build()?;
```

Per-request override via `RequestBuilder::proxy(ProxyOverride)`:
- `Inherit` — use client proxy (default).
- `Direct` — bypass proxy.
- `Override(proxy)` — use different proxy.

### Physical route pinning

Native callers can pin the proxy's physical TCP peer while keeping the proxy
URL as its logical identity:

```rust
let proxy = Proxy::all("https://proxy.example:8443")?
    .resolved_addresses(["198.51.100.20:8443".parse()?])?;
```

The peer snapshot is attempted in order, shares the existing proxy-connect
deadline, survives retries, and never falls back to proxy-host DNS. HTTPS
proxy TLS still uses `proxy.example` for SNI and certificate verification.

For proxied requests, `RequestBuilder::proxy_target_addresses()` is a
separate ultimate-target pin. HTTPS CONNECT may send the supplied IP in its
authority while destination TLS and HTTP `Host` continue to use the logical
origin hostname. Local-resolution `socks5://` sends the supplied IP in the
SOCKS CONNECT command; `socks5h://` and plaintext HTTP forward-proxy target
pinning fail closed before network I/O. Empty sets and port mismatches are
rejected. Both physical snapshots are caller-validated, immutable across
retries and same-origin redirects, and rejected on cross-origin redirects.
The native direct `resolved_addresses()` option remains direct-only.

Successful ordinary HTTP forward-proxy responses and compatible HTTPS CONNECT
origin responses are framed by Hyper's legacy client and reuse its bounded
keep-alive pool. The route connector still owns proxy TCP/TLS setup and the
CONNECT handshake, including structured rejection parsing. Forward clients
are isolated by destination origin and proxy-leg policy; CONNECT clients also
include origin TLS/SNI, protocol policy, credentials, and a single pinned
target in their opaque cache identity. Logical request totals, trace
observers, and other request-scoped state are intentionally
excluded from both route keys and connector state; the outer request dispatch
continues to enforce each request's shrinking total deadline when Hyper has to
establish a new pooled connection. Hyper's generic `Tunnel` remains a
recorded no-go because it cannot preserve these contracts. Multi-address
CONNECT fallback retains the handshake-specific path so typed 502/504 retry
behavior is not weakened. SOCKS client cache keys include the logical proxy
plus any proxy-peer and ultimate-target snapshots, preventing incompatible
physical routes from sharing a pooled connection. HTTPS CONNECT candidates
advance only on typed 502/504 proxy rejection. For multiple pinned SOCKS5
targets, only the protocol's
destination-specific 0x03 (`network unreachable`), 0x04 (`host unreachable`),
and 0x05 (`connection refused`) replies permit trying the next address.
Authentication, proxy-policy, protocol, malformed-response, and other
proxy-wide failures stop the sequence under the same request deadline. Eggfetch
does not import an Egress
policy or routing dependency; applications that want Egress to own a complete
chain should use the generic `Dialer` seam.

### Proxy-Only Headers

`Proxy::proxy_headers(headers)` attaches headers that are sent to the
proxy endpoint on forward-proxy and CONNECT requests but are never
forwarded into the tunnel or to the origin server:

```rust
let mut headers = Headers::new();
headers.insert("X-Custom-Proxy", "value")?;
let proxy = Proxy::http("http://proxy:8080")?
    .proxy_headers(headers);
```

Proxy-only headers are applied as follows:
- **HTTP forward proxy**: headers appear on the absolute-form request
  to the proxy.  Duplicate names from the origin request are not
  repeated.
- **CONNECT tunnel**: headers appear on the `CONNECT` request to the
  proxy.  After tunnel establishment, the origin request uses only the
  origin header set.
- **SOCKS proxy**: there is no HTTP proxy-header leg, so proxy headers are not
  forwarded (matching HTTPX 0.28.1 reference behavior). HTTP and HTTPS proxy
  legs do support `Proxy(headers=...)`.

### Proxy Authentication

`ProxyAuth` supports Basic authentication for proxy connections.

### NO_PROXY

`NoProxy` bypass rules support:
- Wildcard (`*` — bypass all)
- host/domain and host:port entries
- IPv4/IPv6 literals and CIDR networks

The Rust core does not read proxy environment variables implicitly. Native
callers that want command-line environment reachability opt in explicitly
with `ProxyEnvironment::from_env()` plus
`ClientBuilder::proxy_environment()`; tests use the pure
`ProxyEnvironment::from_map()` snapshot without mutating process
environment. The snapshot owns its strings (later environment changes have
no effect), applies `NO_PROXY` before dispatch, uses `HTTPS_PROXY` /
`HTTP_PROXY` with `ALL_PROXY` fallback per scheme, normalizes scheme-less
values as `http://` (so an `http://` proxy serves CONNECT for HTTPS
targets), reuses the existing proxy parser (SOCKS included, no new SOCKS
implementation), and fails closed with a redacted `InvalidProxyUrl` on bad
values. Lowercase names win over uppercase; `NO_PROXY` uses native
`NoProxy::parse()` semantics. `Debug` reports presence only, never raw
values. The HTTPX Python
compatibility facade may translate `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`,
and `NO_PROXY` into explicit scheme-aware native proxy configuration when
`trust_env=True`; native Rust callers must configure proxies explicitly. The
facade follows HTTPX's `urllib.request` environment precedence and matching:
lowercase names win, scheme-less proxy values are treated as HTTP URLs, and
`localhost` is an exact hostname rule rather than an implicit loopback alias.
Scheme-qualified exclusions constrain scheme and optional port; HTTPX-compatible
bare unbracketed IPv6 is recognized without treating its final colon as a port
separator. Bracketed IPv6 and IPv6 prefix-looking environment values are
rejected before native routing because HTTPX 0.28.1 rejects the corresponding
URL-pattern forms. CIDR-looking IPv4 entries retain HTTPX's exact URL-pattern
host behavior rather than native Rust subnet matching. Native
`NoProxy::parse()` retains bracketed IPv6 and true CIDR support. For ordinary bare domains, the compatibility parser matches
the bare host and subdomains only at a label boundary; a leading-dot entry
matches subdomains but not the bare host. Explicit host ports require an
explicit normalized target port, so an entry such as `example.test:80` does
not bypass an HTTP URL whose default port is omitted. These compatibility rules
are separate from native `NoProxy::parse()`, which retains true CIDR and native
default-port semantics.

httpx2 2.12.0 fixed IPv6 CIDR `NO_PROXY` (`all://[addr]/subnet` mount form;
0.28.1 emits the malformed `all://[addr/prefix]` form that never matches).
The 0.28.1 facade preserves its qualified oddities unchanged; the httpx2
facade uses a versioned parser policy with the fixed form behind an explicit
profile boundary. Malformed CIDR never broadens bypass — it fails closed
before dispatch.

HTTP proxy endpoints may use `http://` or `https://`. An HTTPS endpoint first
verifies the proxy hostname over TLS, then uses the existing absolute-form
forwarding or CONNECT path. For HTTPS origins, origin TLS is layered after
CONNECT and uses the origin hostname independently.

**Proxy endpoint TLS is independent from origin TLS**.  The
`proxy_tls_config` is sourced exclusively from the proxy configuration;
the origin `TlsConfig` is never reused as a fallback for the proxy
handshake.  This means an origin `verify=False`, a custom origin CA
bundle, an origin mTLS client identity, an origin SNI override, and
the origin TLS version policy are not propagated to the proxy
endpoint.  Callers that need a specific trust anchor for the proxy
must configure it explicitly via `Proxy(ssl_context=...)`; otherwise
the proxy endpoint is verified using the same default `TlsConfig` root policy.

Proxy setup maps HTTPX's phase timeouts directly: proxy TCP/TLS and origin TLS
use `connect`, CONNECT writes and tunneled request writes use `write`, and
CONNECT/response headers use `read`. A native `total` timeout remains an
optional monotonic outer deadline; the compatibility facade does not synthesize
one from HTTPX's scalar timeout.

The Python compatibility facade accepts and stores HTTPX proxy metadata,
forwards `Proxy(headers=...)` through the native proxy-leg header
channel, and redacts the values of `authorization`,
`proxy-authorization`, `cookie`, and `set-cookie` in `Proxy.__repr__` and
`Headers.__repr__` so credentials never appear in diagnostic dumps.  The
raw values remain available to protocol code through `Proxy.headers` and
to engine code through the native API.  Ordinary three-element socket
options accept integer, `bytes`, and `bytearray` values; the arbitrary
four-element null-pointer form remains intentionally bounded out.

### CONNECT Tunnel

For HTTPS through a proxy, the transport establishes a CONNECT tunnel:

```text
caller-owned transport stream
        |
        v
eggfetch-http-connect (wire only: target/authority, request bytes,
  proxy auth/header encoding, bounded response-head parse, read-ahead)
        |
        +--> eggfetch-core policy adapter (dialing/TLS, timeouts,
             exact status policy, rejection bodies, origin TLS, pooling)
```

1. `eggfetch-core` dials the proxy (`transport/proxy::connect_to_proxy`).
2. Shared `ConnectTarget` formats the authority; `encode_connect_request`
   serializes `CONNECT host:port HTTP/1.1` + identical `Host` + optional
   `Proxy-Authorization` + proxy-only headers, bounded by
   `MAX_REQUEST_HEADER_BYTES`. Eggfetch wraps the write with its `Write`
   phase timeout.
3. Shared `read_connect_response_head` parses the bounded response head
   over the same `BufReader`, preserving read-ahead for `ProxyTunnel`.
   Callers that already hold response bytes can use the runtime-free
   `parse_connect_response_head`, which reports the exact consumed head
   boundary under an inclusive wire limit and an explicit `Raw` or `Utf8`
   syntax policy without touching tunnel bytes. Eggfetch wraps the read
   with its `Read` phase timeout.
4. Eggfetch applies its exact status policy (200 success, typed
   `ProxyConnectRejected` otherwise with sanitized rejection body),
   then performs origin TLS/ALPN and hands the tunnel to Hyper.

The shared crate never dials, does TLS, retries, decides success, or owns
deadlines. Ordinary forward-proxy body parsing stays in `eggfetch-core`
where it is not shared behavior.

The retained doc-hidden `parse_proxy_response_bytes` adapter is test/fuzz
compatibility code, not a second production wire owner. Its response-head
bounds derive from `ConnectResponseLimits::default`, and differential fixtures
compare its common UTF-8 subset with the async wire parser. Proxy auth keeps
its historical core validation domain; the common accepted subset is checked
against `basic_auth_value`, while the broader wire helper controls CONNECT
serialization.

### Caller-owned raw-stream dialing

The native `Dialer` extension (requires `advanced-routing`; absent from lean
standard-route profiles) is below destination HTTP/TLS and outside the
built-in proxy model. The dialer receives the logical URL host and effective
port and returns a Tokio-compatible raw stream. For HTTPS, eggfetch then runs
its configured rustls client over that stream, so logical `Host`, SNI, and
certificate verification remain authoritative. The dialer does not implement
or expose Hyper connector traits.

A custom dialer cannot be combined with built-in HTTP/SOCKS proxying, UDS,
resolved-address routing, local-address/socket-option routing, or `Http3Only`.
Those combinations fail before I/O. Under `Auto { allow_http3: true }`, H3
discovery is additionally suppressed for dialer routes (no H3 attempt, no
error). A dial failure is preserved as a custom
transport error and never falls back to ordinary direct DNS/TCP.

### Hyper connection lifecycle controls

Native callers can install `PhysicalConnectionPolicy` and
`TransportIoTimeout` on `ClientBuilder`. The common lifecycle wrapper is
composed around the completed standard/direct/custom/SNI/UDS/SOCKS Hyper
connector set, after `ConnectTimeout`: it waits for physical admission, lets
the underlying connector perform DNS/TCP/dial/TLS, then wraps the established
stream before Hyper receives it. A permit remains attached through Hyper idle
pooling and HTTP/2 multiplexing, and is released on stream drop, failed or
cancelled establishment, or client teardown. `TransportIoTimeout` applies
only after establishment and resets on real byte progress, including
vectored writes and pending flush/shutdown.

This is a Hyper transport control, not a universal socket cap. HTTP
forward-proxy and compatible CONNECT connectors participate in the wrapper;
the independent QUIC/H3 path retains its existing proxy-independent idle
semantics and remains outside it.

The tunneled body stream knows the declared `Content-Length` (when the
response carries an explicit non-chunked length) and uses it only to tell
a truncated body apart from a complete one: EOF short of the declared
length is an error, while EOF after every declared byte — or EOF on a
close-delimited body — ends the stream cleanly. An abrupt close without
TLS `close_notify` is normal for real servers once all bytes arrived.

## SOCKS5 Proxy

### Supported Schemes

The native Rust API retains the useful `socks5://` (local resolution) versus
`socks5h://` (proxy-side resolution) distinction. The HTTPX 0.28.1
compatibility facade normalizes both schemes to HTTPX/httpcore's observed wire
behavior: hostnames are sent as `ATYP_DOMAIN`, while IPv4 and IPv6 literals
are sent as their corresponding literal address types.

### Configuration

```rust
let proxy = Proxy::all("socks5://proxy.example.com:1080")?;
let client = ClientBuilder::new().proxy(proxy).build()?;
```

With authentication:
```rust
let proxy = Proxy::all("socks5://user:pass@proxy.example.com:1080")?;
```

### Protocol Flow

1. TCP connect to SOCKS5 proxy
2. Method negotiation (exactly no-auth without credentials, or exactly
   username/password with credentials)
3. Optional username/password subnegotiation (RFC 1929)
4. CONNECT command with destination address (IPv4, IPv6, or domain name)
5. Parse reply — tunnel established
6. For HTTP: speak origin-form HTTP over the tunnel
7. For HTTPS: perform origin TLS handshake over the tunnel, then HTTP

### DNS Resolution Semantics

The compatibility path is reference-driven rather than inferred from the
scheme name. HTTPX 0.28.1 sends hostname destinations as `ATYP_DOMAIN` for
both accepted SOCKS schemes, never substitutes loopback for an unresolved
name, and sends IP literals unchanged.

### Authentication

Supports username/password authentication via URL userinfo (`socks5://user:pass@host:port`) or explicit `.auth()` on the Proxy builder. Credentials are never exposed in Debug/Display output.

### Pool Isolation

The Rust client owns persistent Hyper SOCKS clients in a per-client cache
keyed by proxy endpoint, scheme, and authentication identity. This keeps the
SOCKS handshake and HTTP connection pool alive across compatible requests,
while different endpoints or credentials remain isolated. Credentials are
held only in the opaque internal key and are not included in debug/display
output.

## HTTP/2

### Feature Gating

Behind the `transport-http2` Cargo feature (reachable via the `http2` alias or `native-http2`/`standard-http2`). When not enabled, `Http2Only` and `Auto` silently downgrade to `Http1Only`. Likewise without the `http3` feature, `Http3Only` downgrades to `Http1Only`.

### Version Policy

`HttpVersionPolicy` enum:
- `Http1Only` — only HTTP/1.1.
- `Http2Only` — only HTTP/2 (fails if server does not negotiate). Enforced at three layers: the ALPN layer (only `h2` is advertised), the hyper-util legacy client layer (`http2_only(true)`), and the connector `Connected::negotiated_h2()` signal.
- `Auto` (default) — both `h2` and `http/1.1` advertised.

HTTP forward-proxy legs are H1-only: `Http2Only` through a forward proxy is rejected before I/O, and the forward route never sets `http2_only`.

### ALPN

ALPN protocols are set on the rustls configuration based on the version policy. The connector builder handles `enable_http1()` / `enable_http2()`:

- `enable_http2()` alone → `alpn_protocols = vec![b"h2"]` (h2-only).
- `enable_http1().enable_http2()` → `alpn_protocols = vec![b"h2", b"http/1.1"]` (auto).
- `enable_http1()` alone → ALPN is `[http/1.1]` (h1-only).

The standard hyper-rustls path clears the inherited ALPN list so `hyper_rustls::HttpsConnectorBuilder` re-advertises it from the `enable_http1`/`enable_http2` calls. Direct, SNI, resolved-target, UDS, custom-dialer, SOCKS, and CONNECT-TLS paths perform their own TLS handshake; the ALPN they advertise is set by `configure_tls_alpn()` from the client `HttpVersionPolicy` at construction, overriding the `TlsConfig` default. HTTP forward-proxy legs stay `http/1.1`-only.

### Shared Hyper response lifecycle

The standard Hyper, specialized-direct (socket options / local address),
SNI-override, and UDS paths share one response-lifecycle implementation in
`transport/direct.rs`: shared trace helpers (`emit_send_start` /
`emit_receive_complete` / `emit_send_failed`), shared dispatch error
mapping (`map_send_error`, including write-timeout unwrapping and H2
classification), a single `finish_hyper_response()` converter that
captures the 101 upgrade future before consuming the body, builds the
streaming response with `SharedTrailers`, and attaches the
`UpgradedStream` via connector-aware downcasting (direct → real addrs/TLS,
UDS → `Unix`/`TlsUnix` without IPs, opaque → explicitly unavailable).

Transport selection itself is declarative: `pipeline::prepare`
builds a `PreparedRequest`, `pipeline::route::select_route()` picks one `TransportRoute`
(UDS → custom-dialer → specialized-direct → proxy/SOCKS → SNI-direct → H3 → standard),
and one common post-transport policy (`pipeline::finalize`: decompression, decoded-size limit,
read-timeout + pool lease) applies to every route.

### `http2_only` enforcement

For `HttpVersionPolicy::Http2Only`, the legacy hyper-util client is built with `http2_only(true)`. This is what enforces the protocol contract:

- For **TLS** connections, `http2_only(true)` causes hyper-util to attempt an HTTP/2 handshake on every accepted socket. When ALPN does not negotiate `h2` (or the server only advertises `http/1.1`), the H2 handshake fails and the request is rejected with a `RequestError` / `ConnectError`. There is no silent downgrade to HTTP/1.1.
- For **cleartext** connections, `http2_only(true)` causes hyper-util to send the H2 client preface directly over the TCP socket. This is HTTP/2 prior knowledge (h2c) and matches HTTPX's behavior on cleartext H2 servers.

Both the standard hyper-rustls client and the direct / UDS clients are configured with `http2_only(true)` when H2-only is selected. The `Http1Only` and `Auto` policies do not set `http2_only`.

Corrective 06 extends this to the SNI override and SOCKS routes: `ClientInner::sni_client()` and `ClientInner::socks_client()` now read `self.config.http_version_policy` and call `builder.http2_only(true)` when `Http2Only` is active. The SNI client further restricts the connector's TLS ALPN list to `h2` (via `configure_tls_alpn()` in `ClientInner::sni_client()`) so no silent H1 fallback is possible. The SOCKS client restricts the rustls ALPN list to `h2` for HTTPS transports. `SocksStream::connected()` now inspects ALPN on the inner TLS stream and calls `negotiated_h2()` when `h2` is negotiated, mirroring the direct-stream behavior. The SNI client cache key remains the hostname string alone; `HttpVersionPolicy` is currently client-level immutable, so a single cache key per hostname is still sound.

### Cached direct route client construction

The resolved-target route cache and the SNI route cache build their Hyper
clients through one crate-private builder, `client::routes::build_direct_client()`.
The builder materializes the TLS configuration (`TlsConfig` →
`build_rustls_config()` → `configure_tls_alpn()`), the connect timeout, the
direct-connector configuration (local address / socket options), the
transport metrics, the `HyperClientPolicy` (idle timeout and per-host idle
cap from the live `Pool`), and the lifecycle policy. Those are identical for
both routes.

The one difference — what the route binds — is expressed by the
`DirectRouteBinding` discriminator, not by two bodies:

| Binding | Connector | Use |
|---|---|---|
| `DirectRouteBinding::Resolved { target, sni_hostname }` | binds the caller-supplied address snapshot, and applies the SNI override when the route carries one | resolved-target route cache |
| `DirectRouteBinding::Sni { sni_hostname }` | leaves DNS/TCP to the URL host and overrides only the TLS identity | SNI route cache |

Neither binding changes the TLS materialization, the certificate
verification, the connect timeout, the metrics, or the Hyper policy, so
both routes keep the `Http2Only` ALPN restriction and the `http2_only(true)`
enforcement described above. The binding semantics of the resolved target
and of the SNI client are unchanged by the consolidation.

### Direct connector ALPN signaling

`DirectConnector` and `UdsConnector` wrap their own TLS handshake (via `tokio_rustls::TlsConnector`) and signal the negotiated ALPN protocol back to hyper-util so the legacy client knows whether the connection is H2:

```rust
impl Connection for DirectStream {
    fn connected(&self) -> hyper_util::client::legacy::connect::Connected {
        let mut connected = Connected::new();
        if let Self::Tls(tls) = self {
            if super::negotiated_http2(tls.get_ref().1.alpn_protocol()) {
                connected = connected.negotiated_h2();
            }
        }
        connected
    }
}
```

Without this signal, an H2-only legacy client would not see the ALPN result and could incorrectly attempt H1 framing on a connection that just negotiated h2.

The negotiated-protocol test itself lives once, in `transport::negotiated_http2()`
(`transport::ALPN_HTTP2` holds the identifier). The helper takes the
already-negotiated protocol and returns a plain answer; it deliberately does
*not* absorb the transport-specific structure at the call sites, so each
transport keeps inspecting its own stream variant and keeps its own
`tls-rustls` `cfg` shape:

| Transport | Call site | Difference the call site keeps |
|---|---|---|
| CONNECT tunnel | `transport::connect` | inspects the inner TLS connection unconditionally and reports the negotiated protocol in both branches |
| UDS | `transport::uds` | inspects only its `Self::Tls` variant, under `cfg(feature = "tls-rustls")` |
| Direct | `transport::direct_connector` | inspects only its `Self::Tls` variant, under `cfg(feature = "tls-rustls")` |
| SOCKS | `transport::socks` | inspects only its `Self::Tls` variant, unconditionally |

Which transports report a negotiated HTTP/2 connection is therefore
unchanged by the consolidation.

### Forbidden Header Stripping

Per RFC 9113 §8.2.2, the pipeline strips when the request is known to use HTTP/2 (explicit `Version::HTTP_2` or H2-only policy): `Connection`, `Keep-Alive`, `Proxy-Connection`, `Transfer-Encoding`, `Upgrade`, and `TE` (except `trailers`). For `Auto`, ALPN decides per connection and Hyper enforces H2 header validity if `h2` negotiates.

### Error Taxonomy

| Error | Meaning |
|-------|---------|
| `Http2GoAway` | Server sent GOAWAY frame |
| `Http2StreamReset` | Stream reset via RST_STREAM |
| `Http2FlowControl` | Flow-control error |
| `Http2Protocol` | Generic HTTP/2 protocol error |

The H2 classification function in `crates/eggfetch-core/src/transport/direct.rs` maps hyper error strings to these variants. `last_stream_id` is currently hardcoded to `0` because hyper does not expose the inner h2 error's stream identifier (see the `stream_id` residual in `docs/residual-differences.md`).

### Retry Classification

`REFUSED_STREAM` is retryable for replayable requests (RFC 9113 §7.2.4). `CANCEL`, `GOAWAY`, flow-control, and protocol errors are not retried.

### Pool Interaction

HTTP/2 multiplexes streams on a single connection, but eggfetch's pool permits still control logical request concurrency. hyper handles connection-level multiplexing; the server's `SETTINGS_MAX_CONCURRENT_STREAMS` is respected internally.

### Caller-supplied resolved destinations

`RequestBuilder::resolved_addresses()` (requires `advanced-routing`; absent
from lean profiles) is a native direct-routing primitive for
callers that already resolved or selected the physical endpoints. The direct
connector iterates exactly those `SocketAddr` values under the request's
connect budget and does not invoke `lookup_host()`. The logical URL remains
authoritative for the request target, `Host`, HTTPS certificate verification,
and SNI; an optional `sni_hostname` override still changes only SNI.

Resolved destinations use a bounded direct Hyper route cache keyed by logical
origin plus the full ordered address snapshot plus the exact SNI override, so
pooled ordinary connections cannot cross the static-routing constraint and
different snapshots/origins/SNI values cannot share a pool. Identical route
identity reuses the configured Hyper client (H1 keep-alive / H2
multiplexing); Hyper remains the only physical pool. Retries retain the pin.
A same-origin redirect retains it, while a cross-origin redirect returns
`Error::ResolvedTargetRedirect`. Static destinations reject proxy, UDS, and
HTTP/3 routes before network I/O. This API is not an SSRF policy and does not
authorize callers to connect to arbitrary addresses.

## HTTP/3

### Feature Gating

Behind the `http3` Cargo feature. Experimental — the label is retained
while the QUIC/h3 ecosystem matures (no 0-RTT, WebTransport, QUIC datagrams,
connection migration, or Happy Eyeballs in this milestone). MASQUE is
reachable only as far as the caller-owned datagram seam below, which carries
no MASQUE protocol of its own. Authenticated Alt-Svc discovery,
broken-route suppression, safe fallback, draining, and caller-owned datagram
routing are implemented; see below.

### Transport

Uses `quinn` for QUIC transport and `h3` for the HTTP/3 protocol layer. QUIC mandates TLS 1.3; 0-RTT is disabled.

Every generation's QUIC endpoint comes from one of two places: the
connector's single shared direct endpoint (default), or a *route-owned*
abstract endpoint built over a caller-owned datagram route (see
[Caller-owned datagram routing](#caller-owned-datagram-routing-experimental)
below). Configuring a datagram dialer means **no direct endpoint is created
at all**.

### Caller-owned datagram routing (experimental)

`ClientBuilder::datagram_dialer` installs a `DatagramDialer`. Every HTTP/3
connection generation — explicit `Http3Only` or Alt-Svc discovered — is then
established over one fixed-target `DatagramRoute` the dialer returns. TCP
requests are unaffected; `ClientBuilder::dialer` still governs H1/H2.

This is the first and only step toward QUIC-over-a-proxy (ADR-0007). The
contract is intentionally narrow and lives entirely in
`transport/datagram.rs`:

- `DatagramDialer::connect(DialTarget) -> Result<Arc<dyn DatagramRoute>, DialError>`.
  The `DialTarget` carries the original **logical** origin host/port, never a
  physical path. Choosing a carrier — including choosing a relay — is the
  provider's job.
- `DatagramRoute` supplies one datagram `send`, one `recv` (returning
  `(len, source)`), and the fixed `local_addr`/`peer_addr`. The peer is fixed
  by construction; the bridge refuses any other transmit destination and drops
  any received datagram whose reported source is not that peer before feeding
  Quinn.
- Failures are typed `DialError`/`DialErrorKind`. Nothing is inferred from
  `Display` text anywhere in the H3 stack. Connection-kind dial failures map
  to fixed-text `H3Connect`; Authentication / Rejected / Other stay on
  `CustomTransport` with provider text (same as stream `Dialer`).

Eggfetch still owns the whole QUIC stack. The bridge builds the QUIC/TLS client
configuration, so a caller supplies a datagram carrier and can never take over
authentication. SNI and certificate validation always use the logical origin,
even when the route's physical peer is a relay.

**Bridge invariants** (crate-private `RouteUdpSocket`):

| Property | How |
|---|---|
| One datagram per `send`/`recv` | `mpsc` channels used directly as bounded queues; `try_send`/`try_recv` are the synchronous halves Quinn needs, `recv`/`reserve` the awaiting halves the workers need |
| Constant memory per generation | Both queues are hard-bounded at 64 datagrams |
| No silent packet loss | A saturated send surfaces as `WouldBlock`; a saturated receive **pauses the route receive loop** until capacity exists, so a slow carrier back-pressures QUIC |
| 1200-byte ceiling, no PMTUD | `max_udp_payload_size` is pinned to `ROUTE_MTU` (1200) and `may_fragment()` returns `true`, which clears Quinn's `allow_mtud` |
| No ECN claims | Receive metadata reports no ECN codepoint and no destination IP, because neither is observable through this contract |
| Terminal I/O ends the generation promptly | The bridge reports the error to Quinn *and* closes the QUIC connection with a transport error, so a request never parks until the idle timeout |
| No leaked workers | Dropping the socket aborts both worker tasks; workers hold only the bridge's shared state, never the socket, so there is no handle cycle |
| No provider text escapes on Connection | The bridge never formats a `DatagramRoute`; Quinn-facing I/O errors use a fixed string; Connection-kind dial failures map to fixed-text `H3Connect`; Auth/Rejected/Other may retain provider text on `CustomTransport` |
| Recv source trust | `recv` reports source; bridge drops off-peer datagrams without terminating the route |

**Error mapping.** Route failures are reclassified from the caller's typed
evidence, never from text: `Connection` becomes connect-class `H3Connect`
with fixed text (provider `message()` is never embedded, so `Auto` fallback
and Alt-Svc suppression stay safe pre-commit without leaking dialer strings),
`Timeout` becomes `Timeout { phase: Connect }`, and
`Authentication`/`Rejected`/`Other` are preserved verbatim as
`Error::CustomTransport` because Eggfetch has no evidence of its own about
why a provider refused (same evidence path as stream `Dialer`).

**Not in scope.** Concrete carriers. A MASQUE CONNECT-UDP datagram stream, a
process-local UDP socket, and an inter-process channel are all follow-on work.
The library owns none of them; the test harness supplies a loopback UDP carrier
because a seam with no carrier cannot be exercised end to end.

**Diagnostics.** `H3ConnectionDiagnostic::remote_address` reports the route's
physical peer as path metadata for a routed generation, while SNI, `Host`,
cookies, auth, and certificate validation stay bound to the logical origin.
`H3RouteKind` continues to describe *discovery* (`Explicit` vs `AltSvc`), not
physical routing, so it is unchanged.

Evidence: `crates/eggfetch-core/tests/h3_datagram_route.rs` (loopback
fixtures only) and the crate-private `transport::datagram` unit tests. Compile
coverage lives in `tests/public_api_contracts.rs`.

### Version Policy

`HttpVersionPolicy::Http3Only` routes over QUIC directly (strict, no
fallback, no discovery). `Auto { allow_http3: true }` uses authenticated
Alt-Svc discovery: H2/H1 unless a fresh `h3` alternative is cached and not
suppressed; no fresh entry means never invent an H3 endpoint.
`Auto { allow_http3: false }` (default) never attempts H3. H3 never bypasses
proxy rules: proxy/UDS/custom-dialer/SNI routes are selected first in `pipeline::route::select_route()`.

### Error Classification

A strict HTTP/3 policy on a build without the `http3` feature is an
operator-visible build-configuration problem, not a transport failure. The
engine reports it as `Error::Unsupported` with a message that names the
missing capability (`HTTP/3 is not supported by this build: the http3 feature
was not compiled in`) instead of the generic missing-client wording
(`HTTP client not available for this protocol`), which is reserved for a
request that had no usable client for another reason.

The classification is produced by typed evidence: the requested
`HttpVersionPolicy` variant and the compiled HTTP/3 capability
(`http_version::Http3Capability`), both resolved without inspecting a
rendered message. `http_version::missing_client_error()` is the single
classification point and is used by both dispatch paths — the high-level
request path (`pipeline::hyper_dispatch::send_hyper_request`) and the native
frame path (`pipeline::send_native_http_body`) — so the two never disagree.

The failure is raised at the point where the standard route finds no usable
client, which is before any connection attempt. The native-caller downgrade
contract is unchanged: `Http2Only` and `Http3Only` without the matching
feature still negotiate down to HTTP/1.1 for native Rust callers, and `Auto`
always negotiates down rather than failing. Adapters that expose a
user-facing protocol control (the CLI and the FFI) reject the request
instead, before any connection is attempted.

### Alt-Svc Discovery (`transport/alt_svc.rs`)

Separate from the QUIC `sender_cache`: an origin may advertise an
alternative with no session, and evicting a failed session never erases the
advertised route.

- Origin key is normalized `(scheme, host, port)`; only `https` origins
  learn, and only `h3` protocol IDs are recorded (`h2`, drafts ignored).
- Retains alternative authority/port, `ma` expiry (default 24 h), and
  `clear`; `ma=0` never caches. Cache bounded at 64 entries, arbitrary-entry
  eviction, lazy expiry, no background tasks. No credentials/cookies/userinfo
  stored; alternative affects only UDP routing — `Host`, cookies, auth, and
  security policy always use the logical origin.
- Parsing is isolated and bounded (8 KiB header cap, 16 alternatives max,
  512 B authority cap). Malformed quoting, unknown protocols, bad ports,
  `ma` overflow, userinfo injection, and oversized values fail closed.
- Trust: learning requires authenticated HTTPS (verified TLS per policy,
  not `danger_accept_invalid_certs`), no proxy route, and hop-local origin.
  Plaintext `http`, proxy metadata, and cross-origin confusion are rejected
  before parsing (counted as `altsvc_rejected`). QUIC TLS validates the
  original origin (SNI = origin host), never the alternative hostname.

### Broken-Route Suppression

Per-origin suppression with exponential backoff (5 s base × 2ⁿ, 300 s cap,
deterministic `Instant` injection for tests), bounded at 64 entries.
Successful H3 use clears it; a changed alternative authority/port creates a
new generation that re-enables without waiting, while same-endpoint
re-advertisement preserves suppression. Only route failures
(`Connectivity`/`Protocol`/`Closed` from `Error` variants, never strings)
suppress; request-scoped `Other` (write/read/total timeouts) and graceful
drains never suppress. This is routing suppression, not retry policy.

### Safe H3-to-H2/H1 Fallback

`Auto` only, pre-commit only, replayable bodies only (`Empty`/`Bytes`;
one-shot streams never duplicate). `Http3Only` returns the H3 failure
strictly. Retry policy remains the only later-attempt mechanism after
ambiguous delivery. `total`/`connect`/`write`/`read` deadlines are monotonic
(reused, never restarted); fallback cannot bypass proxy or alter TLS
verification. Implemented via explicit `H3DispatchError { error,
body_committed, draining, failure_class }` rather than string inference.

### Draining (GOAWAY)

Observed through the pinned h3 0.0.8 API (requires the
`i-implement-a-third-party-backend-and-opt-into-breaking-changes` feature,
which only removes `#[non_exhaustive]` and exposes `ConnectionState`; no
runtime change, re-audit on version bump): `is_closing()` signals GOAWAY
(`RemoteClosing` on new streams) and driver `poll_close` carries the
application close code (`is_h3_no_error()` for graceful). Draining marks the
cached generation so no new streams are assigned; in-flight streams keep
their clones and the detached driver until complete. The drained generation
is evicted (generation-scoped via `Arc::ptr_eq`) and the next request
reconnects (counted as `h3_reconnected`). Close codes are preserved in
diagnostics via `close_reason`; close errors are never normalized into
success.

### Lifecycle

Per-origin (`host:port`) state machine:

`Vacant -> Connecting -> Ready -> Failed/Closed -> Evicted -> Reconnectable`

- One connection attempt per origin at a time. The per-origin
  `tokio::sync::OnceCell` serializes DNS + QUIC + h3 init; concurrent
  waiters share the same attempt.
- Failures are not cached (`OnceCell` keeps only success), so a failed
  origin stays reconnectable.
- Terminal transport failures evict the stale entry (scoped to the failed
  generation via `Arc::ptr_eq`, so a concurrent fresh connection is never
  dropped). Eviction removes only cache ownership: in-flight streams hold
  their own sender clones and the detached driver task keeps driving until
  they complete.
- Client drop releases cache ownership and the endpoint; driver tasks end
  when their connections close. In-flight bodies remain valid until
  consumed or dropped.

### Origin Cache

Bounded at 64 entries (`H3_CACHE_MAX_ENTRIES`), matching the spirit of the
SNI (256) / SOCKS (64) caches without a new LRU dependency. Eviction is
arbitrary-entry and never removes the origin being inserted. Boundedness is
pinned by unit tests in `transport/http3.rs` via `test-util` cache hooks
(`cache_len`, `contains_origin`); in-flight survival across unrelated
eviction is covered by `tests/h3_hardening.rs`.

### Address Fallback

DNS resolves the complete address set (not just the first record). Each
candidate is attempted in order under one shared connect deadline with a
fair share per remaining address (`remaining / addrs_left`), so a stalling
candidate cannot starve later ones. Cancellation drops the loop promptly.
All-address failure preserves the `Connect` (DNS) / `H3Connect`
(handshake) taxonomy without leaking sensitive detail.

### Timeouts

- `Timeout.connect` bounds DNS + QUIC handshake + h3 init as one budget
  shared across fallback attempts (phase `Connect` on expiry).
- `Timeout.total` stays the outer pipeline deadline and is never restarted
  per address or reconnect (phase `Total` wins when tighter).
- `Timeout.write` applies to streamed request-body progress via the
  pre-transport wrapper; stalls surface as `Write`, never as H3 protocol
  errors, and never evict the shared connection.
- `Timeout.read` applies to response-header waiting after request-body
  completion on Hyper/UDS routes, then response-body progress at the
  documented post-transport boundary (phase `Read`). Experimental H3
  currently applies it to response-body progress only.

### Idle Lifetime

QUIC idle derives from `PoolConfig::idle_timeout`
(`Limits::keepalive_expiry`), defaulting to 30 s when unset for
compatibility. `Timeout.pool` is an acquisition budget and never controls
idle lifetime. Quinn idles on packet activity while Hyper idles on pool
checkout, so the mapping is documented as policy-equivalent, not identical.
Idle connection counts (`max_idle_connections`) do not apply to H3's
one-connection-per-origin model.

### Stream Limits

Logical concurrency (pool permits, one per request) is separate from the
physical QUIC stream cap. `max_concurrent_bidi_streams` derives from the
effective per-origin in-flight limit (`max_in_flight_requests_per_origin`
or alias `max_connections_per_host`) when set (so the transport never
contradicts configured concurrency), otherwise 100. Unidirectional streams
stay at 100 (control traffic). Every H3 request still holds a pool permit,
so the logical per-origin limit remains the upper bound on concurrent
streams.

### Failure and Retry

The transport never retries internally (except draining eviction, which
creates a fresh generation for the *next* request, never resending the
current body) and never replays one-shot bodies. Stale entries are evicted
on transport failure and the original error is returned; replayable
idempotent requests reconnect only through the existing retry machinery on
a later attempt, or via safe `Auto` fallback pre-commit. Only `H3Connect`
is retryable; `H3ConnectionClosed` / `H3Stream` / `H3Protocol` are not.

### Error Taxonomy

| Error | Meaning |
|-------|---------|
| `H3Connect` | QUIC connection failed, including caller-owned route establishment and route I/O during the handshake (retryable for replayable requests) |
| `H3ConnectionClosed` | Peer closed the connection (not retried) |
| `H3Stream` | Stream error (not retried) |
| `H3Protocol` | HTTP/3 protocol error (not retried) |

### Stress Evidence

`crates/eggfetch-core/tests/h3_hardening.rs` (loopback fixtures only): connect/total
precedence, stalled-body read timeout, shared concurrent init, per-host
pool gating, failure non-poisoning, distinct-origin stabilization,
fail/reconnect cycles, partial-body drop reuse, client-drop release, and
prompt cancellation with continued usability.

`crates/eggfetch-core/tests/h3_datagram_route.rs` (loopback only): explicit H3
and Alt-Svc H3 over a caller route, generation reuse, refused/rejected/
unauthenticated route classification, connect-budget bounding, undersized
carrier refusal at establishment, `Http3Only` strictness, Alt-Svc suppression
of a repeated pre-commit route failure, per-generation eviction, client-drop
release, back-pressure under a slow carrier, and provider `Debug` redaction.

`crates/eggfetch-core/tests/h3_alt_svc_discovery.rs` (loopback only): explicit strictness,
Auto discovery (learn-then-H3), suppression with fast skip and new-generation
recovery, safe fallback with monotonic deadlines, draining reconnect,
exact observability, and adversarial cases (plaintext/injection/oversized/
stale/cancellation/clear, SNI preservation, one-shot non-replay).

`crates/eggfetch-core/tests/h3_interop_qualification.rs` (deterministic loopback controls
mapped to `qualification/http3/corpus.json`; external cases are selected by
`scripts/h3_qualification.py`): mandatory Quinn self-interop, GET/HEAD, buffered
and streaming POST upload, 1 MiB streaming download, 20-way multiplexed
concurrency, H3 trailers after EOF, upload/download cancellation with client
recovery, stream reset / mid-response-drop, graceful connection close and
GOAWAY reconnect (with `h3_reconnected` observability), authenticated
Alt-Svc alternative-port discovery under `Auto { allow_http3: true }`, explicit
IPv4 loopback, UDP-blackhole connect-budget termination,
bad-then-good non-poisoning, server-restart reconnect, 100-request reuse soak,
fail/reconnect stabilization, 70-origin boundedness beyond the 64-entry cache,
cancellation storms, construction/drop loops, exact metrics with truthful `None`
H3 per-response metadata, IPv6 capability detection, and a doc-pinned
platform-scope check. The external adapter path can execute the same generic
endpoint cases plus client-driven cancellation (before headers, during upload,
during download). Server-controlled cases (`stream_reset`,
`graceful_connection_close`, `goaway_reconnect`, `alternative_port`) run only
when the manifest supplies matching `controls` URLs (validated like the main
endpoint); a declared capability without its control URL stays **unsupported**
and does not count as an independent-server pass for that case alone.
HTTP/3 remains **experimental**; this harness does not change that verdict.

The implementation-neutral case contract is
`qualification/http3/corpus.json`. Adapter manifests must capture an exact
source revision or immutable image digest and are run by
`scripts/h3_qualification.py`. Results retain pass/fail/unsupported status
per implementation and per case in JSON; missing external servers never pass
the gate. The qualification-only impairment contract is
`qualification/http3/impairment-matrix.json`, coordinated by
`scripts/h3_impairment.py` with a platform-specific namespace/netem runner.

### Dependency and Upstream-Risk Review (2026-09-11 frozen-tree audit)

Pinned for this milestone (exact versions from `Cargo.lock` at review time):

- `quinn 0.11.11` (`rustls` + `ring` + `runtime-tokio`)
- `quinn-proto 0.11.16`, `quinn-udp 0.5.15` (transitive QUIC transport)
- `h3 0.0.8` with `i-implement-a-third-party-backend-and-opt-into-breaking-changes`
  (exposes `ConnectionState::is_closing()` / `is_h3_no_error()`; re-audit on bump)
- `h3-quinn 0.0.10` bridge
- QUIC/TLS companions: `rustls 0.23.45`, `ring 0.17.14`,
  `tokio-rustls 0.26.4`, `tokio 1.52.3`, `http 1.4.2`
  (`hyper 1.10.1` remains the H1/H2 engine; H3 bypasses hyper)

Hyper's HTTP/3 integration remains unfinished upstream and the h3
ecosystem still carries active correctness/interoperability work around
clean close, buffered data, stream reset/cancel, GOAWAY, QPACK/frame
parsing, and connection-driver lifecycle. In particular, [h3 issue #338](https://github.com/hyperium/h3/issues/338)
reports that buffered frame data can be discarded when a QUIC connection
error arrives in the same receive batch; the affected h3 0.0.8 frame-layer
behavior can turn an otherwise clean close into a truncated/error response.
EggFetch has no proven workaround for that ordinary-response path, so this
is a graduation blocker. Related open reset/STOP_SENDING work remains
tracked in the H3 upstream-risk ledger. No unsupported fork of h3/Quinn is
introduced to force graduation, and no dependency upgrade is taken in this
milestone: the required independent and impairment evidence is also absent,
so changing versions now would invalidate the completed frozen-tree gates.
Any future upgrade must land before a new freeze and requalification.

### Dependency and Upstream-Risk Re-Audit (2026-11-16, M008)

Current resolved pins from `Cargo.lock` (tree
`f11a46b28df88f43e923d5211f82985784daaf40`; lockfile unchanged by this
audit):

- `quinn 0.11.11` (`rustls` + `ring` + `runtime-tokio`)
- `quinn 0.11.12`, `quinn-proto 0.11.19`, `quinn-udp 0.5.16`
  (RUSTSEC-2026-0523 / 0524 / 0538 floors)
- `h3 0.0.8` with `i-implement-a-third-party-backend-and-opt-into-breaking-changes`
  (`ConnectionState::is_closing()` / `is_h3_no_error()` still required for drain)
- `h3-quinn 0.0.10`
- Companions: `rustls 0.23.46`, `tokio-rustls 0.26.4`, `tokio 1.53.3`

crates.io on 2026-11-16 still has no `h3` newer than 0.0.8 and no
`h3-quinn` newer than 0.0.10. [PR #339](https://github.com/hyperium/h3/pull/339)
remains open, so [issue #338](https://github.com/hyperium/h3/issues/338)
stays a **graduation blocker** with no eggfetch workaround on the
response-header path. [Issue #361](https://github.com/hyperium/h3/issues/361)
remains an open cancellation wire-code limitation (STOP_SENDING during a
pending read). GHSA-6xvm-j4wr-6v98 and RUSTSEC-2026-0523 / 0524 / 0538 are
addressed by the resolved Quinn pins above. A Quinn-only bump does not clear
#338. No fork, vendor, or `[patch]` is introduced. Machine-readable ledger:
`qualification/http3/upstream-risk-ledger.json`. Nested
`qualification/embedded/*/Cargo.lock` graphs are separate evidence trees —
`scripts/check_security.sh` covers the workspace root lock only.

### Interoperability Evidence (this milestone)

- Deterministic loopback Quinn/h3 fixtures are mandatory and green
  (`h3_hardening`, `h3_alt_svc_discovery`, `h3_interop_qualification`).
  The interop corpus covers GET/HEAD, request bodies (buffered upload),
  large streaming download, concurrent multiplexed requests, response
  trailers, cancellation/reset, server-restart reconnect, early-close /
  mid-response drop termination with client recovery, UDP-blackhole
  budgets, bad-then-good non-poisoning, 100-request reuse soak,
  fail/reconnect stabilization, cancellation storms,
  construction/drop loops, many-distinct-origin boundedness, exact
  metrics with truthful `None` H3 per-response metadata, and IPv6
  capability detection. Alt-Svc alternative authority/port, suppression,
  safe fallback, and draining are covered in
  `h3_alt_svc_discovery.rs`.
- External independent servers (ngtcp2/nghttp3, quiche, quic-go, …) are
  supported through the pinned adapter manifest and capability-selected
  cases. Generic endpoint cases run through the same EggFetch client path;
  server-controlled cancellation/reset/GOAWAY/restart cases remain
  unsupported until the adapter supplies those controls. No external-server
  pass is claimed in this milestone.
- Real-network public-origin spot checks are manual qualification
  supplements, not Tier 1; none are claimed in this milestone. The
  manual procedure below is the qualification instrument when spot
  checks are run.
- Deterministic local impairment coverage includes UDP blackhole,
  bad-then-good origin behavior, server restart, early-close / mid-response
  drop, cancellation during connect, and cancellation storms. The complete
  required loss/reordering/jitter/duplication/MTU/address-family matrix is
  represented in `qualification/http3/impairment-matrix.json`; execution
  remains qualification-only and unsupported scenarios stay explicit.

#### H3 impairment runner (qualification-only)

The matrix is coordinated by `scripts/h3_impairment.py`. Pass a Linux netem
runner that understands the coordinator contract:

```bash
python scripts/h3_impairment.py \
  --runner scripts/h3_impairment_netem.py \
  --output target/h3-impairment.json
```

The runner receives `SCENARIO_ID` and an output path, and sets
`EGGFETCH_H3_IMPAIRMENT_SCENARIO`, `EGGFETCH_H3_IMPAIRMENT_OUTPUT`, and (when
netem is applied) `EGGFETCH_H3_IMPAIRMENT_NETEM_ACTIVE=1` for the matching
`cargo test -p eggfetch-core --test h3_impairment_scenarios` case.

Privileged Linux (`unshare`/`ip netns`, `tc netem` on loopback) is required for
packet loss, reordering, duplication, jitter, MTU clamp, and mid-transfer path
loss scenarios. macOS and Windows runs record `unsupported` for those rows; that
is **not** graduation evidence and does not count as a completed matrix. Example
fixed loss rates recorded in runner JSON: **1%** (`packet_loss_low`) and **20%**
(`packet_loss_high`).

Scenarios that use local fixtures only (`udp_blackhole`, `udp_rejected`,
`server_restart`, `first_address_unreachable`, and address-family rows when the
host exposes both families) can produce `pass`/`fail` without netem. Tier 1 runs
only the socket-free contract self-test in `scripts/test_h3_qualification.py`,
not the netem runner.

### H3 Diagnostics

When the `http3` feature is enabled, `Client::transport_metrics()` also
provides `TransportMetrics::h3_diagnostics()`. Each entry is a bounded,
point-in-time copy of Quinn state for one connection: stable connection ID,
selected remote UDP address, optional local IP, smoothed RTT, path
packet/loss counters, connection UDP datagram/byte totals, explicit-versus-
Alt-Svc route kind, Alt-Svc generation, and a sanitized close category/code
after shutdown. The store is limited to 64 entries and retains snapshots only;
it never retains a Quinn connection handle, origin hostname, request/response
headers, cookies, body bytes, or peer-provided close-reason text.

The pinned Quinn/h3 APIs do not expose a reliable count of active HTTP/3
streams on a reused multiplexed connection, so `open_streams` is explicitly
`None`. Hyper socket reuse and per-response QUIC metadata remain unavailable
and are not estimated. These snapshots are diagnostic evidence, not a
stability or graduation signal by themselves.

### Manual Public-Origin Spot-Check Procedure (Tier 2/manual, not CI)

Do not bake volatile public hostnames into Tier 1 tests. When a
qualifier runs spot checks, follow this procedure and record the
ledger fields below:

1. Pick a small set of major public HTTPS origins known to advertise
   H3 at qualification time (record the exact hostnames and date;
   they are volatile and are not part of the repo).
2. For each origin, over authenticated HTTPS with default trust:
   confirm the first request discovers Alt-Svc, then confirm a later
   eligible request selects H3 with the correct protocol version and
   response content.
3. With UDP blocked (e.g. firewall drop, not just unplugged), confirm
   the request still terminates within the configured
   timeout/cancellation contract and falls back to a usable H1/H2
   path where the policy permits it.
4. Confirm diagnostics expose no credentials (redaction policy holds).
5. Vary DNS/IPv4/IPv6 where available and confirm no permanent
   poisoned state (a later request to a healthy origin succeeds).
6. Record per origin: date, origin, negotiated protocol, result, and
   whether any failure was transient Internet failure versus a
   deterministic EggFetch failure. Transient Internet failure is not
   graduation evidence and never fails Tier 1.

Ledger for this milestone: no public-origin spot-check pass is
claimed; the fields above are empty by design until a qualifier runs
the procedure on a frozen SHA.

### Resource and Platform Scope

- **Short controls** (fast Tier 1): 100 sequential reused-H3 requests, 10
  fail/reconnect cycles, 20-iteration cancellation storms, 20-iteration
  construction/drop loops, 70-distinct-origin boundedness, 20-way
  multiplexed concurrency, and 1 MiB streaming download
  (`h3_interop_qualification.rs`).
- **M009 local soak** (same file, `http3` feature): 1 000 sequential reuse,
  50 fail/reconnect cycles (blackhole then good origin), 50 cancellation
  timeouts plus 30 partial-body drops then one full recovery, and 100
  client construction/drop loops (one GET each). On Linux, post-warmup
  `VmRSS` and open-fd count must stay within a bounded envelope (not exact
  equality); other OSes skip numeric sampling and still enforce behavioral
  contracts (`h3_connections_created`, diagnostics cap, successful recovery).
  `TransportMetrics::h3_diagnostics()` stays at most 64 entries with no
  origin hostname, header, or close-reason text in debug output.
  Long-duration RSS/descriptor soak with allocator-threshold policy
  remains extended-tier future work (`eggfetch-bench` `resource_monitor`
  stays H1/H2-only).
- Fuzz coverage for EggFetch-owned Alt-Svc parsing/state lives in
  `fuzz/fuzz_targets/fuzz_alt_svc.rs` (header parsing, cache
  learn/expiry/clear bounds, trust gating, plus suppressor
  observe/suppress/recover transitions) plus deterministic adversarial
  unit/integration tests; h3/QPACK internals are not re-fuzzed.
- Platform rows record only what was executed on that host. An unexecuted
  row is not a failure and is not a support claim.

| OS | arch | build features | deterministic H3 suites | soak (M009) | IPv6 | impairment (netem) | support evidence? |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Darwin | arm64 | `cargo test -p eggfetch-core --all-features --test h3_interop_qualification` | local corpus + short resource controls in `h3_interop_qualification.rs` (2026-11-16 on developer host) | four M009 soak tests in same target (1k reuse, 50 fail/reconnect, 50+30 cancel/partial-drop, 100 client drop); RSS/fd envelope skipped (no `/proc`) | capability probe only (`ipv6_availability_is_detected_not_assumed`); loopback H3 via IPv4 | not executed (macOS has no netem runner) | local developer evidence only — not product support |
| Linux | x86_64 (ubuntu-latest CI) | `cargo test -p eggfetch-core --all-features` via `./scripts/check.sh` | H3 suites in workspace Tier 1 (including `h3_interop_qualification`) on Stage C freeze `cef0e7aa…` (2026-11-16; M011–M012) | four M009 soak tests; construction/drop uses one reused peer and a 32 MiB Linux `VmRSS` envelope (measured ~21 MiB) | not executed as a separate row | not executed | CI / Tier 1 evidence only — not product support |
| Windows | — | not executed | not executed | not executed | not executed | not executed | no |

### Production Graduation Decision (2026-09-11, re-affirmed 2026-09-12): experimental retained

HTTP/3 remains **experimental** for ordinary request/response operation.
The objective gate in
`plans/http3-production-qualification-program.md` does not
pass yet; concrete blockers:

1. No two-independent-non-Quinn-server interoperability pass recorded
   on the current executable freeze recorded in
   `plans/httpx-parity-correction-status.md` (the
   deterministic H3 suites re-pass on each qualified tree — see the
   ledger for the current freeze and per-suite evidence); the current evidence ledger is
   `plans/http3-independent-interop-and-impairment-qualification-evidence.json`;
   the narrative record is `plans/http3-production-qualification-evidence.md`.
2. No public-origin Alt-Svc spot-check ledger recorded.
3. Impairment harness covers blackhole/restart/early-close/cancellation
   locally; packet-loss/reordering/jitter/duplication/MTU/address-family
   matrix execution remains unavailable without a namespace/netem runner.
4. Upstream h3 issue #338 (buffered data lost on connection close) remains
   open and has no EggFetch workaround or reachability proof; related
   cancellation/reset issues remain under review. Graduation must be
   evidence-driven, not label-driven.

Removing the experimental label requires the full gate (deterministic
suites + Alt-Svc/fallback/draining + two independent interop passes +
spot checks + impairment/resource + no known corrupting upstream issue
+ documented platform scope + green Tier 1/extended). Advanced QUIC
features (0-RTT, WebTransport, datagrams, MASQUE, migration) stay
separately experimental/unimplemented regardless.

### Production Graduation Decision (2026-11-16, M010): experimental retained

Ordinary HTTP/3 request/response operation remains **experimental**.
M006–M009 closed the harness, audit, soak, and platform-table
predecessors. The objective gate still fails on operational evidence
rows. Open blockers on this decision:

1. **Independent servers:** no two non-Quinn servers (ngtcp2/nghttp3,
   quiche, quic-go, or MsQuic) passed the corpus through
   `scripts/h3_qualification.py` with a private manifest. Local Quinn
   corpus coverage is green; that is not independent-server evidence.
2. **Independent drain:** no non-Quinn peer demonstrated
   `goaway_reconnect` / stream reset / graceful close via control URLs.
3. **Public origins:** `qualification/http3/public-origin-ledger.json`
   records a shortfall (0 of 3 required successful origins). The
   historical empty ledger under `plans/` was not overwritten.
4. **Impairment matrix:** `scripts/h3_impairment_netem.py` exists (M007),
   but no privileged Linux namespace/netem coordinator run produced an
   all-pass matrix on this host (Darwin arm64 → `unsupported`). An
   `unsupported` matrix is not graduation evidence.
5. **Upstream:** `qualification/http3/upstream-risk-ledger.json` (M008)
   still names h3 #338 / PR #339 as a graduation blocker; #361 stays
   outside any supported STOP_SENDING wire-code claim.
6. **Platform claim:** the M009 table has a filled Darwin arm64 developer
   row only. No Linux or Windows runtime support claim is made.

Default Rust version policy is unchanged: `Auto { allow_http3: false }`.
Caller-owned datagram routing, 0-RTT, WebTransport, application
datagrams, MASQUE, and connection migration remain experimental or
unimplemented. The stock CLI enables `http3` and requires explicit `--http3`
(strict H3; a no-flag CLI invocation stays TCP). Native Python with all
protocol options omitted can learn H3 from verified Alt-Svc; `http3=False`
opts out and `http3=True` is strict. FFI default features do not gain `http3`.
This decision is documentation-only relative to the Stage C binding;
executable-input changes from M006/M007/M009 still require their own
exact-SHA Stage C renewal on the freeze that contains that work.

### Python API

```python
client = eggfetch.Client(http3=True)
r = client.get("https://example.com")  # Uses QUIC
```
