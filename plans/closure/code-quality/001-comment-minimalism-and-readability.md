# Code Quality Milestone 001 — Closure Status

Status: conditionally closed

Condition: implementation and Tier 1 are complete; a fresh exact-SHA Stage C
requalification after commit remains outstanding (no commit was requested).

Source implementation plan:

- `plans/implementation/code-quality/001-comment-minimalism-and-readability.md`

Source subsystem roadmap:

- `plans/subsystems/code-quality-roadmap.md#milestones`

Repository baseline reviewed: `01ee6e4add90a956e2b442476984784a043fd9a7`

Implementation commits:

- None — the pass is present as uncommitted working-tree changes on the
  baseline above; no commit was requested.

## 1. Executive finding

Milestone 001 is implemented and verified. The repository now enforces a
minimal comment house style through `.skills/code-style.md` and
`scripts/check_comment_style.py`, wired into Tier 1. The codebase comment
corpus was reduced across every scanned partition, and all fourteen work
packages (WP1–WP14) landed as private helper extraction with no public API,
behavior, or hot-path allocation changes.

The table below is an apples-to-apples line-prefix scan over the same scan
roots for both trees (`crates/`, `fuzz/`, `scripts/`, `qualification/`,
`compat/`, `examples/`; `.rs/.py/.js/.ts/.sh`; shebang lines excluded); the
plan §3 baseline came from a broader marker count. The guard-violation row was
re-verified against a HEAD snapshot using the current guard.

| Corpus | Baseline (HEAD) | After | Change |
|---|---:|---:|---:|
| Rust plain `//` lines | 3,552 | 1,350 | -62% |
| Rust `///` doc lines | 8,261 | 4,531 | -45% |
| Rust `//!` module doc lines | 1,687 | 471 | -72% |
| Python/shell/JS/TS `#`/`//` comment lines | 2,260 | 1,230 | -46% |
| Total measured comment lines | 15,760 | 7,582 | -52% |
| Guard violations (final guard rules) | 1,461 in 423 files | 0 in 424 files | fixed |

Milestone disposition is `conditionally closed`: implementation and Tier 1
are complete, while a fresh exact-SHA Stage C requalification remains
outstanding after commit (§7, §10).

Tier 1 (`./scripts/check.sh`) exits 0 on the final tree: 78 Rust test
binaries / 1,821 passed / 0 failed / 0 ignored, 584 Python behavior tests
passed (1 policy skip), 134 HTTPX compatibility smoke tests passed, guard
self-test 22 cases, lint-suppression self-test 33 cases, clippy all-features
`-D warnings` clean, and formatting clean. Additional Tier 2-scoped checks
were run: both full compat profiles, the Rust public-API oracle across 8
profiles plus semver, MSRV 1.89.0, feature-matrix compiles, the resource
monitor, and documentation checks passed; the API manifest comparison
reported residual `codes` differences, and the downstream artifact gate and
benchmarks were not run (§4, §10).

## 2. Requirement-to-evidence matrix

Requirements are the acceptance criteria in §13 of the implementation plan.

| Requirement | Evidence | Result | Notes |
|---|---|---|---|
| Comment guard reports zero violations and its self-test passes in Tier 1 | `python3 scripts/check_comment_style.py` → `OK: comment-style guard passed (424 files scanned)`; `--self-test` → `passed (22 cases)`; both invoked by `run_tier1` in `scripts/check.sh` | Met | Final guard rules also flag `Per plan`, `The plan…`, `(plan: …)`, `plan §`, and `plan workstream` phrasing, and cover TypeScript; self-test covers the new forms |
| House-style skill and guard references are wired into contributor/agent docs | `.skills/code-style.md` authored; `CONTRIBUTING.md`, `AGENTS.md`, `.skills/rust-development.md`, `.skills/python-bindings.md` link the skill and guard | Met | House rules cover comment ceilings, planning-artifact removal, no banners/append-only history, and lint-suppression reasons |
| All comment-reduction partitions are completed | Scan roots `crates/`, `fuzz/`, `scripts/`, `qualification/`, `compat/`, `examples/`: 424 files, guard 0 violations; before/after counts in §1 | Met | Planning-document links, track/phase/item labels, plan-section markers (`§10.x`), and historical narration removed; FFI `// SAFETY:` comments and public docs retained; TOML profile/ledger data keeps schema fields and historical rationale (guard scope is source suffixes) |
| Work packages WP1–WP14 are implemented with no public API changes | WP1–WP14 listed in §3; public API contract fixtures pass in all 8 profiles in Tier 1; no generated API manifests were edited | Met | Hand-written poll loops, exhaustive `RequestParts` destructuring, and `select_route`/`decide_h3_use` predicates preserved |
| `cargo fmt`, clippy, workspace tests, and Tier 1 pass with no regressions | `cargo fmt --all -- --check` exit 0; `cargo clippy --workspace --all-targets --all-features -- -D warnings` exit 0; `./scripts/check.sh` exit 0; log `target/tier1-final3.log`; both full compat profiles, Rust public-API oracle, MSRV 1.89.0, feature matrix, resource monitor, and docs checks also passed (§4) | Met | Downstream artifact gate and `cargo bench` not run; closure is conditional on exact-SHA requalification (§10) |

## 3. Production implementation evidence

- **WP1 — Skill and guard.** Added `.skills/code-style.md` and
  `scripts/check_comment_style.py` (Rust/Python/JavaScript/TypeScript/shell
  comment and docstring scanner with block ceilings, width limit, banner
  detection, and planning-artifact detection), a 22-case self-test, and Tier 1
  wiring. Against the baseline tree the final guard reports 1,461 violations.
- **WP2 — Comment reduction.** Every partition was edited with judgment-based
  condensation rather than truncation: core/CLI/FFI/Node/bench/http-connect,
  scripts, compat sources and facades, Python bindings, and tests.
- **WP3 — Pool/deadline helper.** `acquire_pool_guard` and
  `remaining_total_or_timeout` in `pipeline/prepare.rs`, shared with
  `pipeline/mod.rs`.
- **WP4 — Body deadline gate.** Shared deadline gate for `body.rs` and
  `stream/body_timeout.rs`, preserving poll order and total-wins-ties.
- **WP5 — `ClientBuilder::build`.** Decomposed into pool-config, TLS
  connector, and hyper-client construction helpers.
- **WP6 — Prepared request flow.** `PreparedRequest` passed by value through
  internal route dispatchers; native raw-send helper extracted.
- **WP7 — Compression helpers.** `check_layer_ratio` and decoder-stream
  helpers in `compression.rs`.
- **WP8 — Cache/policy helpers.** `BoundedClientCache::get_or_insert_with`
  and shared `HyperClientPolicy` builder in `transport/hyper_client.rs`.
- **WP9 — Custom dialer state.** `CustomDialingState` constructor in
  `pipeline/custom_dialing.rs`.
- **WP10 — TLS materialization.** Single-pass version selection and
  client-config helper in `tls.rs`, preserving error dispositions.
- **WP11 — HTTP/3 helpers.** `h3_cache_evict_if_current` and
  `send_h3_body` in `transport/http3.rs`.
- **WP12 — Origin strings.** `format_origin` / `url_origin_string` in
  `http_origin.rs`; `Display` delegates to `origin_string`.
- **WP13 — Line stream errors.** `line_too_long` / `finish_line` in
  `response.rs`.
- **WP14 — CLI decomposition.** `crates/eggfetch-cli/src/main.rs` `run`
  split into completion, client-config, request-build, execute, and output
  helpers; its `too_many_lines` allow was removed.

## 4. Verification executed

### Commands run

```bash
python3 scripts/check_comment_style.py --self-test
python3 scripts/check_comment_style.py
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
./scripts/check.sh
RUSTFLAGS='-D warnings' cargo test -p eggfetch-node --all-features --no-run
RUSTFLAGS= cargo test -p eggfetch-core --test lean_policy_tests \
  --no-default-features --features standard-http1,tls-rustls -- --test-threads=1
RUSTFLAGS= cargo test -p eggfetch-core --test lean_route_tests \
  --no-default-features --features standard-http1,tls-rustls -- --test-threads=1
for profile in httpx/0.28.1 httpx2/2.12.0; do
  EGGFETCH_COMPAT_PROFILE="$profile" EGGFETCH_COMPAT_REQUIRED=1 \
    python -m pytest crates/eggfetch-python/tests/compat/ -q --strict-markers
done
RUSTUP_TOOLCHAIN=nightly-2026-05-07 CARGO_PUBLIC_API=cargo-public-api \
  CARGO_SEMVER_CHECKS=cargo-semver-checks python scripts/check_rust_public_api.py
RUSTFLAGS= rustup run 1.89.0 cargo check --locked -p eggfetch-core --no-default-features
RUSTFLAGS= rustup run 1.89.0 cargo check --locked -p eggfetch-core --no-default-features --features http1
RUSTFLAGS= rustup run 1.89.0 cargo check --locked -p eggfetch-core --no-default-features --features http1,tls-rustls
rustup run 1.89.0 cargo check --locked -p eggfetch-core --all-features
rustup run 1.89.0 cargo check --locked --workspace --all-targets --all-features
RUSTFLAGS= cargo check -p eggfetch-core --no-default-features
for features in "http1" "native-http1" "standard-http1" "standard-http2" "native-http2" "http1,tls-rustls" "standard-http1,tls-rustls"; do
  RUSTFLAGS= cargo check -p eggfetch-core --no-default-features --features "$features"
done
cargo check -p eggfetch-core --all-features
RUSTFLAGS='-D warnings' cargo check -p eggfetch-core --all-features
cargo build --release -p eggfetch-bench --bin resource_monitor && ./target/release/resource_monitor
cargo doc --workspace --all-features --no-deps
cargo test --doc -p eggfetch-core --all-features
python scripts/check_doc_examples.py
python scripts/check_doc_links.py
tmp_dir="$(mktemp -d)"
python scripts/generate_httpx_api_manifest.py --package eggfetch.compat.httpx \
  --output "$tmp_dir/eggfetch-manifest.json"
python scripts/compare_httpx_api_manifest.py \
  --reference compat/httpx/0.28.1/reference-api.json \
  --candidate "$tmp_dir/eggfetch-manifest.json" \
  --allowed compat/httpx/0.28.1/allowed-differences.toml
python scripts/generate_httpx_api_manifest.py --package eggfetch.compat.httpx2 \
  --output "$tmp_dir/eggfetch-httpx2-manifest.json"
python scripts/compare_httpx_api_manifest.py \
  --reference compat/httpx2/2.12.0/reference-api.json \
  --candidate "$tmp_dir/eggfetch-httpx2-manifest.json" \
  --allowed compat/httpx2/2.12.0/allowed-differences.toml
```

### Results (pass/fail/skip with reason; counts without concealment)

- Comment guard: 22-case self-test passed; tree scan passed (424 files).
- Lint-suppression guard: 33-case self-test passed; tree scan passed.
- `cargo fmt --all -- --check`: exit 0.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`:
  exit 0.
- `./scripts/check.sh` (Tier 1): exit 0. Captured log
  `target/tier1-final3.log`. Summed Rust results across all 78 test binaries
  (workspace all-features, 8-profile public contract fixtures, lean suites,
  node): 1,821 passed, 0 failed, 0 ignored. Python behavior tests: 584 passed,
  1 skipped. HTTPX compatibility smoke kernel: 134 passed. Python typing
  surface: 66 runtime exports, 32 exception bases, 24 reviewed member
  contracts. Node binding Rust surface compiled and tested; Node JS surface
  skipped because `crates/eggfetch-node/eggfetch.node` is not built in this
  environment (policy-defined skip).
- Node all-features warning check (`RUSTFLAGS='-D warnings'`): exit 0.
  Refactor-introduced profile warnings (`remaining_total` in
  `pipeline/mod.rs`, `url_origin_string` in `http_origin.rs`) and the
  `http1`-without-TLS compile break in `client.rs`/`client/connectors.rs`
  were fixed with cfg gating; feature-profile compiles pass.
- Lean profile tests: `lean_policy_tests` 6 passed, `lean_route_tests`
  10 passed.
- Full HTTPX compatibility profiles: `httpx/0.28.1` 2,082 passed, 1 skipped;
  `httpx2/2.12.0` 2,082 passed, 1 skipped; the single skip per profile is the
  approved `google-genai` environment skip (log `target/tier2-compat.log`).
  Both profiles ran before the final comment-only and private `_LICENSE`
  edits; `test_httpx2_websocket.py` re-ran on the final tree (10 passed, log
  `target/websocket-postedit.log`).
- Rust public-API oracle: passed across 8 profiles; semver check 223 pass,
  30 skip (log `target/rust-api-oracle.log`); oracle self-test passed.
- MSRV 1.89.0: all five `cargo check --locked` invocations passed (bare
  `RUSTFLAGS=` profiles `--no-default-features`, `http1`, `http1,tls-rustls`;
  all-features; workspace all-targets all-features; log `target/msrv.log`).
- Feature matrix: nine profiles compiled under bare `RUSTFLAGS=`
  (`--no-default-features`, `http1`, `native-http1`, `standard-http1`,
  `standard-http2`, `native-http2`, `http1,tls-rustls`,
  `standard-http1,tls-rustls`, `--all-features`; log
  `target/feature-matrix.log`). Isolated profiles keep pre-existing
  profile-specific dead-code warnings (Tier 1 policy); `--all-features`
  compiles clean under `-D warnings`.
- Resource monitor: release build and run exit 0, `passed: true`, peak RSS
  42.02 MB against a 100 MB threshold (log `target/resource-monitor.log`).
- Documentation: `cargo doc --workspace --all-features --no-deps` passed;
  `cargo test --doc -p eggfetch-core --all-features` ran 0 tests ok;
  `check_doc_examples.py` passed (125 Python blocks across 62 Markdown
  files); `check_doc_links.py` passed (log `target/docs-checks.log`).
- API manifest comparison: both profiles exit 1 (log
  `target/api-manifest-compare.log`). `httpx/0.28.1`: 2 unexplained
  differences on `codes` (`parameter-name` `kwargs` vs `kwds`;
  `parameter-kind` `POSITIONAL_ONLY` vs `POSITIONAL_OR_KEYWORD`).
  `httpx2/2.12.0`: 2 stale allowed entries (`H2X-CODES-001`,
  `H2X-CODES-002`). Both `_status_codes.py` implementations, the generator,
  both checked-in manifests, and the allowed-differences ledgers are untouched
  by this pass; modified compat facade files differ only in
  docstrings/comments (AST-checked), and the comparator changed only in
  docstrings. The differences therefore predate this pass; recorded as a
  residual in §10.
- Not run: Tier 2 downstream artifact gate
  (`target/downstream-qualification/artifact-manifest.json` is absent, so the
  gate fails closed), `cargo bench` / `scripts/performance_benchmark.py`,
  soak, and fresh exact-SHA Stage C requalification (requires a commit). Tier
  1 is the plan's required verification gate.

## 5. Invariant review

- **Public API:** unchanged; contract fixtures compile and run across all 8
  profiles; no manifests regenerated or hand-edited. Modified Python files are
  AST-equivalent to HEAD ignoring docstrings for 102 of 104 files; the two
  exceptions are `test_shutdown.py` (docstrings inside embedded test-script
  strings) and `httpx2/websockets/__init__.py`, which moved its MIT notice
  from the shortened module docstring into a private `_LICENSE` constant.
- **Behavior:** helper extraction preserves order, error classification,
  timeout tie-breaking, redirect/retry reconstruction, TLS/proxy identity,
  cache keys, and decoding; all suites above pass.
- **Performance/resources:** no new hot-path allocation, copy, or indirection;
  refactors move existing logic into private helpers. `remaining_total` is a
  `Copy` field scoped into the proxy arm. The resource monitor passed all
  workloads under threshold (§4); no timing benchmark was run (see §10).
- **Structure:** hand-written poll loops, exhaustive `RequestParts`
  destructuring, and route/H3 precedence predicates were not rewritten.

## 6. Failure, timeout, pool, and recovery review

WP3/WP4 preserve exact deadline selection (total wins ties), poll ordering,
cancellation behavior, and `PoolGuard` lifecycle through EOF/trailers. The
workspace suites cover timeout, deadline, cancellation, pool, proxy, and body
recovery paths and pass. No timeout or pool semantics changed.

## 7. Compatibility and feature-profile review (incl. exact-SHA binding)

No feature-graph or compatibility-manifest change. The feature-isolated lean
and native profiles compile and their lean suites pass under bare
`RUSTFLAGS=` as Tier 1 requires. Extracted helpers in `client.rs` gate TLS
arguments with `#[cfg(feature = "tls-rustls")]` so `http1` without TLS
compiles, and `url_origin_string` is gated on `proxy`; the nine-profile
feature-matrix compile passed under bare `RUSTFLAGS=` and `--all-features`
compiles clean under `-D warnings`. Lean test targets retain the Tier 1
policy of bare `RUSTFLAGS=`.

Executable inputs (Rust sources, Python tests/scripts, validation scripts)
changed in this pass, so the live Stage C exact-SHA binding is invalidated on
commit and requires fresh requalification per
`.skills/verification-qualification.md`. That requalification is the condition
on the milestone's `conditionally closed` status (see §10).

## 8. Security review

No `unsafe` added; `unsafe_code = "forbid"` policy unchanged. All seven
existing FFI/Node `// SAFETY:` comments were preserved; three wrapped
three-line blocks were condensed to the two-line house rule.
Credential redaction, TLS trust rules, proxy precedence, and error
classification were not modified; the lint-suppression policy guard passes.

## 9. Documentation and operations

Added `.skills/code-style.md` and updated `CONTRIBUTING.md`, `AGENTS.md`,
`.skills/rust-development.md`, `.skills/python-bindings.md`, the
implementation plan, `plans/subsystems/code-quality-roadmap.md`, and
`plans/registry.md`. Tier 1 runs the guard and its self-test. No CI workflow
or release automation was added.

## 10. Unresolved findings

| Severity | Finding | Impact | Required action |
|---|---|---|---|
| Medium (process) | Executable inputs changed, invalidating the live Stage C exact-SHA binding; the work is uncommitted | A fresh exact-SHA Stage C qualification is required after commit, so the milestone stays `conditionally closed` | Commit the pass, freeze, run requalification, update `plans/httpx-parity-correction-status.md` and `compat/*/profile.toml`, then move the milestone to `closed` |
| Medium | API manifest comparison reports residual differences on both profiles | `httpx/0.28.1`: unexplained `codes` parameter-name/kind differences; `httpx2/2.12.0`: stale `H2X-CODES-001`/`H2X-CODES-002`. `codes` is defined in untouched `_status_codes.py` (`httpx`: `codes = _StatusCodeGroup`; `httpx2`: `class codes(IntEnum, ...)`), the generator, manifests, and ledgers are untouched, and compat facade diffs are docstring/comment-only, so the differences predate this pass; Tier 2 is not green | Reconcile or regenerate the manifests via `scripts/generate_httpx_api_manifest.py` and `scripts/compare_httpx_api_manifest.py`; do not hand-edit |
| Low | Tier 2 extended is only partially verified | Full compat profiles, Rust public-API oracle, MSRV, feature matrix, resource monitor, and docs passed (§4); the downstream artifact gate fails closed without `target/downstream-qualification/artifact-manifest.json`, and `cargo bench`, soak, benchmarking, and the full platform matrix were not run | Produce the downstream artifact manifest and run `./scripts/check.sh extended` once prerequisites are in place before release |
| Informational | Node JS surface test skipped | The `crates/eggfetch-node/eggfetch.node` artifact is absent; policy-defined Tier 1 skip | Run after `npm run build` in `crates/eggfetch-node` |
| Informational | No timing benchmark measurement | Performance claim rests on no-allocation helper extraction, regression suites, and the passing resource monitor, not a timing benchmark | Run `scripts/performance_benchmark.py` / Tier 2 benchmarks if a timing delta is in question |
| Informational | Profile-isolated lean/native builds emit profile-specific dead-code warnings under `-D warnings` | Existing Tier 1 policy builds them with bare `RUSTFLAGS=`; the nine-profile matrix compiled and `--all-features` is warning-free | None required |
| Informational | TOML profile/ledger files keep planning-era schema fields and rationale text | `compat/*/allowed-differences.toml` requires `review-milestone`; `resolved-differences.toml` records historical resolution rationale. These are data, not code comments, and outside guard scope | None required; scope documented in `.skills/code-style.md` |

## 11. Roadmap disposition

M001 is conditionally closed. The Code Quality and Style subsystem roadmap
records M001 as conditionally closed with the exact-SHA Stage C
requalification after commit as the remaining condition; future comment/style
regressions are gated by `.skills/code-style.md` and Tier 1
`scripts/check_comment_style.py`.

## 12. Registry updates

`plans/registry.md`: moved
`plans/implementation/code-quality/001-comment-minimalism-and-readability.md`
to conditionally closed with the exact-SHA Stage C requalification condition,
and marked the Code Quality and Style subsystem roadmap conditionally closed.
`plans/subsystems/code-quality-roadmap.md`: M001 marked conditionally closed
with this record linked. `plans/README.md` current-status note updated to list
the conditional closure.
