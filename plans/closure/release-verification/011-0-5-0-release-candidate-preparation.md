# Release and Verification Milestone 011 — 0.5.0 Release-Candidate Preparation Closure

Status: closed

Source roadmap:

- `plans/subsystems/release-verification-roadmap.md`

Release process:

- `docs/releases/process.md`

Qualification record:

- `plans/httpx-parity-correction-status.md`
- `docs/reference/compatibility-stage-decision.md`
- `docs/residual-differences.md`

## Candidate identity

| Field | Value |
|---|---|
| Version | `0.5.0` |
| Frozen executable candidate | `011d5ea7a40e57460f754c6cf984681a813bcc78` |
| Candidate tree | `ee616642ff05b5eb484382f03442a0098f6f0854` |
| `Cargo.lock` blob | `0a8d7fcdc671566d3249d238fc1dd715279a5b9c` (unchanged from main) |
| Main baseline | `349a71b63a5ca107e4df39398e09b8f952c62f9c` (PR #42 merge; includes PR #43 merge `6f1d94944ddeb0888b382f1913b7e3861f81ec48`) |
| Superseded Stage C binding | `f429b30e22e44c2d2755c851e9c3cd8c5ac973a9` (2026-12-30) |
| Qualification workflow trigger | `297c3244890f2b26800443bd4f1fd5861bc20dfa` (workflow-only descendant) |
| Routine CI on main baseline | [CI run 52923608457](https://github.com/eggstack/eggfetch/actions/runs/52923608457) and [CONNECT complete-head codec run 52923608584](https://github.com/eggstack/eggfetch/actions/runs/52923608584), both success on `349a71b6` |
| Stage C and security | [Run 52937543358](https://github.com/eggstack/eggfetch/actions/runs/52937543358), success: `required-facades` 163895336222, `extended` 163895336664, `security` 163895336729 |
| Installed H3 and hybrid TLS | [Run 52937544835](https://github.com/eggstack/eggfetch/actions/runs/52937544835), success: Linux ARM64 163895339718, Apple Silicon macOS 163895339887, Windows 163895340074 |
| Non-publishing wheel/sdist rehearsal | [Run 52937543464](https://github.com/eggstack/eggfetch/actions/runs/52937543464), success: `validate-release` 163895336322, all 32 wheel jobs, sdist 163904216170, `assemble` 163912281300; artifact `pypi-distributions` 18319989524, SHA-256 `c6baaf8044963e89335600659acb04827ac9c6cf2cf601a2d48c65ba097872bc`, 159,551,207 bytes, expires 2027-01-07T09:49:20Z |

## 1. Version audit

All coordinated publishable versions are exactly `0.5.0`:

- `crates/eggfetch-http-connect/Cargo.toml`, `crates/eggfetch-core/Cargo.toml`,
  `crates/eggfetch-cli/Cargo.toml`, `crates/eggfetch-ffi/Cargo.toml`,
  `crates/eggfetch-python/Cargo.toml`, `crates/eggfetch-node/Cargo.toml`
- `crates/eggfetch-python/pyproject.toml` (`eggfetch` distribution)
- Internal requirements: `cli → core`, `ffi → core`, `python → core` on
  `^0.5.0`; `core → http-connect` on `^0.5.0`; `node → ffi` on `^0.5.0`
- `Cargo.lock` self-package versions are `0.5.0` for all six publishable
  crates (`eggfetch-bench` remains `0.1.0`)

`python scripts/validate_release_versions.py` reports all six crates and
`pyproject.toml` consistent at `0.5.0`. The installed editable distribution
was rebuilt to `0.5.0` before local validation. The frozen workflow validation
job repeated the version and internal-dependency checks on the candidate.
`CHANGELOG.md` carries the `0.5.0` section: the bounded complete CONNECT head
parser and runtime-free `eggfetch-http-connect` profile, preferred hybrid TLS
and required-hybrid policy, experimental HTTP/3 discovery, and the
compatibility/security fixes. `v0.5.0` was absent locally and on `origin` at
freeze time.

## 2. Documentation and candidate-delta audit

The exact delta from main `349a71b6` to the freeze `011d5ea7`
(`git diff --name-status 349a71b6..011d5ea7`) is documentation, `.skills/`
guidance, planning records, `CHANGELOG.md`, and the three branch-only
qualification workflow files (`.github/workflows/release-050-*.yml`). There
are no changes to crate source, manifests, packaging metadata, `Cargo.lock`,
tests, scripts, or compatibility profiles.

The documentation pass corrected and aligned:

- `CHANGELOG.md`: added the `eggfetch-http-connect` bounded complete-head
  parser and optional-`tokio`/default-`async-io` runtime-free profile.
- CLI, TLS, proxy, feature-matrix, and Python docs: documented `--pqc`,
  stock CLI defaults (`http3` and `tls-aws-lc-pqc` enabled, no `http2`, no
  compression), native Python learned HTTP/3 discovery and opt-out/strict
  forms, `PqcPolicy`, the shared `eggnet-tls` hybrid provider, and the
  complete-head parser boundary. `docs/cli/help-output.txt` was regenerated
  from the built CLI (only the `--pqc` line differs).
- Architecture and verification policy docs: recorded the three automatic
  workflows plus manual `pypi.yml` and candidate-qualification workflows,
  and reconciled the complexity-budget table.
- Skills and release roadmap: corrected the PyPI sequence (build-only
  rehearsal before tagging; 32 wheels plus 1 sdist = 33 distributions) and
  custom CLI/Python/CONNECT feature descriptions.
- Stage C pending notes in canonical records were replaced by this renewal.

Documentation checks passed locally on the candidate and again after this
record: `python3 scripts/check_doc_links.py`,
`python3 scripts/check_doc_examples.py`, `git diff --check`.

The qualification workflows are branch-scoped and path-filtered to their
own workflow files. Commit `297c3244` changed only those three files to pin
`011d5ea7` and assert its `Cargo.lock` blob; every qualification job checked
out `011d5ea7` and verified both. Pushing documentation or profile commits
does not re-trigger them.

## 3. Qualification gates (on frozen `011d5ea7`)

Local pre-freeze validation: `./scripts/check.sh` passed on the frozen tree
after the editable `.venv` distribution was rebuilt from `0.4.1` to `0.5.0`
with `maturin develop -m crates/eggfetch-python/Cargo.toml`. The initial
local Tier 1 run had failed only at the version guard because the editable
wheel was still `0.4.1`. The passing run covered 596 Python behavior tests
passed with 1 policy skip, 134 HTTPX compatibility smoke tests passed, all
Rust workspace and contract-fixture tests with 0 failed and 0 ignored, and
one policy-defined Node JS surface skip (native artifact not built).

GitHub qualification evidence (all three runs triggered from `297c3244`;
every job checked out `011d5ea7` and asserted `HEAD` plus the `Cargo.lock`
blob `0a8d7fcdc671566d3249d238fc1dd715279a5b9c`):

- **Tier 1 and version validation** — run 52937543464, job 163895336322:
  `./scripts/check.sh` passed on the frozen checkout; all six crates and
  `pyproject.toml` validated at `0.5.0` with internal edges at `^0.5.0`.
- **Tier 2** — run 52937543358, job 163895336664: `./scripts/check.sh extended`
  passed with one policy-defined optional skip (Node JS surface).
  Both API manifests compared clean (74 and 76 symbols); all eight Rust
  public API profiles passed (223 checks: 223 pass, 30 skip; no semver update
  required); downstream artifact manifest valid with `overall_pass: true`;
  lifecycle 49 passed; soak 11 passed; both facades 2,394 passed / 1 approved
  `google-genai` skip each.
- **Required compatibility profiles** — run 52937543358, job 163895336222:
  installed frozen CPython 3.14 wheel; `httpx/0.28.1` and `httpx2/2.12.0`
  each 2,394 passed / 1 approved `google-genai` skip.
- **Tier 3** — run 52937543464, job 163895336322: `./scripts/check.sh package`
  passed, including the leaf `cargo publish --dry-run`,
  installed-wheel typing, wheel smoke and package content validation at
  `0.5.0`.
- **Live security preflight** — run 52937543358, job 163895336729:
  `./scripts/check_security.sh` passed (2026-12-31T09:18:28Z): cargo-deny
  0.19.0 reported advisories, bans, licenses and sources ok; cargo-audit
  0.22.2 scanned 278 crate dependencies with no vulnerabilities and one
  allowed yanked warning (`pin-project-lite` 0.2.17).
- **Non-publishing wheel and sdist rehearsal** — run 52937543464: all 32
  wheel jobs, sdist, validation and assembly (job 163912281300) passed;
  `Wheels: 32`, `Sdists: 1`, `Total: 33`; `validate_wheel_coverage.py`
  reported "All 32 wheels present with expected coverage." and `twine check`
  passed on all 33 files; artifact `pypi-distributions`
  18319989524, SHA-256
  `c6baaf8044963e89335600659acb04827ac9c6cf2cf601a2d48c65ba097872bc`,
  159,551,207 bytes, expires 2027-01-07T09:49:20Z.
- **Installed native HTTP/3 and hybrid TLS** — run 52937544835: Linux ARM64
  job 163895339718, Apple Silicon macOS job 163895339887 and Windows job
  163895340074 all passed the stock CLI/native-wheel strict H3,
  authenticated Alt-Svc discovery on native omission, opt-out, UDP loss
  fallback without replay, preferred hybrid TLS and required-hybrid policy
  checks.
- **Routine CI on the main baseline** — runs 52923608457 and 52923608584
  both succeeded on `349a71b6`.

## 4. Stage C disposition

Both documented facades are **Stage C qualified (renewal)** on frozen
executable SHA `011d5ea7a40e57460f754c6cf984681a813bcc78`, dated 2026-12-31.
The prior binding `f429b30e22e44c2d2755c851e9c3cd8c5ac973a9` is historical:
PR #43 merged the bounded complete CONNECT head codec and made
`eggfetch-http-connect`'s Tokio dependency optional behind the default
`async-io` feature, changing executable inputs and requiring exact-SHA
requalification.

The ledger (`plans/httpx-parity-correction-status.md`), both profiles
(`compat/httpx/0.28.1/profile.toml`, `compat/httpx2/2.12.0/profile.toml`),
and the canonical compatibility pages now carry the renewal. The required
compatibility profiles remain scoped to Python 3.10–3.14 and documented
public asyncio APIs; shipping Python 3.15 and free-threaded wheels is not an
expansion of that facade contract.

## 5. Limitations and unqualified rows

- Native HTTP/3 remains experimental and outside facade Stage C. Native
  Python omission can learn H3 from verified Alt-Svc; `http3=False` opts out
  and `http3=True` is strict. Stock CLI requires explicit `--http3`; the
  HTTPX/HTTPX2 facades and FFI/Node defaults are unchanged.
- Preferred hybrid TLS is not a CNSA or FIPS compliance claim.
- A true IPv6-only network and receipt of an early H3 response during an
  indefinitely stalled request producer remain unqualified.
- The Node JS surface was skipped in Tier 1/Tier 2 by policy because the
  native artifact is not built in those environments.
- The downstream artifact manifest was produced on the runner from the
  frozen checkout (`manifest_status: valid`, `overall_pass: true`); it is
  not committed to the repository.
- Local Tier 1 initially failed on the stale editable `0.4.1` wheel; the
  rebuilt `0.5.0` distribution and the frozen CI validation passed.

## 6. Handoff — manual publication steps

This closure record, the binding updates and the other documentation-only
changes are docs/profile-only descendants of the frozen candidate; they do
not invalidate the Stage C binding (ADR-0003). No tag, crates.io publication,
PyPI dispatch, GitHub Release or merge to `main` was performed. The current
public version remains `0.4.1` until publication.

1. Decide how to integrate the qualified branch. The three
   `.github/workflows/release-050-*.yml` files are branch-scoped qualification
   harnesses; their `paths` filters watch only their own workflow file. Any
   release commit must contain the frozen `011d5ea7` executable tree with no
   executable changes.
2. Re-run `./scripts/check_security.sh` immediately before crates.io
   publication; the advisory databases are time-dependent.
3. Publish the six crates to crates.io manually in dependency order
   (`eggfetch-http-connect`, `eggfetch-core`, `eggfetch-cli`,
   `eggfetch-ffi`, `eggfetch-python`, `eggfetch-node`), verifying registry
   propagation between publishes. For `eggfetch-python`, use
   `cargo publish --no-verify` only if standalone PyO3 verification fails,
   as `docs/releases/process.md` permits after successful wheel/sdist
   rehearsal.
4. Create and push the signed `v0.5.0` tag on the release commit after
   crates.io publication; do not retarget the tag.
5. Dispatch `.github/workflows/pypi.yml` from the `v0.5.0` tag with
   `publish=true` (the `publish=false` rehearsal on the frozen candidate
   already passed in run 52937543464; repeat the rehearsal first if the
   candidate changes). Approve the `pypi` environment only after assembled
   artifact validation.
6. Verify the PyPI release and representative installation/import smoke, then
   create a non-draft, non-prerelease GitHub Release from the existing signed
   tag with CHANGELOG-derived notes and links to crates.io and PyPI.

Any change to executable or qualification inputs before publication
invalidates the exact-SHA binding and requires a fresh freeze and
requalification.
