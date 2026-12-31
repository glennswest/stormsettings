#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
deploy/check-stubs.sh
python3 deploy/licences.py
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
