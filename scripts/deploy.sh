#!/usr/bin/env bash
# Build and test the page, then publish it to Vercel. Needs `vercel login`, and
# CHROME as for check-web.mjs. Set VERCEL_SCOPE to choose a Vercel team.
# --built publishes web/ as it is. GitHub uses it for the page that it has just
# tested. It never makes a new project, in case the token is for another team.
# Usage: scripts/deploy.sh [--built] [vercel-project]
set -euo pipefail
cd "$(dirname "$0")/.."
new=(--create-if-missing)
if [[ ${1:-} == --built ]]; then
  shift
  new=()
  [[ -s web/pkg/milkdroxide_web_bg.wasm ]] || { echo "web/pkg has no built page" >&2; exit 1; }
else
  scripts/build-web.sh
  node scripts/check-web.mjs
fi
project=${1:-milkdroxide}
# Send only the finished page. A folder outside the repository also keeps the
# details of the last commit from being sent.
site=$(mktemp -d)
trap 'rm -rf "$site"' EXIT
cp -r web/. LICENSE NOTICE "$site"
rm -f "$site/pkg/.gitignore"
vercel deploy ${VERCEL_SCOPE:+--scope "$VERCEL_SCOPE"} --cwd "$site" --project "$project" "${new[@]}" --prod --yes
