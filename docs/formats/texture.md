# `C3dTexture`: Deep Texture Editor procedural texture (work in progress)

Used by materials (`.mat`, `.obp`, `.br3`), sky clouds, and `.brt` texture presets. It is always 0x634 bytes on the CD (958 payloads checked). There is no decoder yet: this doc records the structure and the evidence while the field semantics are being worked out.

## Class chain and file layout
| Range | Writer | Content |
|---|---|---|
| 0x000–0x107 | @0x52ce00 | common object header (byte order, version, name), see `sky.md` |
| 0x108–0x1f3 | @0x5c4d00 | base texture block (0xEC): `u32 ver=1`, obj 0x160–0x1b4 copied (doubles at 0x114–0x12c, likely a 3-axis scale/offset), channel handles 0–3 at 0x164–0x170, obj 0x1b8 at 0x174 |
| 0x1f4–0x633 | @0x5a24d0 | texture block (0x440), see below |

Texture block (offsets relative to 0x1f4; `int` = a float in memory stored truncated, via `ftol`):
| Rel | Source (obj) | Notes |
|---|---|---|
| 0x00 | – | version 1 |
| 0x04–0x14 | 0x1d0–0x1e0 | 0x04 ∈ {1,2,3} = **component count** ("1 Component / 2 / 3"). 0x08 ∈ 0..7; 0x0c, 0x10 small enums; 0x14 bit flags |
| 0x18–0x2c | 0x1e4–0x1f8 | 6 ints (×3 pairs: 0x24/0x28/0x2c usually equal, e.g. 360) |
| 0x30–0x58 | 0x1fc–0x224 | 11 words: enums 0x30/0x34/0x40, floats 0x38/0x3c, packed colours 0x48–0x50 (0x00RRGGBB) |
| 0x5c | 0x228 | component A: 6-int struct (@0x5a28e0) |
| 0x74 | 0x240 | component A: 7-int struct (@0x5a2930) |
| 0x90 | 0x25c | component A: 4 words (enums + float scale) |
| 0xa0 | 0x26c | component A: 5 words (3 packed colours …) |
| 0xb4, 0x10c | 0x280, 0x2d8 | component A: two 22-word blocks of doubles, presumably 4×3 transform matrices (noise space / phase) |
| 0x164–0x168 | 0x330–0x334 | two enums |
| 0x16c–0x270 | 0x338–0x43f | component B: same six structs as A |
| 0x274 | 0x440 | 68-word block (@0x5a29c0): component C + combination settings, more colours and matrices |
| 0x384–0x3a4 | 0x550–0x574 | ints |
| 0x3a8 | 0x578 | another 22-word matrix block |
| 0x3fc–0x438 | 0x5d0–0x608 | 15 small enums (0..7): likely output routing (colour/alpha/bump per component) |
| 0x43c | – | channel handle 4 |

## Enumerations (from the editor UI resources in `prog/Data/dteditors.dat`, `menu` resources)
- **Noise type** (index → kernel function from the dispatch at @0x5af070): 0 Nothing (none) · 1 Sine @5aa880 · 2 Square @5aa910 · 3 Triangle @5aabd0 · 4 RND Discrete @5aaaa0 · 5 RND Linear @5ac850 · 6 RND Continuous @5ac460 · 7 RND Saw @5ab8b0 · 8 Vortex Noise @5aed40 · 9 Fractal @5acfb0 · 10 Turbulence @5ace90 · 11 Spots @5ad880 · 12 Fract Stone @5ad940 · 13 Triangles Discrete @5aaed0 · 14 Square Lines @5ab5d0 · 15 Sparse RND Paths @5ac310 · 16 RND Lines @5abde0 · 17 Waves @5adac0 · 18 Liquid @5ad120 · 19 Linear Sine @5aa5c0 · 20 Stucco Noise @5aaff0 · 21 Stone Cliff @5ab0d0 · 22 Multifractal @5ae810 · 23 Leopard @5ae5d0 · 24 Techno @5adee0 · 25 Distance Origin @5aa7d0 · 26 Time Random @5ac460 (same kernel as 6)
- **Noise dimension**: 1D, 2D, 3D noise.
- **Noise mode**: Standard, Irregular, More Irregular, Maximum, MultiFractal, With Rotation, Minimum, Multiply, Difference, Minimum90, Maximum90, Auto-phased, Displaced Max.
- **Filter** (parameters a, b, c): None, Quantize (Xa+b, c), SawWave(Xa+b), Sin(aX)+b, Abs(aX+b), (X pwr a)+b, Gaussian(a(X+b)), Clip aX+b, Xb+a(Altitude−Slope), X(a·Slope+b), X(a·Altitude+b), X(a·Orientation+b), Smooth Clip aX+b, Snow Puddles.
- **Colour space**: RGB, HLS. **Colour channel / interpolation**: None, Red or Hue, Green or Light, Blue or Saturation, Spline Interpol, Linear Interpol2, Linear Interpol3, Randomized, EarthMap, Banded, Perturbed, Interferences, Interpol+Interferences, Altitude, Spline with Snow, Slope, Orient.
- **Combination** (how components merge): Parallel, Combine, Average, Multiply, Maximum, Minimum, Add, Sub, Blend v1, Blend v2, Blend Slope, Blend Altitude, Blend Orientation, Fast Slope, Blend Random, Blend Min, Blend Max, Proc Blend, Difference.
- **Output type** per component: colour, alpha channel, bump map.
- **Preview shape**: sphere, cube, flat.

## Next steps
1. Decompile the 26 noise kernels and the evaluator @0x5a7180 (switches on noise type and filter). That gives the semantics of each component struct.
2. The noise primitives are exported from `Axiom.dll` (`CAmberMath::srgnoise_/urgnoise_/urunoise_/uiunoise_`, table `noise32_`). Reproduce them bit-for-bit so textures match Bryce.
3. Name every field, then write `vybe-formats::texture` with CD-wide tests.
