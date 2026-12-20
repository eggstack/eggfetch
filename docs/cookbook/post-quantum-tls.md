# Opt-in hybrid TLS on candidate builds

Build the CLI or Python extension with Cargo feature `tls-aws-lc-pqc`. A
build without this feature rejects the option explicitly. Existing builds
and callers without a policy keep their existing behavior.

Use `eggfetch --pqc prefer-hybrid` or `eggfetch --pqc require-hybrid` with an
HTTPS URL. Python's native `Client` and `AsyncClient` accept
`pqc="prefer-hybrid"` or `pqc="require-hybrid"`. These settings apply to TLS
connections, do not change HTTP version selection, and do not replace CA and
hostname verification. Do not use plaintext URLs for confidential data.
This is not a statement of post-quantum server identity or formal compliance.

Build a candidate wheel using maturin from `crates/eggfetch-python` with
`--features tls-aws-lc-pqc` and install the artifact in a clean environment.
For every promised platform/artifact, use disposable local trusted peers to
verify the actual negotiated group in prefer and require modes, successful
normal HTTPS with the pinned-hybrid peer, rejection of classical-only TLS in
require mode, and rejection of an untrusted certificate. Qualify HTTP/3
separately on builds that explicitly include it.
