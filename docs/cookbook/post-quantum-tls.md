# Hybrid TLS on standard candidate builds

Standard EggFetch CLI and Python builds prefer hybrid TLS key exchange
without an extra flag. They still connect to classical-only peers with
normal CA and hostname verification. H3 is a separate transport option.

Use `eggfetch --pqc prefer-hybrid` or `eggfetch --pqc require-hybrid` with an
HTTPS URL. Python's native `Client` and `AsyncClient` accept
`pqc="prefer-hybrid"` or `pqc="require-hybrid"`. These settings apply to TLS
connections, do not change HTTP version selection, and do not replace CA and
hostname verification. Do not use plaintext URLs for confidential data.
This is not a statement of post-quantum server identity or formal compliance.

Build a candidate wheel using maturin from `crates/eggfetch-python` using standard
features and install the artifact in a clean environment.
For every promised platform/artifact, use disposable local trusted peers to
verify the actual negotiated group in prefer and require modes, successful
normal HTTPS with the pinned-hybrid peer, rejection of classical-only TLS in
require mode, and rejection of an untrusted certificate. Qualify HTTP/3
separately on builds that explicitly include it.
