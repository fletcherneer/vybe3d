# `C3dBaseMaterial` — materials (`.mat`, and inside `.obp`/`.br3`)

Decoder: `crates/vybe-formats/src/material.rs`. Verified on every material on the CD: the 748
presets in its 36 `.mat` libraries (the 13 Bryce installs hold 388; a few presets inside them
were saved on a Mac and are big-endian) and the 4450 materials stored with objects and scenes
(`.obp`, `.br3`). All are version 1, every texture reference resolves to a resource in the same
file, and every preset has a preview.

## Presets
A `.mat` library holds, per preset, resources sharing one id:

| Type | Content |
|---|---|
| `C3dBaseMaterial` | the material, 976 bytes (below) |
| `CPresetDescr` | the preset name, NUL-terminated (a few are empty, or end in a tab; the material's own name in the object header stands in) |
| `matprevcimage` | Bryce's own render of the material on a sphere: an `rle2` preview, 96 × 96 (`preview.md`) |
| `C3dTexture` / `CPictTexture` | textures the material uses (procedural, `texture.md`; picture), under their own ids |

## Class
The vtable is at @0x6296f8 (slot 6 @0x56d690 returns the class name). Slot 10 (@0x563e60) is
the reader, slot 16 (@0x566cf0) the animation-channel switch. The channel names come from the
`Mat_e*` string-pointer table at @0x629578, in channel order.

## Layout
The common object header (0x108 bytes, `sky.md`), then a 0x2c8-byte material block. Offsets
below are in 4-byte words from the start of that block (byte offset = 0x108 + 4 × word). Mac
files store every word big-endian.

| Word | Content |
|---|---|
| 0 | version, 1 |
| 1 | flags, channel 13 `MatFlags`. Bits 0x700 select a volume mode: when none is set, the reader resets the volume density value to 0 and edge, sharpness and quality to 0, 1 and 0.75 (@0x563e60; many files hold garbage there) |
| 2–71 | five **colour channels**, 14 words each (channels 0–4) |
| 72–151 | eight **value channels**, 10 words each (channels 5–12) |
| 152–154 | volume colour, RGB f32 (channel 14 `VolC`) |
| 155 | refraction index, f32 (channel 15): 0 to 2.55 on the CD, 1.33 on the waters, 1.52 on many glasses |
| 156–158 | volume edge, sharpness, quality, f32 (channels 16–18), 0 to 3 on the CD |
| 159–177 | 19 words, one per channel, zero in every CD file |

The reader copies all of these into the object (colour channel *c* at object offset
0x168 + 0x2c·c, value channel *v* at 0x244 + 0x1c·v, then 0x324 flags, 0x328 onwards the
volume words) and byte-swaps each by its width.

### A channel
Both kinds start the same way:

| Word | Content |
|---|---|
| 0–5 | texture slots: three (tag, resource id) pairs. The tag is the four characters `brtx` (a procedural `C3dTexture`) or `pctx` (a picture `CPictTexture`), stored as one word; an empty slot is (0, 0) |
| 6 | source of the channel's value (below) |

Then a colour channel has **words 7–9: its colour**, RGB f32 0..1, and four more words that
hold leftover memory in the CD files (not decoded). A value channel has **word 7: its value**,
f32 (0..1 on the CD, bump −1..1), and two more words, leftovers as well, except that bump's
word 8 is 2 in every file.

**Source** (word 6), found by matching it against which slots are filled across all CD
materials:

| Value | Meaning | Slots filled |
|---|---|---|
| 0 | the channel's own colour or value | none (or a leftover A) |
| 0x10000000 | driven by texture column A | A |
| 0x20000000 | … column B | A (holds that texture) |
| 0x40000000 | … column C | A |
| 0x80000000 | … column D | A |
| 2 | a blend of two textures | A, B |
| 4 | a blend of three textures | A, B, C |

### Channels
Their order and names (from the `Mat_e*` table), with what the Material Lab calls them:

| # | Name | Kind |
|---|---|---|
| 0 | `DiffuseC` | diffuse colour |
| 1 | `AmbientC` | ambient colour |
| 2 | `SpecularC` | specular colour |
| 3 | `SpecExp` | specular halo colour |
| 4 | `TransC` | transparent colour |
| 5 | `Diffuse` | diffusion |
| 6 | `Ambient` | ambience |
| 7 | `Specular` | specularity |
| 8 | `Trans` | transparency |
| 9 | `Reflect` | reflection |
| 10 | `Bump` | bump height |
| 11 | `Metallic` | metallicity |
| 12 | `HTDensity` | volume base density |
| 13 | `MatFlags` | flags (word 1) |
| 14 | `VolC` | volume colour; for surfaces too, it tints what's inside (shading.md) |
| 15 | `Refract` | refraction |
| 16–18 | `HTEdge`, `HTSharp`, `HTQuality` | volume edge, sharpness, quality |

Bryce's default material, as stored on the CD's untouched objects (named "Material"): diffuse
colour grey 0.5, ambient and specular colours white, halo colour 0.8 grey, diffusion 1,
ambience 0.2, everything else 0, refraction 1.

Examples from the CD: Polished Gold has diffuse colour (0.80, 0.68, 0.14), specularity,
reflection and metallicity 1, diffusion 0; Flat White has diffusion 1, ambience 0.196.

## Open questions
- The flag bits besides the volume mode (0x40 is set on most presets, 0x8 on many).
- How a two- or three-texture blend combines its textures.
- The leftover words: whether any are meaningful in files written by other versions.
