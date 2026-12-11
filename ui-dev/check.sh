#!/usr/bin/env bash
# Parse every UI script as an ES module with node (like app/src/web.rs's test): one syntax error blacks out the app.
# Usage: bash ui-dev/check.sh   (from anywhere)
here="$(cd "$(dirname "$0")/.." && pwd)"
tmp="$(mktemp -d)"
fail=0
for f in "$here"/ui/*.js "$here"/ui-dev/*.js; do
  [ -e "$f" ] || continue
  name="$(basename "$f" .js)"
  cp "$f" "$tmp/$name.mjs"
  if node --check "$tmp/$name.mjs"; then echo "ok   $(basename "$f")"; else echo "FAIL $(basename "$f")"; fail=1; fi
done
rm -rf "$tmp"
exit $fail
