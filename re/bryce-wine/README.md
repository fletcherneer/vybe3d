# Rendering with the original, for comparison

These scripts drive your own installed copy of Bryce 3D under Wine, so vybe3d's renders can be
checked against the original's. Everything they produce is Bryce output: it stays in the
git-ignored `re/bench/references/` and is never committed. Tests that use it skip when it isn't there.

## Setup (once)
Needs `wine` (with 32-bit support), `Xephyr` and `xdotool`. With the CD extracted to
`re/extracted/` (`make extract`):

```sh
export WINEPREFIX=$PWD/re/wine/prefix WINEARCH=win32
wineboot -i
# The CD as drive E:, a CD drive with the disc's label. (Wine claims D: for any disc image that's
# attached, so use another letter.)
ln -sfn "$PWD/re/extracted/cd" "$WINEPREFIX/dosdevices/e:"
echo Bryce3DCD > re/extracted/cd/.windows-label
wine reg add 'HKLM\Software\Wine\Drives' /v e: /d cdrom /f
# Start it once by hand and enter your product key when asked.
(cd re/extracted/prog && wine "Bryce 3D.exe")
```

## Use
- `re/bryce-wine/render.sh SCENE.br3 OUT.bmp [WIDTH]` renders one scene through File → Render
  to Disk.
- `make bench ARGS="refs render"` renders every CD scene that has no reference yet and adds it to
  the reference library (`docs/testing.md`).
- `make bench ARGS="refs materials"` captures the Materials Lab's own picture of every installed
  material preset with `re/bryce-wine/materials.sh`: it applies each in the preset browser and
  takes the preview. About an hour for 388 presets; stopped, it carries on where it was. Don't
  use the Bryce window meanwhile.

Bryce runs on a nested X screen (Xephyr, display `:2`), shown as a window on your desktop: GNOME
on Wayland won't let xdotool drive windows on the real desktop. The script waits for each window
it expects (Bryce idle after loading, the File menu, the Render to Disk dialog, Save As) and stops
with a screenshot (`OUT.fail.png`) if one doesn't appear, so keystrokes never land in the scene.
Bryce is capped at 3 GB of memory. It renders on one core: a 640×480 sample scene takes 10–30 s.

Renders are repeatable: the same scene renders to the same pixels every time.
