#!/usr/bin/env bash
set -e
fixture_dir="$(cd "$(dirname "$0")" && pwd)"
if ! strace -f -e trace=socket -o "$FIXTURE/v6.trace" "$FIXTURE/denyv4" python -I -X faulthandler -u "$FIXTURE/v6.py"; then
  cat "$FIXTURE/v6.trace"
  exit 1
fi
grep -E 'socket\(AF_INET, SOCK_(DGRAM|STREAM).*EACCES' "$FIXTURE/v6.trace"
if grep -E 'socket\(AF_INET,.* = [0-9]+' "$FIXTURE/v6.trace"; then exit 1; fi
grep -E 'socket\(AF_INET6, SOCK_DGRAM.* = [0-9]+' "$FIXTURE/v6.trace"
echo "IPV4 SOCKET DENIAL PROCESS PASS (not IPv6-only network namespace)"
