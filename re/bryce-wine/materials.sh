#!/bin/bash
# Capture the Materials Lab preview of installed material presets from the user's own Bryce 3D
# under Wine: the original's own render of each, in the scene docs/formats/preview.md describes.
# Local only: the pictures are Bryce output and must never be committed.
#
#   re/bryce-wine/materials.sh OUTDIR ROW:COUNT|ROW@N...
#
# ROW is a library's place in the preset browser's list (0 = the first), COUNT how many presets it
# holds; ROW@N captures preset N alone. `make bench ARGS="refs materials"` works them out. For preset N of ROW it writes
# OUTDIR/ROW_N-browse.png (the browser's thumbnail, which says which preset it is) and
# OUTDIR/ROW_N-lab.png (the render). Pairs already there are skipped. Don't use the Bryce window
# while this runs.
set -euo pipefail
out=$(realpath -m "$1"); shift
root=$(cd "$(dirname "$0")/../.." && pwd)
host_display=${DISPLAY:-:0}
export WINEPREFIX=$root/re/wine/prefix WINEDEBUG=-all DISPLAY=${BRYCE_DISPLAY:-:2}
mkdir -p "$out"

fail() {
  echo "FAILED: $*" >&2
  import -window root "$out/fail.png" 2>/dev/null && echo "screen saved to $out/fail.png" >&2
  exit 1
}
# Pointing first and pressing a moment later: Bryce misses a click that arrives with the pointer.
click() { xdotool mousemove "$1" "$2"; sleep 0.2; xdotool mousedown 1; sleep 0.1; xdotool mouseup 1; }
pixel() { import -window root -crop "1x1+$1+$2" -depth 8 rgb:- | od -An -tx1 | tr -d ' \n'; }
grab() { import -window root -crop 96x96+"$1" +repage -depth 8 "png24:$2"; }
browser_open() { [ "$(pixel 840 300)" = ffffff ]; }
grid() { import -window root -crop 300x250+580+400 rgb:- | md5sum; }

# Moves the browser's list on by exactly one preset. The press must be instant: held, the arrow
# repeats. Bryce can be too busy to notice one, so press again if the list hasn't moved.
scroll() {
  local before; before=$(grid)
  xdotool mousemove 851 633; sleep 0.2
  for _ in 1 2 3; do
    xdotool click 1
    for _ in $(seq 12); do
      sleep 0.25
      [ "$(grid)" = "$before" ] || return 0
    done
  done
  return 1
}

xephyr=""
cleanup() {
  wineserver -k 2>/dev/null || true
  [ -z "$xephyr" ] || kill "$xephyr" 2>/dev/null || true
}
trap cleanup EXIT
wineserver -k 2>/dev/null || true
if ! xdpyinfo >/dev/null 2>&1; then
  DISPLAY=$host_display Xephyr "$DISPLAY" -screen 1280x960 -ac -title "Bryce (capturing references)" \
    >/dev/null 2>&1 &
  xephyr=$!
  for _ in $(seq 20); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.5; done
  xdpyinfo >/dev/null 2>&1 || fail "Xephyr didn't start"
fi
(cd "$root/re/extracted/prog" && exec systemd-run --user --scope -q -p MemoryMax=3G \
  wine "Bryce 3D.exe") >/dev/null 2>&1 &
for _ in $(seq 60); do xdotool search --name '^Bryce 3D$' >/dev/null 2>&1 && break; sleep 1; done
xdotool search --name '^Bryce 3D$' >/dev/null 2>&1 || fail "Bryce's window didn't appear"
sleep 8
click 616 322; sleep 2 # create a sphere
click 767 622; sleep 4 # its M: the Materials Lab

# Waits until the preview has stopped changing for 2 s.
settle() {
  local last="" now quiet=0
  for _ in $(seq 120); do
    sleep 0.5
    now=$(import -window root -crop 96x96+360+312 rgb:- | md5sum)
    if [ "$now" = "$last" ]; then quiet=$((quiet + 1)); else quiet=0; fi
    last=$now
    [ "$quiet" -ge 4 ] && return 0
  done
  return 1
}

for spec in "$@"; do
  if [[ $spec == *@* ]]; then
    row=${spec%@*} first=${spec#*@} last=${spec#*@}
  else
    row=${spec%:*} first=0 last=$((${spec#*:} - 1))
  fi
  for n in $(seq "$first" "$last"); do
    name=$out/${row}_$n
    [ -s "$name-lab.png" ] && continue
    click 461 321; sleep 1 # the preset browser
    browser_open || fail "the preset browser didn't open"
    click 560 $((422 + 16 * row)); sleep 0.7
    # 29 to a page; the arrow moves the list on by one.
    cell=$n
    if [ "$n" -gt 28 ]; then
      for _ in $(seq $((n - 28))); do scroll || fail "the preset list didn't scroll"; done
      cell=28
    fi
    click $((609 + 48 * (cell % 6))) $((431 + 47 * (cell / 6))); sleep 0.8
    xdotool mousemove 900 250; sleep 0.3
    grab 484+305 "$name-browse.png"
    # Accept. Bryce can be too busy to notice, so ask until the browser has gone.
    for _ in 1 2 3 4 5 6; do
      click 869 665; sleep 1
      browser_open || break
    done
    ! browser_open || fail "the preset browser didn't close"
    settle || echo "preset $row:$n never settled" >&2
    grab 360+312 "$name-lab.png"
    echo "$row:$n"
  done
done
