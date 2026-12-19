#!/usr/bin/env bash
# Copy the Tiny Notes sample into a fresh, disposable folder you can point a
# Bench slot at. Never touches an existing folder.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
web=0
if [ "${1:-}" = "--web" ]; then web=1; shift; fi
dest="${1:-$HOME/BenchSamples/tiny-notes-$(date +%Y%m%d-%H%M%S)}"
if [ -e "$dest" ]; then
  echo "Refusing to overwrite existing path: $dest" >&2
  exit 1
fi
mkdir -p "$dest"
cp -R "$here/sample-project/template/." "$dest/"
if [ $web = 1 ]; then
  # Optional browser-test setup: Playwright via the installed Google Chrome.
  cp -R "$here/sample-project/web/." "$dest/"
  (cd "$dest" && node -e '
    const p = require("./package.json");
    p.scripts["test:e2e"] = "playwright test";
    p.devDependencies = { "@playwright/test": "1.66.1" };
    require("fs").writeFileSync("package.json", JSON.stringify(p, null, 2) + "\n");' \
   && printf '%s\n' "node_modules" "test-results" "playwright-report" > .gitignore \
   && npm install --no-audit --no-fund --prefer-offline >/dev/null \
   && printf '%s\n' "- Browser tests: \`npm run test:e2e\` (Playwright, uses installed Google Chrome, starts the server itself on port 4199)" >> AGENTS.md)
fi
(
  cd "$dest"
  git init -q
  git add -A
  git -c user.name="Bench sample" -c user.email="sample@bench.invalid" commit -qm "Tiny Notes sample"
)
echo "Sample project ready: $dest"
echo "In Bench, click an empty room and choose that folder."
