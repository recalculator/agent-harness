#!/usr/bin/env bash
# Copy the Tiny Notes sample into a fresh, disposable folder you can point a
# Bench slot at. Never touches an existing folder.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
dest="${1:-$HOME/BenchSamples/tiny-notes-$(date +%Y%m%d-%H%M%S)}"
if [ -e "$dest" ]; then
  echo "Refusing to overwrite existing path: $dest" >&2
  exit 1
fi
mkdir -p "$dest"
cp -R "$here/sample-project/template/." "$dest/"
(
  cd "$dest"
  git init -q
  git add -A
  git -c user.name="Bench sample" -c user.email="sample@bench.invalid" commit -qm "Tiny Notes sample"
)
echo "Sample project ready: $dest"
echo "In Bench, click an empty room and choose that folder."
