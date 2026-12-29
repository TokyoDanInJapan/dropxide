#!/usr/bin/env bash
# Measure how much of the code `cargo test` runs. Fails below 95% of lines.
#
# Usage: scripts/coverage.sh           a table, and the lines that never ran
#        scripts/coverage.sh --html    a page to browse, in target/llvm-cov/html
#
# The table leaves out code that runs only in a browser: crates/web and
# crates/core/src/machine.rs. check-web.mjs and check-equations.sh test those.
set -euo pipefail
cd "$(dirname "$0")/.."
version=0.9.4
if ! .tools/bin/cargo-llvm-cov llvm-cov --version 2>/dev/null | grep -qwF -- "$version"; then
  cargo install cargo-llvm-cov --version "$version" --root .tools --locked
fi
rustup component add llvm-tools 2>/dev/null
report=(--show-missing-lines)
[[ ${1:-} == --html ]] && report=(--html)
PATH="$PWD/.tools/bin:$PATH" cargo llvm-cov --workspace --exclude milkdroxide-web \
  --fail-under-lines 95 "${report[@]}"
