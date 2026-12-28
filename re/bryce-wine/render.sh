#!/bin/bash
# Render a Bryce scene with the user's own Bryce 3D under Wine, to compare vybe3d's renders with
# the original. Local only: the renders are Bryce output and must never be committed (they go in
# the git-ignored re/wine/).
#
#   re/bryce-wine/render.sh SCENE.br3 OUT.bmp [WIDTH]
#
# Needs wine, Xephyr and xdotool, and Bryce set up in re/wine/prefix (see README.md here).
# Bryce runs on its own nested X screen (Xephyr, display :2): GNOME on Wayland won't let xdotool
# drive windows on the real desktop. Every step waits for the window it expects and gives up,
# with a screenshot, if it doesn't appear, so keystrokes never land in the scene.
set -euo pipefail
scene=$(realpath "$1"); out=$(realpath -m "$2"); width=${3:-}
root=$(cd "$(dirname "$0")/../.." && pwd)
host_display=${DISPLAY:-:0}
export WINEPREFIX=$root/re/wine/prefix WINEDEBUG=-all DISPLAY=${BRYCE_DISPLAY:-:2}
# Longest a render may take, in seconds.
max_render=${BRYCE_MAX_RENDER:-1800}

winpath() { echo "Z:${1//\//\\}"; }
log() { echo "[$(date +%T)] $*" >&2; }
fail() {
  log "FAILED: $*"
  import -window root "${out%.*}.fail.png" 2>/dev/null && log "screen saved to ${out%.*}.fail.png"
  exit 1
}
# Bryce's CPU time so far, in jiffies (100 a second).
cpu() {
  local p; p=$(pgrep -nif 'bryce 3d.exe' || true)
  if [ -n "$p" ]; then awk '{print $14+$15}' "/proc/$p/stat" 2>/dev/null || echo 0; else echo 0; fi
}
# Waits (up to $1 s) until Bryce has used under 5% of a core for 3 s running.
wait_idle() {
  local last now quiet=0
  last=$(cpu)
  for _ in $(seq "$1"); do
    sleep 1; now=$(cpu)
    if [ $((now - last)) -le 5 ]; then quiet=$((quiet + 1)); else quiet=0; fi
    last=$now
    [ "$quiet" -ge 3 ] && return 0
  done
  return 1
}
# The id of a visible window of exactly this size (Bryce's own windows have no titles).
window_sized() {
  local w
  for w in $(xdotool search --onlyvisible --name '.*' 2>/dev/null); do
    xdotool getwindowgeometry "$w" 2>/dev/null | grep -q "Geometry: $1\$" && { echo "$w"; return 0; }
  done
  return 1
}
# Waits up to $2 s for a window of size $1; prints its id.
wait_window() {
  for _ in $(seq $(($2 * 4))); do window_sized "$1" && return 0; sleep 0.25; done
  return 1
}
position() { xdotool getwindowgeometry "$1" | awk '/Position/{split($2, p, ","); print p[1], p[2]}'; }

if ! xdpyinfo >/dev/null 2>&1; then
  # Xephyr is a window on the real desktop, holding the nested screen.
  DISPLAY=$host_display Xephyr "$DISPLAY" -screen 1280x960 -ac -title "Bryce (vybe3d comparison)" \
    >/dev/null 2>&1 &
  for _ in $(seq 20); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.5; done
  xdpyinfo >/dev/null 2>&1 || fail "Xephyr didn't start"
fi
rm -f "$out" "${out%.*}.fail.png"; mkdir -p "$(dirname "$out")"

log "opening $(basename "$scene")"
# Capped, so a runaway Bryce can't take the machine down.
(cd "$root/re/extracted/prog" && exec systemd-run --user --scope -q -p MemoryMax=3G \
  wine "Bryce 3D.exe" "$(winpath "$scene")") >/dev/null 2>&1 &
trap 'wineserver -k 2>/dev/null || true' EXIT
for _ in $(seq 60); do xdotool search --name '^Bryce 3D$' >/dev/null 2>&1 && break; sleep 1; done
xdotool search --name '^Bryce 3D$' >/dev/null 2>&1 || fail "Bryce's window didn't appear"
sleep 3
wait_idle 180 || fail "Bryce was still busy 3 minutes after opening the scene"

log "File → Render to Disk"
menu=""
for _ in 1 2 3; do
  # The menu bar shows while the pointer is over the top of the screen.
  xdotool mousemove 640 600; sleep 0.5; xdotool mousemove 200 3; sleep 1
  xdotool mousemove 14 36 click 1
  menu=$(wait_window 219x366 3) && break
  xdotool key Escape
done
[ -n "$menu" ] || fail "the File menu didn't open"
read -r mx my < <(position "$menu")
xdotool mousemove $((mx + 60)) $((my + 330)) click 1
dialog=$(wait_window 298x284 5) || fail "the Render to Disk dialog didn't open"
read -r dx dy < <(position "$dialog")
# The width field starts selected; the height follows the scene's aspect ratio.
if [ -n "$width" ]; then xdotool type "$width"; xdotool key Tab; sleep 0.5; fi
# The ✓ button (Return doesn't confirm this dialog).
xdotool mousemove $((dx + 251)) $((dy + 242)) click 1

save=""
for _ in $(seq 20); do save=$(xdotool search --onlyvisible --name '^Save As$' 2>/dev/null | head -1) && [ -n "$save" ] && break; sleep 0.25; done
[ -n "$save" ] || fail "the Save As window didn't open"
xdotool windowactivate --sync "$save" 2>/dev/null || true
xdotool type --delay 10 "$(winpath "$out")"; xdotool key Return
# It sometimes asks whether to replace the file; unanswered, the render comes out blank.
sleep 1.5
if xdotool search --onlyvisible --name "Save As" >/dev/null 2>&1; then xdotool key alt+y; sleep 1; fi

log "rendering"
start=$(date +%s)
for _ in $(seq 20); do [ -e "$out" ] && break; sleep 0.25; done
[ -e "$out" ] || fail "Bryce didn't start writing $out"
# Bryce writes the whole file up front and fills it in as it renders, so it's done when it
# goes idle.
sleep 2
wait_idle "$max_render" || fail "still rendering after ${max_render}s"
[ -s "$out" ] || fail "$out is empty"
log "done in $(( $(date +%s) - start ))s"
echo "$out"
