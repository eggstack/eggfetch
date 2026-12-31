# CLI Deep Dive

The CLI crate (`eggfetch-cli`) is a thin binary adapter over `eggfetch-core`. It handles argument parsing, output formatting, and exit codes. No HTTP logic lives here.

See also: [overview.md](overview.md).

## Architecture

```
args.rs → main.rs orchestration → ClientBuilder → RequestBuilder → Response streaming → stdout/file
              ↘ input.rs / output.rs / files.rs / errors.rs
```

The split is private and responsibility-oriented: `args.rs` owns the clap
schema, `input.rs` owns request input parsing, `output.rs` owns human and
machine formatting, `files.rs` owns filename/open policy, and `errors.rs`
owns stable exit-code classification. None of these modules owns HTTP logic.

The CLI creates an `eggfetch_core::Client` via `ClientBuilder`, configures it from command-line flags, constructs requests via `RequestBuilder`, and streams the response body to stdout or a file.

## Argument Model

```
eggfetch URL [OPTIONS]
```

The URL is the only positional argument. The method is set with `-X`/`--method` and defaults to GET (or POST when any body source is present: `--body`/`--body-file`/`--json`/`--form`/`--file`, per `input::detect_method`).

### Mapping to Core API

| CLI Flag | Core API |
|----------|----------|
| `-X`/`--method M` | Request method (default GET, POST with body) |
| `-H name:value` | `RequestBuilder::header()` |
| `-q key=value` | `RequestBuilder::query()` |
| `--auth user:pass` | `ClientBuilder::auth()` |
| `--bearer TOKEN` | `ClientBuilder::auth()` |
| `--proxy URL` | `ClientBuilder::proxy()` |
| `--proxy-auth user:pass` | Proxy auth (`EGGFETCH_PROXY_AUTH`) |
| `--no-proxy` | Proxy bypass |
| `--cookie`/`--cookie-jar` | Cookie handling |
| `--no-verify` | `ClientBuilder::tls_config()` (verification off) |
| `--pqc prefer-hybrid`/`require-hybrid` | `TlsConfigBuilder::pqc_policy()` (requires `tls-aws-lc-pqc`; conflicts with `--no-verify`) |
| `--cacert PATH` | `ClientBuilder::tls_config()` |
| `--cert`/`--key` | `ClientBuilder::tls_config()` |
| `--follow`/`--no-follow` | `RedirectPolicy::new(follow, max_redirects)` (`--no-follow` wins) |
| `--max-redirects N` | `ClientBuilder::redirect_policy()` |
| `--no-downgrade` | `RedirectPolicy::with_downgrade(Deny)` (reject `https → http` downgrades) |
| `--timeout SECS` | `RequestBuilder::timeout()` base (`Timeout::from_secs`) |
| `--connect-timeout`/`--read-timeout`/`--total-timeout SECS` | Per-phase `RequestBuilder::timeout()` merges (connect/read/total only; no write/pool flags) |
| `--retry N` | `ClientBuilder::retry()` |
| `--retry-delay SECS` | Retry backoff delay |
| `--max-body-size N` | `ClientBuilder::max_decoded_body_size` (client-level) |
| `--max-decompression-ratio N` | `ClientBuilder::max_decompression_ratio` (client-level) |
| `--no-body` | Suppress response-body output |
| `--http1`/`--http2`/`--http3` | `ClientBuilder::http_version_policy()` |
| `--no-compress` | `RequestBuilder::decompress(false)` (per-request; no client-level call) |
| `--check-status` | Exit 6 on HTTP error status |
| `--base64` | Include `body_base64` in JSON output |
| `-v`/`--verbose` | Verbose request/response info to stderr |
| `--generate-completion SHELL` | Print shell completions (bash/zsh/fish/powershell/elvish) and exit |

`--auth`/`--bearer` and `--json-output`/`--ndjson` are mutually exclusive
(rejected with exit 2). `--follow` (default on) / `--no-follow` is a runtime
override pair via `overrides_with` (`--no-follow` wins at dispatch:
`follow = cli.follow && !cli.no_follow`); passing both is accepted, not a
parse error — unlike `--auth`/`--bearer` and `--json-output`/`--ndjson`,
which use `conflicts_with`.
`--http1`/`--http2`/`--http3` are checked
manually (more than one fails with exit 2 via the usage path). mTLS requires
both `--cert` and `--key` together. `--proxy-auth`/`--no-proxy` require
`--proxy`. `--cookie-jar` reads `NAME=VALUE` lines only; the Netscape jar format is not parsed.

### Environment Variables

| Variable | Maps To |
|----------|---------|
| `EGGFETCH_AUTH` | `--auth` |
| `EGGFETCH_BEARER` | `--bearer` |
| `EGGFETCH_PROXY` | `--proxy` |
| `EGGFETCH_PROXY_AUTH` | Proxy auth |

## Body Modes

Body sources are mutually exclusive (except `--form` + `--file`):

| Flag | Body Type |
|------|-----------|
| `--json` | JSON with auto `Content-Type: application/json` |
| `--body` | Raw body string |
| `--body-file` | Read from file (or `-` for stdin) |
| `--form` | `application/x-www-form-urlencoded` |
| `--file` | Multipart file parts |

`--form` + `--file` combines text fields and files into a multipart body.

### Protocol and compression support

`--http2`/`--http3` require a CLI build with the corresponding core feature
compiled in. The CLI forwards its own `http2` and `http3` crate features to
`eggfetch-core/http2` and `eggfetch-core/http3` and reads the compiled
capability with `cfg!`, so the binary reports what it can actually do. The
default build enables `cookies`, `multipart`, `proxy`, `http3`, and
`tls-aws-lc-pqc`, so the stock binary supports `--http3` but **not** `--http2`;
a build compiled with `--features http2` supports the matching flag. Without
a protocol flag the CLI selects `Auto { allow_http3: false }` and does not
attempt HTTP/3 discovery. `--pqc` selects the hybrid TLS policy and is
rejected together with `--no-verify`.

Requesting a capability the built binary does not have fails closed before any
connection is attempted. The request is rejected with an error that names the
missing capability and states that the built binary does not support it (for
example `HTTP/2 is not supported by this build: the built binary was compiled
without the http2 feature`), and the CLI uses the existing protocol error exit
code 5. The CLI never silently negotiates a different protocol: `--http2`
does not fall back to HTTP/1.1, and `--http3` does not fall back to HTTP/2.

The engine-level negotiation downgrade is a separate contract. For native
Rust callers, `HttpVersionPolicy::Auto` still negotiates down to HTTP/1.1
when HTTP/3 is unavailable, and `Http2Only`/`Http3Only` without the matching
core feature are downgraded by the engine rather than rejected. That
downgrade is an engine behavior for native callers; it is not reachable from
the CLI flags, because `--http2` and `--http3` are strict requests.

Likewise the default build compiles **no** compression decoders: the CLI never
sends `Accept-Encoding`, so compliant servers reply identity-encoded. If a
server sends an encoded body anyway, decoding fails with exit 5 unless
`--no-compress` passes the bytes through raw.

## Output Modes

| Mode | Flag | Behavior |
|------|------|----------|
| Human | (default) | Body to stdout, verbose to stderr with `-v` |
| Headers | `--include` | Response headers to stderr before body |
| Headers-only | `--headers-only` | Status line + headers, no body |
| JSON | `--json-output` | Structured JSON with status, headers, elapsed, history |
| NDJSON | `--ndjson` | Newline-delimited JSON with redirect hops |

### JSON Output Structure

```json
{
  "url": "...",
  "status": 200,
  "version": "1.1",
  "headers": [[name, value], ...],
  "elapsed_ms": 123,
  "history": [...],
  "body_length": 456,
  "errors": [...],
  "body_base64": "..."
}
```

`version` uses `version_string()` (`"1.1"`/`"2"`/`"3"`). `errors` is always present; `body_base64` appears only with `--base64`.

## Streaming

The CLI streams the human/file response body via `Response::bytes_stream()` and writes chunks incrementally using `tokio::io::AsyncWriteExt`. No full-body buffering occurs on that path. JSON/NDJSON modes instead buffer via `Response::bytes().await` before emitting.

## Exit Codes

| Code | Meaning |
|------|---------|
| 0 | Success (HTTP errors included unless `--check-status`) |
| 2 | CLI usage/configuration error (incl. cert/hostname-verification config errors) |
| 3 | DNS/connect/TLS/pool/proxy transport error |
| 4 | Timeout (any phase) |
| 5 | Protocol/decompression/body limit error |
| 6 | HTTP status failure (with `--check-status`) |
| 7 | Hyper/network/file I/O error |
| 130 | Interrupted (Ctrl-C) |

## File Output

- `-o`/`--output PATH`: write body to file, creating or overwriting (JSON/NDJSON modes also honor `--output`).
- `-i`/`--include`: response headers to stderr before body.
- `--no-clobber`: prevent overwrite of existing files (atomic `O_CREAT|O_EXCL`; `--download` falls back to counter-suffixed `name (N).ext` via exclusive create).
- `--download`: derive filename from `Content-Disposition` header or URL path, with counter-based deduplication.
