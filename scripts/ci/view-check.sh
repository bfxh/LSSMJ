#!/usr/bin/env bash
# D-03 view/display crates gate. Independent from conv-core's rust-check.sh.
# Runs each crate with its own manifest/lockfile; no workspace assumptions.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATES=(
  "lssmj-view"
  "lssmj-view-cpu"
  "lssmj-view-wgpu"
  "lssmj-input"
  "lssmj-surface"
)

for crate in "${CRATES[@]}"; do
  manifest="$ROOT/crates/$crate/Cargo.toml"
  echo "== $crate: fmt =="
  cargo fmt --manifest-path "$manifest" --all -- --check
  echo "== $crate: clippy =="
  cargo clippy --manifest-path "$manifest" --locked --all-targets -- -D warnings
  echo "== $crate: test =="
  cargo test --manifest-path "$manifest" --locked
done

echo "view-check: ALL GATES PASS (surface example is compiled by clippy, not run here)"
