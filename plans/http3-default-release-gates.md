# Gates for default HTTP/3

Decision baseline: `164c6b8068acb2ca7a04d04f865050d20c87c074`. This checklist replaces no historical qualification record and makes no runtime change.

## Scope and sequence

1. **Ship the capability first.** Build H3 into stock CLI artifacts and test explicit H3 without Cargo feature overrides. Standard Python wheels already compile H3; do not confuse that with automatic use. Keep core lean/no-default builds and explicit strict H3.
2. **Default to opportunistic discovery only after qualification.** For eligible direct HTTPS connections, use existing TCP for the first request, learn from authenticated Alt-Svc, and consider QUIC only for a subsequent request while the advertisement is valid. Ordinary HTTP, unverified TLS, UDS, explicit H1/H2 and effective proxy routing must not gain an implicit direct UDP path. Keep a documented way to turn off automatic H3 without turning off H2. No 0-RTT, cross-process Alt-Svc persistence, or new DNS discovery in this rollout. A one-request CLI invocation is not expected to negotiate H3 automatically on a cold cache.
3. **Do not change facade defaults as collateral.** Native Python currently defaults to H1 unless H2 is requested. HTTPX and HTTPX2 facade defaults are compatibility contracts and remain unchanged; review any native Python default change separately, without silently enabling H2. Rust's lean profile and explicit version policies remain distinct from stock artifact policy.

## Required evidence before default use

- **Startup and network neutrality:** Create the direct UDP endpoint lazily, after eligibility and a usable advertisement. Today the connector eagerly binds IPv4 `0.0.0.0:0`; flipping Auto now makes ordinary client creation depend on UDP and does not qualify IPv6-only networks. Exercise ordinary TCP and proxy use when UDP creation is unavailable, plus direct H3 over IPv4 and IPv6. Preserve custom route/dialer policy and fail closed for explicit H3-only.
- **Correct routing and trust:** Default-installed artifact gets a TCP response first, then a real H3 response on the same client with valid authenticated Alt-Svc; no UDP beforehand. Validate expiry/clear, origin SNI and certificate, private CA, invalid cert/hostname, hybrid TLS policy, and real configured proxy traffic without an origin UDP path. Negative runs must assert the reason and transport, not simply accept a timeout.
- **Bounded fallback and no duplicate writes:** Exercise missing UDP responses, route suppression and recovery, same total deadline, cancellation, stream close/drain, committed POST counted once, and streaming/non-replayable request bodies. Use local fixtures, with TCP success demonstrated independently.
- **Resource and interoperability:** Verify bounded UDP descriptors, driver tasks, connections, and origin/cache state across many transient clients, many origins, failure cycles, and partial-body drops. Extend independent interop from pinned aioquic to a second non-Quinn implementation for GET/POST, long streaming, trailers and cancellation/drain. Public origin spot checks supplement, not replace, deterministic qualification.
- **Exact release artifacts:** Freeze source and lockfile. Exercise default CLI artifacts and installed standard wheels on advertised targets; run the full non-publishing wheel/sdist rehearsal and renew the executable-bound Stage C HTTPX/HTTPX2 checks. A three-platform CPython 3.12 explicit-H3 smoke is not that matrix. Record successful run/artifact identifiers, supported surfaces, and the operator rollback switch before release.

Existing CI: [explicit artifacts](https://github.com/eggstack/eggfetch/actions/runs/50705195376), [loopback lifecycle](https://github.com/eggstack/eggfetch/actions/runs/50705195390), [stock hybrid TLS](https://github.com/eggstack/eggfetch/actions/runs/50705195196). These are baseline evidence, not a pass for a changed default. The added loopback CI cases qualify explicit Auto policy and are not tests of the packaged defaults.

References: [HTTP/3 connection management](https://www.rfc-editor.org/rfc/rfc9114.html#section-3), [Alt-Svc host authentication](https://www.rfc-editor.org/rfc/rfc7838.html#section-2.1).
