#!/usr/bin/env bash
# Build and test the page, then publish it to Vercel. Needs `vercel login`, and
# CHROME as for check-web.mjs. Set VERCEL_SCOPE to choose a Vercel team.
# Usage: scripts/deploy.sh [vercel-project]
set -euo pipefail
cd "$(dirname "$0")/.."
project=${1:-milkdroxide}
scripts/build-web.sh
node scripts/check-web.mjs
# Send only the finished page. A folder outside the repository also keeps the
# details of the last commit from being sent.
site=$(mktemp -d)
trap 'rm -rf "$site"' EXIT
cp -r web/. LICENSE NOTICE "$site"
rm -f "$site/pkg/.gitignore"
vercel deploy ${VERCEL_SCOPE:+--scope "$VERCEL_SCOPE"} --cwd "$site" --project "$project" --create-if-missing --prod --yes
