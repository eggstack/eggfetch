# Release Process Skill

Use this skill when preparing or executing a release of eggfetch.

## Workflow

1. Read `docs/releases/process.md` for the manual release procedure.
2. Read `docs/releases/compatibility-policy.md` for versioning rules.
3. Read `docs/architecture/release-security-checklist.md` and complete all items.

## Publishing Order

### crates.io (manual, local)

1. `eggfetch-http-connect`
2. `eggfetch-core`
3. `eggfetch-cli`
4. `eggfetch-ffi`
5. `eggfetch-python`
6. `eggfetch-node`

crates.io index propagation requires verification between publishes. Do not encode fixed sleeps.

`eggfetch-bench` is never published (dev-only harness). `fuzz/` is a
separate cargo-fuzz workspace, not a publishable crate.

### PyPI (GitHub Actions, manual dispatch)

Before tagging, dispatch `.github/workflows/pypi.yml` with `publish=false` from the frozen final candidate SHA and inspect all 32 wheels and the sdist. After crates.io publication, create and push the signed `v<VERSION>` tag on that exact candidate, then dispatch `.github/workflows/pypi.yml` from the tag:

1. Select the `v<VERSION>` tag
2. Run with `publish=true` to publish
3. Approve the `pypi` environment deployment only after assembled-artifact validation

PyPI uses Trusted Publishing (OIDC). No API token is needed.

## Pre-release Validation

```sh
./scripts/check.sh          # Tier 1: required before every commit, including native API checks
./scripts/check.sh extended # Tier 2: before release (full compat, API oracle, feature matrix, MSRV, docs, FFI, soak)
./scripts/check.sh package  # Tier 3: before publish, including installed wheel and typing smoke
```

Tier 2 runs Tier 1 first and requires the exact Rust 1.89.0 toolchain for its
MSRV matrix; Tier 3 runs Tier 1 first. All require a clean worktree. See
`docs/releases/process.md` and `docs/verification-policy.md`. Install the
MSRV toolchain with `rustup toolchain install 1.89.0 --profile minimal`.

## Publication

Publish locally from a trusted environment:

```sh
cargo publish -p eggfetch-http-connect
cargo publish -p eggfetch-core
cargo publish -p eggfetch-cli
cargo publish -p eggfetch-ffi
cargo publish -p eggfetch-python
cargo publish -p eggfetch-node
```

crates.io versions are immutable. If publication is partial, bump and republish.

## CI

- Routine CI (`.github/workflows/ci.yml`): runs `./scripts/check.sh` on pushes and pull requests. One Ubuntu job, no matrix; this includes the reviewed native/facade typing fixtures and stub drift check. Python tooling is pinned in `scripts/ci-requirements.txt` (maturin aligned with `scripts/release-requirements.txt`); tool bumps are reviewed diffs, never automated.
- Supplementary automatic workflows are path-scoped: `http3-auto-qualification.yml` (HTTP/3 qualification) and `connect-complete-head.yml` (CONNECT codec matrix and default-consumer validation).
- PyPI CI (`.github/workflows/pypi.yml`): manually dispatched, builds 32 wheels + 1 sdist (linux-x86_64, linux-aarch64, macos-arm64, windows-x86_64 × Python 3.10–3.15 plus free-threaded 3.14t and 3.15t).

## Architecture References

- Release process: `docs/releases/process.md`
- Compatibility policy: `docs/releases/compatibility-policy.md`
- Build & CI: `docs/architecture/build-ci.md`
- Release checklist: `docs/architecture/release-security-checklist.md`
- Verification policy: `docs/verification-policy.md`
