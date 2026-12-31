# Build & CI Deep Dive

This document covers the build system, CI pipeline, lint policy, MSRV, and release process.

See also: [overview.md](overview.md).

## Build Configuration

### rust-toolchain.toml

Pins to the stable Rust channel.

### rustfmt.toml

- `max_width = 100`
- `use_small_heuristics = "default"`
- Edition 2021

### .clippy.toml

Pedantic clippy is enabled via workspace lints in `Cargo.toml`
(`[workspace.lints.clippy]`); `.clippy.toml` itself sets
`avoid-breaking-exported-api = false` and
`missing-docs-in-crate-items = true`.

### deny.toml

cargo-deny configuration for:
- Advisory database (security vulnerabilities)
- License compliance
- Dependency bans
- Source restrictions

The policy graph covers all supported optional dependency families
(`[graph] all-features = true`, valid because core features are additive)
and all supported publication targets (Linux x86_64, macOS x86_64/arm64,
Windows x86_64). HTTP/3 dependencies are scanned while HTTP/3 stays
experimental. See [dependency-policy.md](dependency-policy.md) for the
coverage rationale and the tool-bump update rule.

## CI Pipeline

GitHub Actions holds three automatic workflows plus the manual release pipeline:

- **`ci.yml`** — routine push/PR validation on `main`. One Ubuntu job, no matrix, no artifact exchange. Calls `./scripts/check.sh`.
- **`http3-auto-qualification.yml`** — path-scoped HTTP/3 qualification (core, installed artifact, independent interoperability) for pushes touching its workflow or `scripts/h3-qualification/**` and for pull requests touching H3-relevant paths.
- **`connect-complete-head.yml`** — path-scoped CONNECT codec qualification for changes under `crates/eggfetch-http-connect/**`, workspace Cargo files, or its workflow: a Rust 1.89.0/1.98.1 codec matrix plus a default-consumer job that runs `./scripts/check.sh`.
- **`pypi.yml`** — manual-dispatch PyPI release pipeline. Builds 32 wheels across 4 targets (linux-x86_64, linux-aarch64, macos-arm64, windows-x86_64) — Python 3.10–3.15 plus the free-threaded 3.14t and 3.15t — builds and validates an sdist, assembles the 33-distribution release set, and optionally publishes via Trusted Publishing (OIDC).

Nonpublishing candidate-qualification workflows may live on dedicated qualification branches; they pin a frozen SHA, do not publish, tag, or authorize a release, and do not replace routine CI. See [verification-policy.md](../verification-policy.md) for the normative policy.

### Routine Validation (Tier 1)

`check.sh` refuses to run outside an active venv with Python 3.10+ and the
pinned tooling in `scripts/ci-requirements.txt` (setup: `python3 -m venv .venv
&& source .venv/bin/activate && python -m pip install -r
scripts/ci-requirements.txt`).

| Step | Command |
|------|---------|
| H3 runner self-test | `python scripts/test_h3_qualification.py` (pure unit self-test of the runner's manifest/corpus validation; no socket, no QUIC peer, no `http3` feature, no artifact. Runner logic only — **no H3 conformance claim**, and H3 stays experimental) |
| Rust formatting | `cargo fmt --all -- --check` |
| Lint suppression guard self-test | `bash scripts/check_lint_suppressions.sh --self-test` (asserts the guard's verdict for every supported suppression form; runs before the tree scan so a broken guard fails the tier) |
| Lint suppression | `bash scripts/check_lint_suppressions.sh` (scans every `*.rs` file under `crates/` and `fuzz/`; rejects `warnings`, `clippy::all`, `clippy::pedantic`, `clippy::nursery`, `clippy::restriction` anywhere in the lint list of an `allow`, `deny` or `expect` attribute, with or without a `reason = "…"` field) |
| Adapter feature ownership | `python scripts/check_adapter_features.py` (core stays transport-only; adapters own their feature additions) |
| Release version/ref validation | `python scripts/test_validate_release_versions.py` |
| Rust clippy | `cargo clippy --workspace --all-targets --all-features -- -D warnings` |
| Rust tests | `cargo test --workspace --exclude eggfetch-python --all-features -- --test-threads=1` (single-threaded: RSS tests) |
| Rust API contracts | `RUSTFLAGS= cargo test -p eggfetch-core --test public_api_contracts -- --test-threads=1` across eight profiles (default; `--no-default-features` with `http1`, `http2`, `standard-http1`, `standard-http2`, `native-http1`, `native-http2` each + `tls-rustls`; `--all-features`). Bare `RUSTFLAGS=` overrides CI's `-D warnings`, which fails lean profiles on profile-specific dead code |
| Rust lean behavioral contracts | `RUSTFLAGS= cargo test -p eggfetch-core --test lean_policy_tests --no-default-features --features standard-http1,tls-rustls -- --test-threads=1` and the same for `--test lean_route_tests`. The lean path is a supported profile, so its behavioral suites run under the lean profile in Tier 1. The gate names the two portable targets; the whole-suite lean compile coverage is the next row |
| Rust feature-isolated profile whole-suite compile | `RUSTFLAGS= cargo check -p eggfetch-core --no-default-features --features standard-http1,tls-rustls --all-targets`, and the same for `standard-http2,tls-rustls`, `native-http1,tls-rustls`, and `native-http2,tls-rustls`. Each feature-isolated profile must compile the **whole** core test suite, not only the two portable behavioral targets: every test target that cannot compile under a profile carries a file-level feature gate naming what it needs, so the gates stay green for the whole suite. These are compiles, not runs. Bare `RUSTFLAGS=` overrides CI's `-D warnings`, which fails lean and native profiles on profile-specific dead code |
| Python build | `maturin develop -m crates/eggfetch-python/Cargo.toml` (active venv required; rebuild after every binding Rust change) |
| Native Python API | `python scripts/check_native_python_api.py --self-test` (root exports, symbol kinds, exception MRO, important signatures, and version) |
| Python typing surface | `python scripts/check_python_typing_surface.py --self-test` (stub syntax, manifest exports, exception bases, member/signature drift, async shape, and reviewed semantic contracts) |
| Python typing fixtures | `python scripts/check_python_typing.py` (native/facade consumers plus negative async-body, verify-input, and return-contract cases with mypy) |
| Python tests | `python -m pytest crates/eggfetch-python/tests/ -q --ignore=.../compat` (includes native async-body and SSL interop coverage) |
| HTTPX compat smoke | `python -m pytest .../test_imports.py .../test_client.py .../test_exceptions.py .../test_corrective_kernel.py -v` (Tier 2 runs the full suite with `EGGFETCH_COMPAT_REQUIRED=1 ... --strict-markers`) |
| Node prototype | `cargo test -p eggfetch-node --all-features`, then `node test.js` only when `node` and a built `crates/eggfetch-node/eggfetch.node` artifact are present (explicit skip otherwise) |

### Extended Validation (Tier 2)

Run `./scripts/check.sh extended` for: full HTTPX compatibility, the pinned
Rust public API snapshot/semver oracle, API manifest comparison, feature
matrix, feature-gated tests, MSRV, docs, FFI, resource monitoring, lifecycle,
soak, downstream, merge, and benchmarks. Install `cargo-public-api 0.52.0`
and `cargo-semver-checks 0.49.0` and use the pinned nightly named in
`compat/rust-public-api/README.md` before
running the oracle. Tier 2 runs all of Tier 1 first, then the additional
checks. All executed checks are fail-closed. The only permitted explicit
skip is the Node JS surface, when `node` or the built `eggfetch.node`
artifact is missing (Tier 1 records the same Node skip). The API manifest
oracle covers both facades (`httpx` 0.28.1
and `httpx2` 2.12.0). The exact Rust 1.89.0 MSRV toolchain is required; its absence
or any Cargo/compiler failure fails validation.

The **downstream** step is release-blocking and fails closed: without
`target/downstream-qualification/artifact-manifest.json` it fails with an
actionable message instead of recording a skip, so `./scripts/check.sh
extended` cannot complete on a checkout that lacks the artifact. The
manifest must list the eggfetch wheel and the controlled httpx replacement
wheel with verified SHA-256 hashes; the operator builds both, writes the
manifest, and re-runs the tier (`compat/downstream/README.md`, "Update
Process"; consumer `scripts/run_downstream_compat.py`). Nothing in the
repository produces that manifest and no CI job does. The portfolio needs
network access — the isolated runner downloads the pinned downstream
packages and their wheels from PyPI and verifies their source hashes — and
the gate says so before it runs.

Tier 2's feature matrix and MSRV gate apply a bare `RUSTFLAGS=` to their
profile-isolated rows (`--no-default-features` and its feature
combinations): the lean and native profiles retain private helpers for other
supported profiles, and CI's global `-D warnings` turns that
profile-specific dead code into errors. The exemption stops there — the
all-features rows, the workspace check and clippy keep `-D warnings`, so
Tier 2's outcome depends on the code rather than on the caller's
environment.

### HTTP/3 Qualification (manual, not CI)

The HTTP/3 corpus and impairment matrix are qualification-only inputs under
`qualification/http3/`. `scripts/h3_qualification.py` requires immutable
independent-server identity and emits per-case pass/fail/unsupported JSON;
`scripts/h3_impairment.py` coordinates a supplied namespace/netem runner.
Neither script runs from Tier 1 or adds a public-server dependency to CI.
The current evidence and blockers are recorded in
`plans/http3-independent-interop-and-impairment-qualification-evidence.json`.
For a local control-only run use `python3 scripts/h3_qualification.py
--local-only --output /tmp/eggfetch-h3-local.json`; an external run requires
the pinned manifest contract in `qualification/http3/servers.example.json`.

### Embedded Footprint Qualification (manual, not CI)

Tiny downstream fixtures under `qualification/embedded/` plus
`scripts/qualify-embedded-footprint.sh` record dependency trees and
stripped release sizes against an equivalently scoped reqwest
configuration. No size gate, dashboard, or scheduled workflow. The
current evidence is `docs/architecture/embedded-footprint.md` (full compat not a footprint win;
lean `standard-http1` measured improvement).

### Native HTTP Body and TLS Qualification (manual, not CI)

The public frame-preserving body boundary, caller-selected Rustls provider,
provider-neutral mTLS key loading, and additive private-root trust composition
are exercised by the external-style
`qualification/native-http-body-tls/` crate. Run it with:

```sh
cargo run --manifest-path qualification/native-http-body-tls/Cargo.toml
```

The fixture intentionally stays outside the workspace and routine CI: it
represents an independent native consumer profile and carries its alternate
AWS-LC provider dependency itself. Its generated `target/` directory is build
output and must not be committed. Current exact-SHA compatibility and plan
closure evidence lives in `plans/httpx-parity-correction-status.md` and the
native body/TLS closure plan.

### Native Tower service qualification (manual, not CI)

The external-style `qualification/native-tower-service/` fixture checks the
public `NativeHttpService` against Tonic 0.14.6's generic generated-client
transport bounds and explicit-origin constructor. It enables Tonic's `codegen`
feature only; Tonic `transport`/`Channel`, server, and TLS features are
intentionally disabled. It is not a workspace member or a routine CI matrix
entry; Tonic's dependency tree belongs only to this fixture. Run it with:

```sh
cargo run --manifest-path qualification/native-tower-service/Cargo.toml
```

Its generated `target/` directory is ignored build output and must not be
committed.

### Package Validation (Tier 3)

Run `./scripts/check.sh package` for: leaf publish dry-run (`cargo publish --dry-run -p eggfetch-http-connect`), dependent-crate package-structure validation (`cargo package --list` plus structured internal dependency version verification via cargo metadata for eggfetch-core, eggfetch-cli, eggfetch-ffi, eggfetch-python, eggfetch-node), wheel build, exactly-one-wheel resolution, wheel smoke (including runtime version equality with installed distribution metadata and the PEP 561 files), package content validation, and installed-wheel surface plus positive/negative mypy typing checks. Uses fresh temporary artifacts; stale repository wheels are never used.

### PyPI Wheel Pipeline

Run manually via `workflow_dispatch` from `.github/workflows/pypi.yml`. The pipeline:

1. **validate-release** — version coherence, internal dependency topology, routine + package validation
2. **build-wheel** — 32 wheel jobs across 4 platform targets × 8 Python versions (6 GIL-enabled plus the free-threaded 3.14t and 3.15t)
3. **build-sdist** — source distribution with isolated build test
4. **assemble** — downloads all artifacts, validates coverage matrix (32 wheels + 1 sdist), runs twine check
5. **publish** — optional OIDC upload to PyPI (requires `publish=true` input plus `pypi` environment approval)

## Environment

- `CARGO_TERM_COLOR=always`
- `RUSTFLAGS=-D warnings` — warnings are errors
- PyO3 builds ordinary interpreter-specific extension artifacts; ABI3 is not
  enabled or claimed.
- Routine Python validation tooling is pinned in
  `scripts/ci-requirements.txt` (maturin/pytest/pytest-asyncio/mypy); CI
  installs it with `python -m pip install -r
  scripts/ci-requirements.txt`. The maturin pin stays aligned with
  `scripts/release-requirements.txt`. Tool bumps are reviewed diffs, never
  automated.

## Lint Policy

- Pedantic clippy workspace-wide.
- `unsafe_code = "forbid"` (except FFI/Node).
- `missing_docs = "warn"` (workspace lints in `Cargo.toml`), `missing-docs-in-crate-items = true` (`.clippy.toml`).
- Never use `allow(warnings)`, `allow(clippy::all)`, `allow(clippy::pedantic)` (except `crates/eggfetch-ffi/` and `crates/eggfetch-node/`), `allow(clippy::nursery)`, or `allow(clippy::restriction)`; blanket `deny(warnings|clippy::all|pedantic|nursery|restriction)` is likewise forbidden.
- The rule is on the lint list, not on the attribute body: a blanket lint is forbidden **anywhere** in the list of an `allow`, `deny` or `expect` attribute, including next to a `reason = "…"` field or other lints. `#[expect(...)]` has the same effect as `#[allow(...)]` and is forbidden identically.
- CI rejects blanket suppressions via `scripts/check_lint_suppressions.sh`, which scans `crates/` **and** `fuzz/`. `crates/eggfetch-ffi/` and `crates/eggfetch-node/` stay exempt from the pedantic rule only (`allow`/`expect` of `clippy::pedantic`).
- `scripts/check_lint_suppressions.sh --self-test` asserts the guard's verdicts and runs in Tier 1, so a broken guard fails the tier instead of passing silently.
- Use specific lint names. Justify suppressions with a comment.

## MSRV

**Rust 1.89** — checked in extended validation with the exact 1.89.0
toolchain (`rustup run 1.89.0 cargo check --locked` over five combos:
core `--no-default-features` bare / `+http1` / `+http1,tls-rustls` /
`--all-features`, plus `--workspace --all-targets --all-features`). Missing Rust 1.89.0 tooling is a validation failure; install
it with `rustup toolchain install 1.89.0 --profile minimal`. Edition 2021 and
the stable development toolchain remain unchanged.

## Release Process

Release timing and publication are maintainer decisions. See `docs/releases/process.md`.

### Publishing Order

1. `eggfetch-http-connect`
2. `eggfetch-core`
3. `eggfetch-cli`
4. `eggfetch-ffi`
5. `eggfetch-python`
6. `eggfetch-node`

crates.io index propagation requires verification between publishes. Bench and fuzz crates are not published.
