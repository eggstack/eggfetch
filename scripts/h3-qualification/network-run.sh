#!/usr/bin/env bash
set -e
fixture_dir="$(cd "$(dirname "$0")" && pwd)"
python -I "$FIXTURE/witness.py"
set -eu
if unshare -Urn true; then
  unshare -Urn bash -ec '
    ip link set lo up
    ip -4 addr flush dev lo
    test -z "$(ip -4 -o addr show)"
    test -z "$(ip -4 route show)"
    ip -6 -o addr show lo | grep -F "::1/128"
    python -I "$FIXTURE/v6.py"
  '
  echo "IPV6-ONLY NAMESPACE PASS"
else
  echo "IPV6-ONLY NAMESPACE UNAVAILABLE; NOT QUALIFIED"
  python -I "$FIXTURE/v6.py"
  echo "IPv6 loopback only, not an IPv6-only network claim"
fi
