#!/usr/bin/env bash
set -e
fixture_dir="$(cd "$(dirname "$0")" && pwd)"
set -o pipefail
for profile in http3,proxy http3,http2,proxy; do
  cargo test --locked -p eggfetch-core --features "$profile" --lib independent_discovery_preserves_strict_policies_and_tcp_alpn | tee "$RUNNER_TEMP/policy.log"
  grep -F 'independent_discovery_preserves_strict_policies_and_tcp_alpn ... ok' "$RUNNER_TEMP/policy.log"
  cargo test --locked -p eggfetch-core --features "$profile" --test h3_alt_svc_discovery h1_policy_discovery_is_independent_of_h2 -- --exact | tee "$RUNNER_TEMP/wire.log"
  grep -F 'h1_policy_discovery_is_independent_of_h2 ... ok' "$RUNNER_TEMP/wire.log"
done
set -o pipefail
cargo test --locked -p eggfetch-core --features http3,http2,proxy --lib transport::http3::tests | tee "${RUNNER_TEMP}/h3-unit.log"
for case in concurrent_cold_cache_insert_never_exceeds_bound hot_cache_hit_at_capacity_never_evicts evict_if_current_scopes_to_failed_generation direct_endpoint_reuses_only_selected_family mixed_family_fallback_without_caller_deadline; do
  grep -F "$case ... ok" "${RUNNER_TEMP}/h3-unit.log"
done
cargo test --locked -p eggfetch-core --features http3,http2,proxy --test h3_alt_svc_discovery | tee "${RUNNER_TEMP}/h3-alt.log"
grep -F 'authenticated_ipv6_alternative_uses_h3 ... ok' "${RUNNER_TEMP}/h3-alt.log"
grep -F 'committed_http3_post_never_replays_via_tcp ... ok' "${RUNNER_TEMP}/h3-alt.log"
cargo test --locked -p eggfetch-core --features http3,http2,proxy --test h3_datagram_route | tee "${RUNNER_TEMP}/h3-route.log"
grep -F 'dropping_the_client_releases_every_route ... ok' "${RUNNER_TEMP}/h3-route.log"
grep -F 'a_refused_route_never_falls_back_to_a_direct_socket ... ok' "${RUNNER_TEMP}/h3-route.log"
cargo check --locked -p eggfetch-core --no-default-features --features http1
