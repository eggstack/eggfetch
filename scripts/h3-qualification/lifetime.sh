#!/usr/bin/env bash
set -e
fixture_dir="$(cd "$(dirname "$0")" && pwd)"
target=crates/eggfetch-core/tests/h3_lifetime_generated.rs
if test -e "$target"; then echo "Generated test target already exists" >&2; exit 1; fi
trap 'rm -f "$target"' EXIT
cp crates/eggfetch-core/tests/h3_alt_svc_discovery.rs "$target"
python3 "$fixture_dir/generate-lifetime.py"
set -o pipefail
cargo test --locked -p eggfetch-core --features http3,proxy --test h3_lifetime_generated transient_h3_clients_release_resources -- --exact --nocapture | tee "$RUNNER_TEMP/lifetime.log"
grep -F 'LIFETIME PASS 32 learned partial bodies, 32 failed handshakes' "$RUNNER_TEMP/lifetime.log"
