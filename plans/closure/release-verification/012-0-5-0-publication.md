# Release and Verification Milestone 012 — 0.5.0 Publication Closure

Status: closed

Qualification records:

- `plans/httpx-parity-correction-status.md`
- `docs/reference/compatibility-stage-decision.md`
- `docs/residual-differences.md`

Release preparation:

- `plans/closure/release-verification/011-0-5-0-release-candidate-preparation.md`

## Release identity

| Field | Value |
|---|---|
| Version | `0.5.0` |
| Release commit and tag target | `0dcb024ff59f9c36f4ce83cf3c0cd697b4fb530c` |
| Frozen executable candidate | `011d5ea7a40e57460f754c6cf984681a813bcc78` (tree `ee616642ff05b5eb484382f03442a0098f6f0854`, `Cargo.lock` blob `0a8d7fcdc671566d3249d238fc1dd715279a5b9c`) |
| Descendant commits | `297c3244…` qualification workflow pin, `61e75e2e…` Stage C renewal and candidate closure, `0dcb024f…` 0.5.0 changelog date (only `CHANGELOG.md` changed after `61e75e2e…`) |
| Tag | `v0.5.0`, signed (object `53d7db59e142270ea5fcccec5cb16136e2e71f2d`) |
| Tag signing key | `168119CA6FE88AF5EFE304B84CFD5EEA8AAD5755`, "eggfetch release <releases@eggfetch.dev>", RSA 3072 sign-only, generated for this release on the release host and not published to a keyserver; the public key is exported to `target/release-signing-key.asc` on that host |
| Routine CI | [Run 53013478470](https://github.com/eggstack/eggfetch/actions/runs/53013478470), success on `0dcb024f` |
| Local Tier 1 | `./scripts/check.sh` exit 0 on `0dcb024f` — 596 Python behaviour tests passed (1 skipped), 134 compatibility smoke tests passed, Rust workspace suites passed with no failures, one policy-defined Node JS surface skip |
| Live security preflight | `./scripts/check_security.sh` exit 0 at 2026-12-31T18:16:13Z — `cargo-deny 0.20.2`: advisories, bans, licenses, sources ok; `cargo-audit 0.23.0`: 278 dependencies, no vulnerabilities, one allowed yanked warning (`pin-project-lite` 0.2.17) |
| crates.io publication | Six crates published in dependency order from 2026-12-31T18:20:07Z through 18:27:42Z; all six unyanked and resolvable |
| PyPI publication | [Run 53017669901, attempt 2](https://github.com/eggstack/eggfetch/actions/runs/53017669901/attempts/2), success on tag `v0.5.0` |
| PyPI distributions | 33 files (32 wheels + 1 sdist), artifact `pypi-distributions` 18353264863, SHA-256 `5665b25627516548c9fdf9e7dd063cd5447a1f2c7ac01bc0418889e78f7d7683`, 159,551,351 bytes |
| GitHub Release | [v0.5.0](https://github.com/eggstack/eggfetch/releases/tag/v0.5.0), non-draft and non-prerelease, published 2026-12-31T19:51:57Z |

## Evidence

- **Release tree:** The release commit `0dcb024f` is a docs/profile/workflow-only descendant of the frozen executable candidate `011d5ea7` (`git diff --name-only 011d5ea7..0dcb024f` contains only `CHANGELOG.md`, docs, plans, compatibility profiles, and the branch-scoped `.github/workflows/release-050-*.yml` files). The only change from `61e75e2e` to `0dcb024f` is the `[0.5.0] - 2026-12-31` date line in `CHANGELOG.md`.
- **Routine CI:** main CI [run 53013478470](https://github.com/eggstack/eggfetch/actions/runs/53013478470) succeeded on `0dcb024f` (created 2026-12-31T18:03:23Z, completed 18:13:56Z).
- **Tier 1:** local `./scripts/check.sh` passed on `0dcb024f` (`All routine checks passed`, exit 0): 596 Python behaviour tests passed with 1 skipped, 134 HTTPX compatibility smoke tests passed, Rust workspace suites passed with 0 failures, and the Node JS surface skipped by policy because its native artifact is not built in that environment.
- **Live security preflight:** `./scripts/check_security.sh` passed immediately before crates.io publication (2026-12-31T18:16:13Z): `cargo-deny 0.20.2` reported `advisories ok, bans ok, licenses ok, sources ok`; `cargo-audit 0.23.0` scanned 278 crate dependencies with no vulnerabilities and one allowed yanked warning (`pin-project-lite` 0.2.17). The publication workflow's own pinned preflight in `validate-release` job 164162778627 passed as well.
- **crates.io:** The six crates were published manually in dependency order and each was verified visible at `0.5.0` via the crates.io API before publishing the next: `eggfetch-http-connect` 18:20:07Z, `eggfetch-core` 18:22:12Z, `eggfetch-cli` 18:24:05Z, `eggfetch-ffi` 18:25:47Z, `eggfetch-python` 18:26:43Z, and `eggfetch-node` 18:27:42Z. All six resolve at `0.5.0` and are unyanked. All six `cargo publish` invocations passed normal package verification, including `eggfetch-python`; no `--no-verify` was needed.
- **Signed tag:** `v0.5.0` was created and pushed on `0dcb024f` only after all six crates were visible. `git tag -v v0.5.0` reports a good signature from the release key, and the remote tag object (`53d7db59e142270ea5fcccec5cb16136e2e71f2d`) peels to `0dcb024ff59f9c36f4ce83cf3c0cd697b4fb530c`. The tag was never retargeted.
- **PyPI publication:** `pypi.yml` was dispatched from tag `v0.5.0` with `publish=true` (run 53017669901, created 2026-12-31T18:32:32Z). Attempt 1 passed `validate-release`, 31 of the 32 wheel jobs, and the sdist, but the `wheel macos-arm64 py3.15` job (164173055546) was cancelled before runner acquisition because of GitHub-hosted macOS arm64 capacity constraints; `assemble` and `publish` were skipped. Re-running only the failed job (`gh run rerun 53017669901 --failed`) produced attempt 2: rerun wheel job 164187108700, `assemble` 164191440364, and `publish` 164191791146 all succeeded on the same tag and commit. No code change was required and nothing was published during attempt 1.
- **Assembled-artifact validation before approval:** Downloaded artifact `pypi-distributions` 18353264863 (SHA-256 `5665b25627516548c9fdf9e7dd063cd5447a1f2c7ac01bc0418889e78f7d7683`, 159,551,351 bytes, created 2026-12-31T19:35:25Z, expires 2027-01-07T19:35:20Z) contained exactly 32 wheels and 1 sdist with no duplicate filenames; `scripts/validate_wheel_coverage.py` reported all 32 expected rows; every wheel `METADATA` and the sdist `PKG-INFO` reports `Name: eggfetch` and `Version: 0.5.0`; `twine check` passed all 33 files; an isolated install of the cp312 manylinux x86_64 wheel passed `scripts/wheel_smoke.py` and imported `eggfetch.compat.httpx` at version `0.5.0`. The `pypi` environment deployment (environment id 18976626207) was approved only after this validation.
- **PyPI verification:** The PyPI JSON API reports 33 files (32 wheels, 1 sdist), `requires_python >=3.10`, and upload timestamps starting 2026-12-31T19:44:15Z. All 33 published SHA-256 digests match the validated artifact exactly. An isolated `pip install eggfetch==0.5.0` smoke reports runtime version `0.5.0` and distribution version `0.5.0`, and both `eggfetch.compat.httpx` and `eggfetch.compat.httpx2` import cleanly.
- **GitHub Release:** Created with `gh release create v0.5.0 --verify-tag` from the existing signed tag after PyPI verification; it is non-draft and non-prerelease, published 2026-12-31T19:51:57Z, with notes derived from the `[0.5.0] - 2026-12-31` changelog section and Installation links to crates.io `eggfetch-core/0.5.0`, PyPI `eggfetch/0.5.0/`, and the tag's `CHANGELOG.md`. No tag was created or retargeted through the Release UI.

## The release wheel set

32 wheels across the four release platforms — Linux x86_64 and aarch64, macOS arm64, Windows x86_64 — for Python 3.10 through 3.15 with the GIL enabled (24 wheels) plus free-threaded CPython 3.14t and 3.15t (8 wheels), and one sdist. GIL-enabled Linux wheels are `manylinux2014` (`manylinux_2_17_*`). The free-threaded Linux wheels published in this release are `manylinux_2_38` for both x86_64 and aarch64, the tag derived by maturin from the free-threaded interpreter on the host build. The installation, release-process, and verification-policy docs were corrected from the stale `manylinux_2_34` wording in this closure commit.

## Stage C disposition

Both documented facades remain **Stage C qualified (renewal)** on frozen executable SHA `011d5ea7a40e57460f754c6cf984681a813bcc78`, dated 2026-12-31, as recorded in the ledger, both profiles, and the canonical compatibility pages. The release commit `0dcb024f` and this docs-only closure commit are descendants that do not invalidate the binding (ADR-0003). Facade scope remains Python 3.10–3.14 and documented public asyncio APIs; shipping Python 3.15 and free-threaded wheels is not an expansion of that contract. Native HTTP/3 remains experimental and outside facade Stage C; preferred hybrid TLS is not a CNSA or FIPS compliance claim.

## Limitations and unqualified rows

- Native HTTP/3 remains experimental and outside facade Stage C. Native Python omission can learn H3 from verified Alt-Svc; `http3=False` opts out and `http3=True` is strict.
- Preferred hybrid TLS is not a CNSA or FIPS compliance claim.
- A true IPv6-only network and receipt of an early H3 response during an indefinitely stalled request producer remain unqualified.
- The Node JS surface was skipped in Tier 1/Tier 2 by policy because the native artifact is not built in those environments.
- The downstream artifact manifest was produced on the runner from the frozen checkout (`manifest_status: valid`, `overall_pass: true`); it is not committed to the repository.

## What this release does not change

- The 0.5.0 release ships the executable tree frozen at `011d5ea7` and qualified on 2026-12-31; no executable change was made after the freeze. Any future executable or qualification-input change invalidates the exact-SHA binding and requires fresh qualification.
- crates.io and PyPI `0.5.0` versions are immutable and must not be overwritten; any post-release defect requires a new version.
