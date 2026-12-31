#!/usr/bin/env bash
# Build and test the page, then publish it to Cloudflare. Needs `wrangler login`,
# and CHROME as for check-web.mjs. wrangler.jsonc sets the address.
# --built publishes web/ as it is. GitHub uses it for the page that it has just
# tested.
# Usage: scripts/deploy.sh [--built] [wrangler-option...]
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == --built ]]; then
  shift
  [[ -s web/pkg/milkdroxide_web_bg.wasm ]] || { echo "web/pkg has no built page" >&2; exit 1; }
else
  scripts/build-web.sh
  node scripts/check-web.mjs
fi
# Send only the finished page.
site=$(mktemp -d)
trap 'rm -rf "$site"' EXIT
cp -r web/. LICENSE NOTICE "$site"
rm -f "$site/pkg/.gitignore"
wrangler deploy --config wrangler.jsonc --assets "$site" "$@"
