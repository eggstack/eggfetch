#!/usr/bin/env bash
set -e
fixture_dir="$(cd "$(dirname "$0")" && pwd)"
set -euo pipefail
D="$RUNNER_TEMP/interop"
"$D/peer" "$D/leaf.pem" "$D/leaf.key" "$D/ready" >"$D/wire.log" 2>&1 &
PID=$!
target=crates/eggfetch-core/tests/quicgo_witness.rs
if test -e "$target"; then kill "$PID" 2>/dev/null || true; exit 1; fi
trap 'rm -f "$target"; kill "$PID" 2>/dev/null || true; cat "$D/wire.log"' EXIT
for i in {1..100}; do test -s "$D/ready" && break; kill -0 "$PID"; sleep .1; done
read -r INTEROP_TCP INTEROP_UDP < <(cat "$D/ready"; echo)
export INTEROP_TCP INTEROP_UDP INTEROP_CA="$D/ca.pem"
cp "$fixture_dir/interop-quicgo_witness.rs" crates/eggfetch-core/tests/quicgo_witness.rs
cargo test --locked -p eggfetch-core --features http3,http2,proxy --test quicgo_witness -- --exact independent_quicgo_wire | tee "$D/client.log"
grep -F 'test independent_quicgo_wire ... ok' "$D/client.log"
for i in {1..30}; do grep -q 'CANCEL OBSERVED' "$D/wire.log" && break; sleep .1; done
for marker in 'WIRE H1 GET /cold' 'WIRE H3 GET /strict' 'WIRE H3 GET /learned' 'WIRE H3 POST /buffered bytes=32768' 'WIRE H3 POST /upload bytes=32768' 'WIRE H3 POST /early' 'WIRE H3 POST /early-abort' 'WIRE H3 POST /early-data' 'WIRE H3 POST /early-data-abort' 'WIRE H3 GET /stream' 'STREAM COMPLETE' 'WIRE H3 GET /cancel' 'CANCEL OBSERVED' 'WIRE H3 GET /recovery'; do
  test "$(grep -Ec "$marker$" "$D/wire.log")" = 1
done
! grep -q 'UNEXPECTED' "$D/wire.log"
