#!/usr/bin/env bash
# Build the browser version into web/pkg.
set -euo pipefail
cd "$(dirname "$0")/.."
# keep this computer's folder names out of the published program
paths="\"--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo\", \"--remap-path-prefix=$PWD=milkdroxide\""
cargo build --release --target wasm32-unknown-unknown -p milkdroxide-web \
  --config "target.wasm32-unknown-unknown.rustflags=[$paths]"
version=$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/version = "\(.*\)"/\1/p')
if ! .tools/bin/wasm-bindgen --version 2>/dev/null | grep -qwF -- "$version"; then
  cargo install wasm-bindgen-cli --version "$version" --root .tools --locked
fi
.tools/bin/wasm-bindgen --target web --no-typescript --out-dir web/pkg \
  target/wasm32-unknown-unknown/release/milkdroxide_web.wasm
