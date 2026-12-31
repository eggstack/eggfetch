# CLI Development Skill

Use this skill when working on the eggfetch-cli crate.

## Workflow

1. Read `docs/architecture/cli.md` for the argument model, output modes, and exit codes.
2. Read `docs/cli/guide.md` for the user-facing CLI documentation.
3. Read existing CLI source in `crates/eggfetch-cli/src/` for code conventions.

## Key Constraints

- CLI is a thin adapter over eggfetch-core. No HTTP logic here (CONNECT wire lives in `eggfetch-http-connect`).
- All I/O goes through eggfetch-core's public API.
- Exit codes are classified in `crates/eggfetch-cli/src/errors.rs` (`map_error_to_exit_code` / `map_unknown_error_to_exit_code`): 0 success, 2 usage (incl. cert/hostname-verification config errors), 3 connect/TLS/pool/proxy transport, 4 timeout, 5 protocol, 6 status (with `--check-status` on any non-2xx), 7 I/O, 130 interrupted via the SIGINT handler in `main.rs`. Do not renumber; keep the mapping typed (no message-substring heuristics).
- Auth/proxy/cookie headers are redacted in verbose output.
- Body sources `--body`/`--body-file`/`--json` are mutually exclusive with `--form`/`--file`; `--form` + `--file` may combine into one multipart body (see the mutual-exclusion bail message in `crates/eggfetch-cli/src/main.rs`).
- The default CLI build enables `cookies`, `multipart`, `proxy`, `http3`, and `tls-aws-lc-pqc` but compiles **no** compression decoders and no `http2`: it never sends `Accept-Encoding`, and an encoded response body fails with exit 5 unless `--no-compress` passes it through raw. `--http3` is strict H3, while a no-protocol-flag invocation uses `Auto { allow_http3: false }` (TCP only). Requesting an uncompiled protocol fails instead of silently downgrading. `--pqc prefer-hybrid|require-hybrid` selects the hybrid TLS policy and conflicts with `--no-verify`. Do not document CLI decompression as supported.

## Environment Variables

| Variable | Maps To |
|----------|---------|
| `EGGFETCH_AUTH` | `--auth` |
| `EGGFETCH_BEARER` | `--bearer` |
| `EGGFETCH_PROXY` | `--proxy` |
| `EGGFETCH_PROXY_AUTH` | Proxy auth |

## Architecture Reference

- CLI architecture: `docs/architecture/cli.md`
- CLI guide: `docs/cli/guide.md`

Private CLI parsing, errors, input, output, and file handling are split into
`args.rs`, `errors.rs`, `input.rs`, `output.rs`, and `files.rs`; keep
`main.rs` as the orchestration boundary and preserve the documented CLI
surface.
