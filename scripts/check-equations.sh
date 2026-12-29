#!/usr/bin/env bash
# Check that compiled equations give the same results as interpreted ones, and
# time both. Usage: scripts/check-equations.sh [--frames=60] <preset.milk>...
set -euo pipefail
[[ $# -gt 0 && ${*: -1} != --* ]] || { sed -n '3s/^# time both. //p' "$0" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
(
  cd "$root"
  cargo build --quiet --release --target wasm32-unknown-unknown -p milkdroxide-core --example equations
  [[ -x .tools/bin/wasm-bindgen ]] || { echo "Run scripts/build-web.sh first." >&2; exit 1; }
  .tools/bin/wasm-bindgen --target nodejs --no-typescript --out-dir target/equations \
    target/wasm32-unknown-unknown/release/examples/equations.wasm
)
node "$here/check-equations.mjs" "$@"
