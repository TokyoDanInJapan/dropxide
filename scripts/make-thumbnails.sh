#!/usr/bin/env bash
# Draw the pictures in the page's list of presets. Run it after changing a
# built-in preset. Needs a GPU and ImageMagick.
# Usage: scripts/make-thumbnails.sh [preset.milk ...]
set -euo pipefail
cd "$(dirname "$0")/.."
if (($# == 0)); then set -- web/presets/*.milk; fi
pictures=$(mktemp -d)
trap 'rm -rf "$pictures"' EXIT
cargo run --release -q -p milkdroxide-render --example snapshot -- "$pictures" 900 1280x720 "$@"
mkdir -p web/thumbnails
for picture in "$pictures"/*.png; do
  magick "$picture" -resize 320x180 -quality 82 "web/thumbnails/$(basename "$picture" .png).webp"
done
