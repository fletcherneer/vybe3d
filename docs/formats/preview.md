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
