# Code Quality Milestone 001 — Comment Minimalism and Readability Pass

Status: conditionally closed — fresh exact-SHA Stage C requalification pending after commit (see closure record §10)

Repository baseline: `01ee6e4add90a956e2b442476984784a043fd9a7`

Closure record:
`plans/closure/code-quality/001-comment-minimalism-and-readability.md`

Source roadmap:

- `plans/subsystems/code-quality-roadmap.md#milestones`

Long-term requirements:

- `plans/000-long-term-specification.md#4-architectural-principles`
- `plans/000-long-term-specification.md#8-system-invariants`

Applicable ADRs:

- `plans/adrs/ADR-0001-single-engine-thin-adapters.md`

Primary class: polish

## 1. Objective

Move the repository to a minimal, current comment house style, enforce it for
future agents, and land a bounded set of readability refactors identified by
the core code-quality audit without changing behavior, public API, or
performance/resource characteristics.

## 2. Why this milestone is ready

The tree was clean at baseline for `cargo fmt`, lint-suppression checks, and
the existing comment guard self-test. A read-only verifier audit of
`crates/eggfetch-core/src` produced verified line-level refactor findings. The
comment guard and skill are independent of the refactors.

## 3. Current implementation evidence

- Baseline corpus: 13,457 `//`, 8,261 `///`, 1,650 `//!` Rust comment lines,
  plus ~2,300 Python/shell comment lines across 423 scanned files.
- New guard baseline: 1,440 violations (banners, long comment blocks, long
  Python docstrings, planning-document/artifact references, long Rust comment
  lines).
- Core audit findings: duplicate pool-acquire/deadline logic; duplicate body
  timeout state machine; 331-line `ClientBuilder::build`; route-dispatch
  positional parameter explosion; compression ratio/decoder boilerplate;
  route-cache get-or-insert boilerplate; duplicated custom-dialing state
  construction; scattered TLS config materialization and repeated version
  arms; H3 eviction duplication; repeated origin-string formatting;
  repeated line-stream error construction. CLI `run` is 591 lines behind a
  `too_many_lines` allow.

## 4. Invariants that must not regress

- No public API changes (Rust, Python, CLI, FFI, Node).
- No behavior changes: timeout tie-breaking, pool lifecycle, retry/redirect
  reconstruction, proxy/TLS identity, cache keys, decoding, and error
  classification stay exact.
- Performance and memory/resource behavior are primary; no hot-path
  allocations, copies, or extra indirection.
- Public docs remain present and short; lint-suppression policy and existing
  guard contracts remain intact.
- No planning references or planning artifacts in code comments.

## 5. Scope

### In scope

- `.skills/code-style.md`, comment guard script, Tier 1 wiring, and skill/agent
  guidance.
- Code comment/docstring reduction across `crates/`, `fuzz/`, `scripts/`,
  `qualification/`, `compat/`, and `examples/`.
- The bounded core/CLI refactors in section 7.

### Explicitly out of scope

- New features, public API additions, dependency changes, CI matrix changes.
- Rewriting hand-written poll loops into combinator chains or replacing
  exhaustive `RequestParts` destructuring.
- Rewriting canonical long-term planning documents.

## 6. Required production changes

- Add `.skills/code-style.md` and `scripts/check_comment_style.py` with
  `--self-test`; wire both into `scripts/check.sh` Tier 1.
- Update `CONTRIBUTING.md`, `AGENTS.md`, and task skills to point at the house
  style and guard.
- Reduce comments across the entire codebase to the guard limits and human
  rules (no planning references, banners, stale history, append-only comments,
  or line-by-line narration).
- Implement the core/CLI readability refactors below.

## 7. Ordered work packages

All work packages below are complete.

1. WP1 — House-style skill and guard (complete): skill, guard, self-test,
   Tier 1 wiring, doc references.
2. WP2 — Codebase comment reduction (parallel workers, disjoint paths):
   remove/condense comments to minimal docs and short why/invariant notes.
3. WP3 — Pool acquire/deadline helper shared by `pipeline/prepare.rs` and
   `pipeline/mod.rs` (audit finding 1).
4. WP4 — Shared body deadline gate for `body.rs` and
   `stream/body_timeout.rs` (audit finding 2), preserving poll order and
   tie-breaking.
5. WP5 — Decompose `ClientBuilder::build` into pool-config, TLS-connector,
   and hyper-client construction helpers (audit finding 3).
6. WP6 — Pass `PreparedRequest` by value through internal route dispatchers and
   extract the native raw-send helper (audit finding 4).
7. WP7 — Compression ratio guard and decoder-stream helpers (audit finding 5).
8. WP8 — Route-cache get-or-insert helper and shared `HyperClientPolicy`
   builder (audit finding 6).
9. WP9 — `CustomDialingState` constructor (audit finding 7).
10. WP10 — TLS client-config helper and single-pass version selection
    (audit finding 8/12), preserving error dispositions.
11. WP11 — H3 eviction free function and named body-send helper (audit
    finding 9).
12. WP12 — Shared origin-string helper and `Display` delegation (audit
    finding 10).
13. WP13 — `LineStream` error/finish helpers (audit finding 11).
14. WP14 — Decompose CLI `run` into completion, client-config, request-build,
    execute, and output helpers; remove its `too_many_lines` allow.

## 8. Failure, cancellation, timeout, and pool semantics

Extraction MUST preserve exact timeout/deadline selection (total wins ties),
poll ordering, cancellation behavior, pool guard lifecycle through EOF and
trailers, and error precedence. No helper may widen an error into an early
return or delay a ready item.

## 9. Compatibility and migration (incl. feature-profile effects)

No public API or feature-graph changes. New helpers stay private or
`pub(crate)`. Lean and native profile compiles must stay warning-free under
CI flags; `RUSTFLAGS=` profile tests must remain green.

## 10. Required tests

Existing unit/integration/API-contract/profile suites are the regression
barrier; run them in full after refactors. Guard self-test covers the new
comment rules. No new test scaffolding files.

## 11. Required verification commands

```bash
python3 scripts/check_comment_style.py --self-test
python3 scripts/check_comment_style.py
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --exclude eggfetch-python --all-features -- --test-threads=1
./scripts/check.sh
```

## 12. Documentation updates

`.skills/code-style.md`, `CONTRIBUTING.md`, `AGENTS.md`,
`.skills/rust-development.md`, `.skills/python-bindings.md`, this plan,
`plans/registry.md`, and the closure record.

## 13. Acceptance criteria

- Comment guard reports zero violations across the scanned tree and its
  self-test passes in Tier 1.
- House-style skill and guard references are wired into contributor/agent docs.
- All comment-reduction partitions are completed.
- All work packages WP1–WP14 are implemented with no public API changes.
- `cargo fmt`, clippy, workspace tests, and Tier 1 pass with no regressions.

## 14. Stop conditions

Unresolved test/clippy failure, any public API or behavior change, guard false
positives, or a performance regression in hot paths stops the pass for review.

## 15. Closure evidence required

Closure record under `plans/closure/code-quality/001-comment-minimalism-and-readability.md`
with before/after counts, commands and results, and any residual findings.

## 16. Handoff notes

The audit listed three things that must NOT change: hand-written poll loops,
exhaustive `RequestParts` destructuring, and precedence-table predicates
(`select_route`, `decide_h3_use`).
