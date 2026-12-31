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

## Candidate evidence (Dec 25, 2026)

The isolated candidate adds lazy per-family UDP endpoints, atomic bounded cache
ownership, safe mixed-family address probing and native Python learned Alt-Svc.
Rust callers retain their existing default; opt in on `ClientBuilder` with
`http3_discovery(true)`. Native Python omission of all protocol options selects
H1 plus learned H3. Set `http3=False` (optionally with `http2=True`) to opt out
without changing the requested TCP policy; `http3=True` remains strict H3.
Explicit protocol options, HTTPX/HTTPX2 facade defaults, and the cold one-shot
CLI behavior are unchanged. No cross-invocation Alt-Svc persistence.

The following are successful **staged Linux** runs, not final-release evidence:

- [Lazy family and authenticated routing](https://github.com/eggstack/eggfetch/actions/runs/51549369558)
- [Mixed family and installed explicit Auto](https://github.com/eggstack/eggfetch/actions/runs/51581696306)
- [Bounded cache under cold churn](https://github.com/eggstack/eggfetch/actions/runs/51609331039)
- [Independent discovery policy with and without H2](https://github.com/eggstack/eggfetch/actions/runs/51638743430)
- [Installed native omission/opt-out and frozen facade wire behavior](https://github.com/eggstack/eggfetch/actions/runs/51640676129)
- [Independent quic-go streaming, trailers and cancellation](https://github.com/eggstack/eggfetch/actions/runs/51664681682)
- [UDP socket denial, authenticated CONNECT and IPv6 loopback](https://github.com/eggstack/eggfetch/actions/runs/51666594224)
- [Transient-client lifetime and resource reclamation](https://github.com/eggstack/eggfetch/actions/runs/51689052166)
- [IPv6 strict/learned H3 with kernel-denied IPv4 socket creation](https://github.com/eggstack/eggfetch/actions/runs/51712098429)

The last gate is process-level, not a true IPv6-only network test. The
unprivileged namespace was unavailable on the Linux CI runner; the retained
namespace probe explicitly reports that gap and exercises ordinary IPv6 loopback
instead. Resource reclamation measures cache ownership, transient socket/task
counts and peer connections, not a universal bound on active connections.

The consolidated non-publishing workflow `.github/workflows/http3-auto-qualification.yml`
runs one set of Linux core tests, one installed native/CLI build with independent
aioquic and network denial fixtures, and independent quic-go interoperability.
Its scripts under `scripts/h3-qualification/` retain the wire assertions and
private CA setup from the rehearsals. Process measurement and quic-go tests use
temporary isolated Rust integration test targets and remove them after execution.

**Still required:** successful consolidated exact candidate gate; reviewed
eight-profile Rust API oracle snapshot update and semver; freeze final
source/lockfile; advertised target installed tests; full wheel/sdist rehearsal
and renewed Stage C HTTPX/HTTPX2 compatibility evidence, security and ordinary
CI. A true IPv6-only network remains unqualified until actually tested or an
explicit support decision is recorded. No merge/publication follows from
these staged results alone.

### Reviewed candidate input freeze

The consolidated qualification passed on [c9660b85](https://github.com/eggstack/eggfetch/actions/runs/51734765070) (all three Linux jobs). The pinned [Rust API oracle](https://github.com/eggstack/eggfetch/actions/runs/51734604030) passed all eight profiles and 223 semver checks (30 skipped), with only the reviewed additive builder method in the eight snapshots. These exact snapshots are integrated without the temporary diagnostic workflow. The executable source is unchanged from f3852297259f6a0adf000a2255a38eae8360c125; Cargo.lock Git blob is 505cf88bd0a604f53ae1d9517dc6e88fc0c51945, identical to main at 01ee6e4add90a956e2b442476984784a043fd9a7. The combined commit must still pass ordinary CI and full frozen release artifact qualification; the true IPv6-only network gate remains outstanding.

### Corrective re-freeze

The first combined candidate `764eca34da386d285fd60d67f075dd009dda6167` passed
all three consolidated Linux jobs, but failed ordinary formatting and a pinned
reference SOCKS HTTPS test whose relay attempted to parse TLS ciphertext as
ASCII HTTP. The corrective candidate incorporates the reviewed formatting and
private lint fixes from `90882b1e251b03bd759ae6afdcba528830315dcc` (ordinary
Tier 1 and focused core/lifetime [passed](https://github.com/eggstack/eggfetch/actions/runs/51758710918))
and the test-only binary-safe SOCKS fixture from
`04d727f0c938b964ab14b41ed28d7a8692702271` (both mandatory profile SOCKS modules,
13 tests each, [passed](https://github.com/eggstack/eggfetch/actions/runs/51758061155)).
The Cargo.lock blob is unchanged. Prior runs remain historical evidence; all
final qualification must bind to the corrected candidate. True IPv6-only
network qualification is still outstanding.

### Early-response correction

The exact corrective freeze `1eeaac925eb4c01042cb99639db1530e43c69fcc`
passed ordinary and Stage C checks but exposed a real peer STOP_SENDING
H3_NO_ERROR race in the independent quic-go strict request. As permitted by
[RFC 9114 §4.1](https://www.rfc-editor.org/rfc/rfc9114.html#section-4.1),
only a typed remote H3_NO_ERROR during DATA or FIN allows receipt of the
actual response; no response, other reset codes, and producer errors remain
failures after commit, never permitting fallback or replay. The producer
ceases polling immediately when a DATA send detects that stop. This is not a
promise to receive an early response while the producer is indefinitely
stalled before its next DATA send. Reviewed source `29a539df03cf3e6b7b3944d2318faad46d510043`
passed the three [consolidated gates](https://github.com/eggstack/eggfetch/actions/runs/51781189194)
and [format, Clippy and committed negative regressions](https://github.com/eggstack/eggfetch/actions/runs/51781205992).
The independent peer observed each FIN/DATA early-response and abort request
once, with valid response status/body and retained normal upload/stream/cancel
coverage. Cargo.lock is unchanged; all exact final release gates require
requalification on the new freeze. Prior partial artifacts are historical.
True IPv6-only network qualification remains outstanding.

### Windows installed fixture correction

The release artifact and executable freeze remains
`bba1046f6d6d362a8cb0f162798cc63a237f232c` (unchanged Cargo.lock).
Three Windows installed-platform attempts had completed the opt-out wire
assertions but hung during Python Proactor SSL fixture shutdown. The
[corrective Windows rehearsal](https://github.com/eggstack/eggfetch/actions/runs/51803530604)
built and installed that exact frozen source and applied only the reviewed
fixture cleanup. The stock CLI and sync/async strict HTTP/3 checks passed;
wrong trust was refused. Opt-out and facade requests stayed HTTP/1.1 with
zero UDP attempts and 16 closed TCP handlers. Omitted native options learned
HTTP/3, the committed POST occurred once with no TCP replay, and three UDP
blackhole datagrams preceded TCP recovery. All four candidate TCP handlers
and the event loop closed cleanly.

This follow-up integrates the identical fixture-only cleanup, retaining
owned tasks and bounded shutdown; runtime source, manifests, lockfile and
package build configuration are unchanged. Artifact provenance remains the
frozen commit above, not this fixture/documentation revision. A true
IPv6-only network and remaining macOS release evidence are still outstanding.

### Dec 27 reconciliation with current main

Main advanced to `3476a81d373ab1796874eeda7e59c3517c9dfb2c` with
core, proxy, transport, Python, CLI, and packaging fixes. The old native
and package proof on `bba1046` and `e9804db` is retained only as historical
evidence. The combined source must be frozen and independently rerun:
ordinary CI, focused actual wire gates, Rust API oracle, Stage C
facades/downstream/security and full installed wheel/sdist matrix.
No package or native platform qualification transfers automatically.
Preserve current main's compatibility and security fixes. Do not
retry old missing macOS jobs to qualify this new combined source.

### Dec 29 release-repair executable freeze (PR #39)

The automatic native Python discovery implementation is already on main
(PR #37); this corrective PR does not change that default. The frozen
executable candidate is `88772c085f628f93940c3009483464a17b36dae3`, tree
`eda69ffa0fc59ed0512ec8fa2398e7c293c69c82`, with the unchanged Cargo.lock
blob `505cf88bd0a604f53ae1d9517dc6e88fc0c51945`.

- [Ordinary CI](https://github.com/eggstack/eggfetch/actions/runs/52437642020)
  and all three [focused core, installed and independent interoperability
  gates](https://github.com/eggstack/eggfetch/actions/runs/52437641944) passed.
- [Stage C](https://github.com/eggstack/eggfetch/actions/runs/52437651065)
  passed extended, security and required profiles (2387 passed, one
  approved skip each). The Rust API oracle passed all eight profiles
  and 223 semver checks (30 skipped).
- [Full wheel and sdist rehearsal](https://github.com/eggstack/eggfetch/actions/runs/52437658630)
  passed: 32 wheels, one sdist and assembled artifact 18117111580,
  SHA-256 `2f23fd59b823ea1d6adf5849c4be7bbab6381f800912ae6048daaadcbe86103f`.
  No publication.
- [Installed native platform gate](https://github.com/eggstack/eggfetch/actions/runs/52437654097)
  explicitly checks out the freeze above. Merge requires completed success
  on Linux ARM, Windows and actual Apple Silicon, including the Mac
  retry (job 162282107160); a canceled job does not count as proof.
  The run and its job conclusions are the authoritative platform evidence.

The separate earlier IPv6 loopback/process IPv4 socket-denial evidence is
not a true IPv6-only network qualification. That limitation remains
explicitly unqualified, as does receipt of an early H3 response during an
indefinitely stalled request producer. HTTP/3 remains experimental and
outside the facade Stage C support decision. The exact current native
operator opt-out is `http3=False` (optionally `http2=True`); `http3=True`
remains strict H3. A cold one-shot CLI invocation and HTTPX/HTTPX2
facades retain their prior behavior. The recorded qualification and merge
are not authorization for tagging or publishing a release.

### Dec 30 coordinated 0.5.0 executable freeze (PR #42)

The executable candidate `f429b30e22e44c2d2755c851e9c3cd8c5ac973a9` (tree
`338f5bf45abcf394a6ab635a447c4e5bc1871bf0`, Cargo.lock blob
`0a8d7fcdc671566d3249d238fc1dd715279a5b9c`) includes the bounded deflate
replay and registry hybrid TLS provider corrections. The prior qualification
does not transfer. The candidate passed:

- [Ordinary CI](https://github.com/eggstack/eggfetch/actions/runs/52696969638)
  and [all three focused H3 gates](https://github.com/eggstack/eggfetch/actions/runs/52696969639).
- [Extended Stage C and security](https://github.com/eggstack/eggfetch/actions/runs/52697099788):
  required installed-wheel facades each 2394 passed, one approved skip;
  Rust API oracle eight profiles/223 semver checks, downstream portfolio
  and security passed.
- [Installed native Linux ARM64, Windows, Apple Silicon macOS](https://github.com/eggstack/eggfetch/actions/runs/52697099887):
  stock CLI and native wheel explicit strict H3, authenticated Alt-Svc
  discovery on native omission, opt-out, UDP loss fallback and no committed
  replay; stock preferred hybrid TLS and explicit required-hybrid policy.
- [Full nonpublishing wheel and sdist rehearsal, attempt 2](https://github.com/eggstack/eggfetch/actions/runs/52697099942/attempts/2):
  32 wheels plus one sdist, aggregate job 163131212935, artifact 18224031633,
  archive SHA-256 `a6bda571a725635cd7fcc0f863376dbfb0d2ccc8845b4dae43ac5910b3ed02e8`.

A true IPv6-only network and early H3 response during an indefinitely stopped
request producer remain unqualified. Native Python omission can learn H3
from verified Alt-Svc; `http3=False` opts out and `http3=True` is strict.
Stock CLI requires explicit `--http3`; the HTTPX/HTTPX2 facades and FFI/Node
defaults are unchanged. This is experimental native H3 support, not a
facade-H3 support decision or a formal post-quantum compliance claim. No
release, publication or tagging was performed.

### Post-PR#43 0.5.0 requalification (2026-12-31)

PR #43 (`6f1d9494`) added the bounded complete CONNECT head codec and made
`eggfetch-http-connect`'s Tokio dependency optional behind the default
`async-io` feature. The post-PR#43 executable freeze is
`011d5ea7a40e57460f754c6cf984681a813bcc78` (tree
`ee616642ff05b5eb484382f03442a0098f6f0854`, Cargo.lock blob
`0a8d7fcdc671566d3249d238fc1dd715279a5b9c`); the qualification workflows
were triggered by the workflow-only descendant
`297c3244890f2b26800443bd4f1fd5861bc20dfa`. The candidate passed:

- [Stage C and security](https://github.com/eggstack/eggfetch/actions/runs/52937543358):
  required installed-wheel facades each 2394 passed, one approved skip; Rust
  API oracle eight profiles/223 checks (30 skipped), downstream portfolio
  `overall_pass: true`, lifecycle 49 passed, soak 11 passed, and security
  preflight passed (278 crate dependencies, no vulnerabilities; one allowed
  yanked `pin-project-lite` 0.2.17 warning).
- [Installed native Linux ARM64, Windows, Apple Silicon macOS](https://github.com/eggstack/eggfetch/actions/runs/52937544835):
  stock CLI and native wheel explicit strict H3, authenticated Alt-Svc
  discovery on native omission, opt-out, UDP loss fallback and no committed
  replay; stock preferred hybrid TLS and explicit required-hybrid policy.
- [Full nonpublishing wheel and sdist rehearsal](https://github.com/eggstack/eggfetch/actions/runs/52937543464):
  routine and package validation passed; 32 wheels plus one sdist validated
  and assembled (job 163912281300), artifact `pypi-distributions`
  18319989524, archive SHA-256
  `c6baaf8044963e89335600659acb04827ac9c6cf2cf601a2d48c65ba097872bc`,
  size 159,551,207 bytes, expires 2027-01-07T09:49:20Z.

A true IPv6-only network and early H3 response during an indefinitely stopped
request producer remain unqualified. Native Python omission can learn H3
from verified Alt-Svc; `http3=False` opts out and `http3=True` is strict.
Stock CLI requires explicit `--http3`; the HTTPX/HTTPX2 facades and FFI/Node
defaults are unchanged. This is experimental native H3 support, not a
facade-H3 support decision or a formal post-quantum compliance claim. The
0.5.0 release has since been published from a docs-only descendant under
signed tag `v0.5.0`; see
`plans/closure/release-verification/012-0-5-0-publication.md`.
