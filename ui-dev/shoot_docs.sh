#!/usr/bin/env bash
# The README screenshots (docs/*.png): the harness with a made-up game scene as the phone screenshot.
# Needs the harness served from the repo root:  python -m http.server 8792 --bind 127.0.0.1
# The scene is copied to ui\shot.png only while this runs (the app never ships it: web.rs embeds a fixed list).
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"
scene="$(mktemp -d)/scene.png"
python "$here/make_scene.py" "$scene" >/dev/null || exit 1
cp "$scene" "$root/ui/shot.png"
trap 'rm -f "$root/ui/shot.png"' EXIT
mkdir -p "$root/docs"
shot() {
  rm -f "$here/shots/$1.png"
  PK_PORT=${PK_PORT:-8792} bash "$here/shoot.sh" "$1" "$2&shot=1" 1600,900 >/dev/null 2>&1
  for _ in $(seq 1 40); do [ -s "$here/shots/$1.png" ] && break; sleep 0.5; done  # Edge writes the file after it exits
  sleep 1
  mv -f "$here/shots/$1.png" "$root/docs/$1.png" && echo "docs/$1.png"
}
shot play "tab=live&news=0"
shot aim "tab=aim&news=0"
shot camera "tab=camera&news=0&scroll=480"
shot phone "tab=touch&news=0"
shot edit "edit=1&news=0"
shot xray "tab=xray&news=0"
