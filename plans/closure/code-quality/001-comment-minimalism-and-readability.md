# Code Quality Milestone 001 — Closure Status

Status: closed

Closed after implementation and exact-SHA Stage C requalification on the
implementation commit `fbdea3a8dbea63cd8a39d77fae6db40ee1f2e54f` (2026-12-26).

Source implementation plan:

- `plans/implementation/code-quality/001-comment-minimalism-and-readability.md`

Source subsystem roadmap:

- `plans/subsystems/code-quality-roadmap.md#milestones`

Repository baseline reviewed: `01ee6e4add90a956e2b442476984784a043fd9a7`

Implementation commits:

- `fbdea3a8dbea63cd8a39d77fae6db40ee1f2e54f` — Reduce comment noise and
  extract private readability helpers.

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

Milestone disposition is `closed`: implementation, Tier 1, and the fresh
exact-SHA Stage C requalification on the implementation commit are complete
(§4, §7, §10).

On the frozen implementation commit, Tier 1 (`./scripts/check.sh`) exits 0:
78 Rust test binaries / 1,821 passed / 0 failed / 0 ignored, 584 Python
behavior tests passed (1 policy skip), 134 HTTPX compatibility smoke tests
passed, guard self-test 22 cases with 424 files scanned, lint-suppression
self-test 33 cases, clippy all-features `-D warnings` clean, and formatting
clean. `./scripts/check.sh extended` exits 0 with the one policy-defined Node
JS surface skip: both full compat profiles passed (2082 passed / 1 approved
skip each), the API manifest comparisons are clean under CPython 3.14, the
Rust public-API oracle passed all 8 profiles plus semver, and the feature
matrix, feature-gated tests, MSRV 1.89.0, documentation checks, FFI tests,
resource monitor, lifecycle tests, soak tests, downstream portfolio
(`overall_pass: true`), lossless-merge tests, and microbenchmarks passed.
`./scripts/check.sh package` and `./scripts/check_security.sh` also exited 0
on the same frozen SHA (§4, §10).

## 2. Requirement-to-evidence matrix

Requirements are the acceptance criteria in §13 of the implementation plan.

| Requirement | Evidence | Result | Notes |
|---|---|---|---|
| Comment guard reports zero violations and its self-test passes in Tier 1 | `python3 scripts/check_comment_style.py` → `OK: comment-style guard passed (424 files scanned)`; `--self-test` → `passed (22 cases)`; both invoked by `run_tier1` in `scripts/check.sh` | Met | Final guard rules also flag `Per plan`, `The plan…`, `(plan: …)`, `plan §`, and `plan workstream` phrasing, and cover TypeScript; self-test covers the new forms |
| House-style skill and guard references are wired into contributor/agent docs | `.skills/code-style.md` authored; `CONTRIBUTING.md`, `AGENTS.md`, `.skills/rust-development.md`, `.skills/python-bindings.md` link the skill and guard | Met | House rules cover comment ceilings, planning-artifact removal, no banners/append-only history, and lint-suppression reasons |
| All comment-reduction partitions are completed | Scan roots `crates/`, `fuzz/`, `scripts/`, `qualification/`, `compat/`, `examples/`: 424 files, guard 0 violations; before/after counts in §1 | Met | Planning-document links, track/phase/item labels, plan-section markers (`§10.x`), and historical narration removed; FFI `// SAFETY:` comments and public docs retained; TOML profile/ledger data keeps schema fields and historical rationale (guard scope is source suffixes) |
| Work packages WP1–WP14 are implemented with no public API changes | WP1–WP14 listed in §3; public API contract fixtures pass in all 8 profiles in Tier 1; no generated API manifests were edited | Met | Hand-written poll loops, exhaustive `RequestParts` destructuring, and `select_route`/`decide_h3_use` predicates preserved |
| `cargo fmt`, clippy, workspace tests, and Tier 1 pass with no regressions | `cargo fmt --all -- --check` exit 0; `cargo clippy --workspace --all-targets --all-features -- -D warnings` exit 0; `./scripts/check.sh`, `./scripts/check.sh extended`, `./scripts/check.sh package`, and `./scripts/check_security.sh` all exit 0 on the frozen implementation commit (logs `target/qual-*.log`) | Met | Tier 2 extended includes the downstream artifact gate, soak, and microbenchmarks; the only skip is the policy-defined Node JS surface (§4, §10) |
| Exact-SHA Stage C requalification after commit | Frozen commit `fbdea3a8dbea63cd8a39d77fae6db40ee1f2e54f` passed Tier 1, Tier 2 extended, Tier 3, and the live security preflight (logs `target/qual-tier1.log`, `target/qual-extended.log`, `target/qual-tier3.log`, `target/qual-security.log`) | Met | Renewal recorded in the canonical ledger, both compatibility profiles, and canonical compatibility pages |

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
- API manifest comparison under CPython 3.12: both profiles exited 1 (log
  `target/api-manifest-compare.log`) with residual `codes` differences:
  `httpx/0.28.1` parameter-name/kind differences and `httpx2/2.12.0` two
  stale allowed entries (`H2X-CODES-001`, `H2X-CODES-002`). Both
  `_status_codes.py` implementations, the generator, both checked-in
  manifests, and the allowed-differences ledgers are untouched by this pass;
  modified compat facade files differ only in docstrings/comments
  (AST-checked), and the comparator changed only in docstrings. Re-run under
  the CPython 3.14.11 qualification environment, both comparisons are clean
  with zero unexplained and zero stale differences (see the exact-SHA results
  below); `codes` is an enum-introspection difference of the older
  interpreter.
- Not run: `scripts/performance_benchmark.py` (non-CI timing harness) and
  any GitHub CI job; the exact-SHA requalification ran locally on the frozen
  commit. Before the commit, the downstream artifact gate, soak,
  microbenchmarks, and exact-SHA requalification were still outstanding; all
  ran and passed in the exact-SHA run below.

### Exact-SHA Stage C requalification on `fbdea3a8dbea63cd8a39d77fae6db40ee1f2e54f` (2026-12-26)

Environment: CPython 3.14.11 (`.venv-py314`), Linux x86_64; frozen commit in a
clean worktree. Commands run after
`maturin develop -m crates/eggfetch-python/Cargo.toml` and
`python scripts/build_downstream_artifact.py`:

```bash
./scripts/check.sh              # log target/qual-tier1.log
./scripts/check.sh extended     # log target/qual-extended.log
./scripts/check.sh package      # log target/qual-tier3.log
./scripts/check_security.sh     # log target/qual-security.log
```

- Tier 1: exit 0. 78 Rust test binaries / 1,821 passed / 0 failed / 0
  ignored; 584 Python behavior tests passed (1 skipped); 134 compatibility
  smoke tests passed; guard 22-case self-test and 424-file scan clean;
  lint-suppression 33-case self-test clean; clippy and formatting clean.
- Tier 2 extended: exit 0 with one policy-defined optional skip (Node JS
  surface; `eggfetch.node` artifact not built). Full compatibility profiles:
  `httpx/0.28.1` 2,082 passed / 1 approved `google-genai` skip (293.44s);
  `httpx2/2.12.0` 2,082 passed / 1 approved skip (283.55s). API manifest
  comparisons clean under CPython 3.14: `httpx/0.28.1` 74 symbols with 69
  allowed matches, `httpx2/2.12.0` 76 symbols with 83 allowed matches, zero
  unexplained and zero stale. Rust public-API oracle passed all 8 profiles;
  semver 223 pass / 30 skip with no update required. Feature matrix,
  feature-gated tests, MSRV 1.89.0, documentation (125 Python blocks across
  62 Markdown files, links OK), FFI, resource monitor (`passed: true`, peak
  44.41 MB against a 100 MB threshold), lifecycle (49 passed), soak (11
  passed), downstream portfolio (`overall_pass: true`, 4/4 packages),
  lossless-merge (12 passed), and microbenchmarks all passed.
- Tier 3: exit 0. Crate packaging checks, CPython 3.14 release wheel build
  (`eggfetch-0.4.1-cp314-cp314-manylinux_2_38_x86_64.whl`), wheel smoke,
  package content validation, and installed-wheel typing smoke passed.
- Live security preflight: exit 0 at 2026-12-26T05:54:33Z. `cargo-deny`
  advisories/bans/licenses/sources ok; `cargo-audit` scanned 277 crate
  dependencies with no vulnerability and one allowed yanked warning
  (`pin-project-lite` 0.2.17).
- Qualification ran locally on the frozen commit; no GitHub CI run or
  publication was performed.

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
  workloads under threshold (§4); the microbenchmark suite ran in the
  exact-SHA Tier 2 qualification, but no before/after timing comparison was
  made (see §10).
- **Structure:** hand-written poll loops, exhaustive `RequestParts`
  destructuring, and route/H3 precedence predicates were not rewritten.
- **Exact-SHA qualification:** the frozen implementation commit passed Tier
  1, Tier 2 extended, Tier 3, and the live security preflight; the Stage C
  renewal is recorded in the canonical ledger, profiles, and compatibility
  pages.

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
changed in this pass, invalidating the prior Stage C binding. The
implementation commit was frozen and requalified on 2026-12-26 per
`.skills/verification-qualification.md`; the renewal is recorded in
`plans/httpx-parity-correction-status.md`, both `compat/*/profile.toml` files,
`docs/residual-differences.md`, `docs/reference/compatibility.md`, and
`docs/reference/compatibility-stage-decision.md`.

## 8. Security review

No `unsafe` added; `unsafe_code = "forbid"` policy unchanged. All seven
existing FFI/Node `// SAFETY:` comments were preserved; three wrapped
three-line blocks were condensed to the two-line house rule.
Credential redaction, TLS trust rules, proxy precedence, and error
classification were not modified; the lint-suppression policy guard passes.
The live security preflight passed on the frozen commit on 2026-12-26:
`cargo-deny` advisories/bans/licenses/sources ok, and `cargo-audit` scanned
277 crate dependencies with no vulnerability (one allowed yanked warning for
`pin-project-lite` 0.2.17).

## 9. Documentation and operations

Added `.skills/code-style.md` and updated `CONTRIBUTING.md`, `AGENTS.md`,
`.skills/rust-development.md`, `.skills/python-bindings.md`, the
implementation plan, `plans/subsystems/code-quality-roadmap.md`, and
`plans/registry.md`. Tier 1 runs the guard and its self-test. No CI workflow
or release automation was added. After requalification, the canonical Stage C
renewal records were updated and the milestone was marked closed in this
record, the implementation plan, the roadmap, `plans/registry.md`, and
`plans/README.md`.

## 10. Unresolved findings

| Severity | Finding | Impact | Required action |
|---|---|---|---|
| Informational | Qualification ran locally on Linux x86_64 CPython 3.14.11 | No GitHub CI job or publication was part of this renewal; the binding is recorded with local evidence logs (`target/qual-*.log`) | None required for closure; run through CI before publication if a CI-backed record is wanted |
| Informational | Node JS surface test skipped | The `crates/eggfetch-node/eggfetch.node` artifact is absent; policy-defined Tier 1 skip | Run after `npm run build` in `crates/eggfetch-node` |
| Informational | No before/after timing comparison | The exact-SHA Tier 2 extended run executed the microbenchmark suite successfully; the performance claim still rests on no-allocation helper extraction, regression suites, and the passing resource monitor | Run `scripts/performance_benchmark.py` or a compared benchmark if a timing delta is in question |
| Informational | Profile-isolated lean/native builds emit profile-specific dead-code warnings under `-D warnings` | Tier 1/2 isolate those profiles with bare `RUSTFLAGS=` by policy, while `--all-features` compiles warning-free | None required |
| Informational | TOML profile/ledger files keep planning-era schema fields and rationale text | `compat/*/allowed-differences.toml` requires `review-milestone`; `resolved-differences.toml` records historical resolution rationale. These are data, not code comments, and outside guard scope | None required; scope documented in `.skills/code-style.md` |

## 11. Roadmap disposition

M001 is closed. The Code Quality and Style subsystem roadmap records M001 as
closed; its exact-SHA Stage C requalification passed on the implementation
commit on 2026-12-26. Future comment/style regressions are gated by
`.skills/code-style.md` and Tier 1 `scripts/check_comment_style.py`.

## 12. Registry updates

`plans/registry.md`: moved
`plans/implementation/code-quality/001-comment-minimalism-and-readability.md`
to recently closed (status `closed`), marked the Code Quality and Style
subsystem roadmap `closed`, and updated the current Stage C renewal date in
the operational blockers.
`plans/subsystems/code-quality-roadmap.md`: M001 marked `closed` with this
record linked. `plans/README.md` current-status note updated to record the
closed milestone and the 2026-12-26 Stage C renewal.
