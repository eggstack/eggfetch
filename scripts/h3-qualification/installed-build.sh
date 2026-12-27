#!/usr/bin/env bash
set -e
fixture_dir="$(cd "$(dirname "$0")" && pwd)"
cargo build --locked --release -p eggfetch-cli --bin eggfetch
python -m pip install 'maturin>=1.9,<2' 'aioquic==1.3.0'
(cd crates/eggfetch-python && maturin build --locked --release --interpreter python --out ../../stock-wheel)
python -m pip install stock-wheel/*.whl
python -I scripts/qualify-http3-artifacts.py target/release/eggfetch
