#!/usr/bin/env bash
# Screenshot the harness with headless Edge (its own throwaway profile, never your own Edge profile).
# Needs the harness served first, from the repo root:  python -m http.server 8791 --bind 127.0.0.1
# Usage: bash ui-dev/shoot.sh <name> "<query>" [width,height]     -> ui-dev/shots/<name>.png
#        bash ui-dev/shoot.sh --dom "<query>"                      -> prints the page text after load (error check)
here="$(cd "$(dirname "$0")" && pwd)"
edge="/c/Program Files (x86)/Microsoft/Edge/Application/msedge.exe"
prof="$(mktemp -d)"
url="http://127.0.0.1:${PK_PORT:-8791}/ui-dev/index.html"
common=(--headless=new --disable-gpu --no-first-run --hide-scrollbars --user-data-dir="$(cygpath -w "$prof")" --virtual-time-budget=${PK_WAIT:-5000})
if [ "$1" = "--dom" ]; then
  "$edge" "${common[@]}" --dump-dom "$url?$2" 2>/dev/null
else
  mkdir -p "$here/shots"
  "$edge" "${common[@]}" --window-size="${3:-1574,866}" --screenshot="$(cygpath -w "$here/shots/$1.png")" "$url?$2" 2>/dev/null
  echo "shots/$1.png"
fi
rm -rf "$prof"
