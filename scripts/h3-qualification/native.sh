#!/usr/bin/env bash
set -e
fixture_dir="$(cd "$(dirname "$0")" && pwd)"
python -I "$fixture_dir/native-auto.py" optout target/release/eggfetch
python -I "$fixture_dir/native-auto.py" candidate target/release/eggfetch
