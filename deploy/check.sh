#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
echo '@@SC-PHASE lint'
deploy/check-stubs.sh
python3 deploy/licences.py
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
echo '@@SC-PHASE-PASSED lint'
echo '@@SC-PHASE compile'
cargo test --workspace --locked --no-run
echo '@@SC-PHASE-PASSED compile'
echo '@@SC-PHASE test'
# The tests build the example page themselves, as a program and as a component.
cargo test --workspace --locked --no-fail-fast
echo '@@SC-PHASE-PASSED test'
