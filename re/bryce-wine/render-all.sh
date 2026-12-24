#!/bin/bash
# Render every .br3 scene on the CD with the user's own Bryce (see render.sh), into the git-ignored
# re/wine/renders/scenes/. Scenes that already have a render are skipped; failures are listed at
# the end, each with a screenshot beside it.
#
#   re/bryce-wine/render-all.sh [WIDTH]
set -uo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
width=${1:-640}
outdir=$root/re/wine/renders/scenes
cd "$root/re/extracted/cd"
failed=()
while IFS= read -r -d '' scene; do
  name=${scene%.br3}; name=${name//\//__}
  out=$outdir/$name.bmp
  [ -s "$out" ] && continue
  timeout 600 "$root/re/bryce-wine/render.sh" "$scene" "$out" "$width" >/dev/null || failed+=("$scene")
done < <(find . -iname '*.br3' -printf '%P\0' | sort -z)
echo "rendered: $(find "$outdir" -name '*.bmp' | wc -l), failed: ${#failed[@]}"
printf '  %s\n' "${failed[@]}"
