# `rle2` preview images (`skyprevcimage`, `matprevcimage`, `objprevcimage`)

Decoder: `crates/vybe-formats/src/preview.rs`. It is verified on all 147 sky preset thumbnails and all 388 material preset thumbnails on the CD (Windows and Mac files alike): every stream decodes to exactly the expected pixel count and is consumed to the last byte.

These are the thumbnails Bryce renders and stores with each preset. They are useful twice over: as browser thumbnails, and as **ground truth** for our decoding and rendering. For example, every haze-free Atmosphere Off sky renders as exactly its decoded background colour.

## Layout
| Offset | Size | Field |
|---|---|---|
| 0x00 | 4 | magic `rle2` |
| 0x04 | 0x3c | zero in every CD file (it does not store the dimensions) |
| 0x40 | … | run-length stream, to the end of the resource |

**Run-length stream.** It is byte-oriented and does not depend on byte order. Read a count byte `n`:
- `n < 0x80`: repeat the next byte `n` times.
- `n ≥ 0x80`: copy the next `n − 0x80` bytes literally.

**Pixels.** It decodes to 4 planes of width × height bytes, row-major, top row first. The header does not give the size; it depends on the resource type and is constant across the CD:

| Resource | Size |
|---|---|
| `skyprevcimage` (sky presets) | 130 × 86 |
| `matprevcimage` (material presets: a sphere on a floor) | 96 × 96 |
| `objprevcimage` (object and terrain presets in `.obp`) | 96 × 96 |

The widths came from the autocorrelation of the first plane, the heights from the total ÷ 4 ÷ width.

| Plane | Content |
|---|---|
| 0 | mostly 0x00/0xff, outlining bright features (clouds, the sample sphere). Meaning unknown; kept as `mask` |
| 1 | red |
| 2 | green − red (mod 256) |
| 3 | blue − red (mod 256) |

We found the channel arrangement by reconstruction. Storing G and B as offsets from R is the only arrangement that yields smooth images, and it reproduces the decoded preset colours (e.g. a purple-dome, orange-cumulus preset).

## The scenes behind the material previews

**Thumbnails are 15-bit.** Every channel of all 121 standard-scene material thumbnails is one of
the 32 five-bit levels, so an exact render still differs from them by the rounding.

**The Materials Lab's scene**, read from memory under Wine (stopped in the ray's set-up
@0x5ed110 and the lighting @0x5e2680), in Bryce's coordinates and units:

| | |
|---|---|
| eye | (3.25, 1.25, -3.25), looking level towards (-1, 0, 1)/√2 |
| view | square, 48° (image plane half-width / distance = 0.4452) |
| sphere | centre (0, 1.26, 0), radius 1.25: three hit points less 1.25 × their normals all give this centre |
| ground | the plane y = 0, grey (0.498) |
| sun | towards (0.707, 0.707, 0): 45° up, from the viewer's **right**; white, intensity 1.1255 |
| sky | flags 0x3e000083: Soft Sky, haze and fog drawn, no clouds, no sky light |
| haze | white, amount 0.4; fog amount 0 |
| ambient | white, intensity 1 |
| shadows | stored value 0.1 (strength 0.9) |

The sky object's offsets in memory differ from its file's; its writer (vtable slot 11, @0x596620)
copies one to the other, which is how the values above were matched to fields.

`vybe_render::preview` builds this scene.

**The thumbnails saved with presets aren't from this scene**, so they aren't references.
The CD libraries' are lit from the left, with a larger sphere and a brighter ground (214 against
152). The installed libraries' (`prog/Presets`) have the lab's light but a much closer view.
The references are instead the lab's own picture of each installed preset, captured from the
user's program (`re/bryce-wine/materials.sh`, `refs materials` in `docs/testing.md`).
