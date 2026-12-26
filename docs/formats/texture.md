# `C3dTexture`: Deep Texture Editor procedural texture

Used by materials (`.mat`, `.obp`, `.br3`), sky clouds and the `.brt` texture presets. On the CD it is always 0x634 bytes (958 payloads checked). Decoder: `vybe_formats::texture`. Evaluator: `vybe_materials::texture`.

A texture has one to three **components**. Each component turns a 3D point into a value (0..1) using a noise kernel, an octave mode and a filter. Optionally it also maps that value to a colour and produces a bump gradient. The components are then **combined** (A with B, then the result with C) and **finished** (an optional global filter and colour map). The result is a colour, a value (alpha) and a bump gradient. Each material channel picks one of them.

## Class chain and file layout
| Range | Writer | Content |
|---|---|---|
| 0x000–0x107 | @0x52ce00 | common object header (byte order, version, name), see `sky.md` |
| 0x108–0x1f3 | @0x5c4d00 | base texture block: mapping |
| 0x1f4–0x633 | @0x5a24d0 | texture block (0x440): components, combination, finishing |

The texture block reader is @0x5a1120. In memory the block lives at object offset 0x1d0. Ints in the file are floats in memory, truncated by `ftol` on save and converted back on load.

### Base block (0x108)
| Offset | Type | Meaning |
|---|---|---|
| 0x108 | u32 | version 1 |
| 0x10c | u32 | mapping mode (1 on 262 of the 391 material textures). Names, in order, from the editor's `mapm` menu in `prog/Data/materialcomposer.dat`: 0 Object Space, 1 World Space, 2 Parametric, 3 Parametric Scaled, 4 World Top, 5 Spherical, 6 Cylindrical, 7 Reflection Map, 8 Random, 9 Object Top, 10 Object Front. How Bryce scales each space is not decoded yet (see "Mapping scale" below) |
| 0x110 | u32 | flag (almost always 0) |
| 0x114 | f64×3 | scale per axis (0.125–1 is typical; 0 when unused) |
| 0x12c | f64×6 | further transform values (all 0 on the CD apart from noise) |
| 0x15c | f64 | 1.0 on most textures |
| 0x164–0x170 | u32×4 | runtime channel handles (ignored) |

### Texture block (offsets are **words** from 0x1f4, so byte = 0x1f4 + 4·w)
| Word | Meaning |
|---|---|
| 0 | version 1 |
| 1 | component count, 1–3 |
| 2 | outputs the texture produces: bit 0 alpha, bit 1 colour, bit 2 bump |
| 3 | how A and B combine (combination enum below) |
| 4 | how (A+B) and C combine |
| 5 | an enum (0–30) |
| 6–11 | six ints (floats in memory): three pairs, usually (20, 20, 20) or (360, 360, 360) |
| 12–15 | final filter: kind, n, a (f32), b (f32), as in the component filter |
| 16–20 | final colour map: mode, a word, three colours (as in the component map) |
| 0x15 | component A, 0x44 words (below) |
| 0x59 | component B |
| 0x9d | component C |
| 0xe1 | runtime output colour; 0xe2–0xe9 runtime gradient and value (ignored) |
| 0xea–0xff | runtime matrix block (ignored) |
| 0x100, 0x102, 0x104 | A+B combination: colour, bump and alpha sub-modes (params 6–8 of @0x5a7180) |
| 0x101, 0x103, 0x105 | (A+B)+C combination: colour, bump and alpha sub-modes |
| 0x106 | finishing mode, 0–5 (@0x5a7e50) |
| 0x107 | colour space: 0/4 = RGB, 1 and 2 = HLS conversions (@0x5cbb40 / @0x5cbd60) |
| 0x108 | runtime OR of the components' bump flags (ignored) |
| 0x10f | channel handle |

### Component (0x44 words; k = word in the component)
| k | Meaning |
|---|---|
| 0 | outputs: bit 0 alpha, bit 1 colour, bit 2 bump |
| 1 | bump output setting (meaningful when bit 2 of k0 is set) |
| 2 | packed noise word: `dims = w & 3` (0 = 1D, 1 = 2D, 2 = 3D), `kernel = (w >> 2) & 0x3f`, `detail = (w >> 8) % 10`, `mode = (w >> 8) / 10` (@0x5b05c0) |
| 3, 4 | angles a, b in degrees (ints) |
| 5, 6, 7 | scales s0, s1, s2 (ints) |
| 8 | phase noise word (packed like k2) |
| 9 | phase amplitude (int; ×0.1 when used) |
| 10, 11 | phase angles (degrees) |
| 12–14 | phase scales (degrees: ×1/360) |
| 15–18 | filter: kind (u32), n (i32), a (f32), b (f32) |
| 19 | colour-map mode |
| 20 | colour-map word (0 on the CD's simple maps) |
| 21–23 | three colours, `0x00RRGGBB` |
| 24–41 | the noise matrix, 9 f64 (derived, recomputed on load) |
| 42–45 | runtime: kernel, mode wrapper, detail, dims |
| 46–63 | the phase matrix, 9 f64 (derived) |
| 64–67 | runtime: phase kernel, wrapper, detail, dims |

**Noise matrix** (@0x5b06e0). With a, b in radians, row 0 = s0·(cos a, sin a·cos b, −sin a·sin b), row 1 = s1·(−sin a, cos a·cos b, cos a·sin b), row 2 = s2·(0, sin b, cos b). The point used by the kernel is `M·p`. The CD test recomputes it and compares it with the stored copy.

**Phase matrix** (@0x5b07e0): the same construction with a = k10 + 90°, b = k11 and scales k12–14 / 360.

## Evaluation (@0x5a8170)
For a point p (texture space):
1. Each component transforms p by its matrix (@0x5a60b0). For bump, it also makes three points offset by −0.001 × each matrix column.
2. **Phase** (@0x5a5830). If the amplitude is non-zero and a phase kernel is set, let q = P·p (the phase matrix). Then x += amp·N(q), y += amp·N(q.y, q.z, q.x) when dims ≥ 1, and z += amp·N(q.z, q.x, q.y) when dims = 2. Here N is the phase kernel run through its own mode wrapper, with amp = k9·0.1.
3. value = filter(mode(kernel, M·p, dims, detail)) (@0x5a68a0).
4. **Bump**: g = (v(px) − v, v(py) − v, v(pz) − v) / √(0.5/(detail+1) + |…|²).
5. If component A has the colour bit, its colour is map(value).
6. Combine A with B (@0x5a7180) using word 3 and words 0x100/0x102/0x104, then C with words 4 and 0x101/0x103/0x105.
7. If bit 0 of the finishing mode (word 0x106) is set, the final filter (words 12–15) is applied to the value. Then the finishing mode runs (@0x5a7e50).
8. Colour space: when word 2 has the colour bit, mode 2 converts the colour from HLS and mode 1 converts it to HLS.

### Lattice noise (@0x5ac460 RND Continuous, @0x5ac850 RND Linear)
Both use a 256-entry integer permutation `P` (0..255), and `floor(x) = trunc(x) − (x < 0)`. The 1D value at integer i is `P[(P[i & 255] + (i >> 8)) & 255]`. In 2D and 3D, the hash of one axis is added to the next coordinate before the lookup, and the `+1` corner is the next table entry (`P[(h + 1) & 255]`). The corners are blended with `s(f) = 3f² − 2f³` (Continuous) or linearly (Linear), and the result is divided by 255.

`P` is not computed: a start-up routine (@0x5a87c0) writes it entry by entry with immediate stores to 0x637508. Like the CMath seed, it is MetaTools data: `vybe_formats::pe::bryce_texture_tables` reads those stores from the user's own `Bryce 3D.exe`, and checks that they form a permutation. The same routine stores the Waves kernel's 18 centre coordinates (three arrays of six f64 at 0x6372c8, 0x6372f8 and 0x637328).

### Kernels (dispatch @0x5af070; input x, y, z and dims)
| # | Name | Function | Behaviour |
|---|---|---|---|
| 0 | Nothing | – | no kernel: the mode returns 0.5 |
| 1 | Sine | @5aa880 | (1 − sin x)/2; 2D: product of x and y terms /4; 3D: three terms /8 |
| 2 | Square | @5aa910 | per axis, i = trunc(512·x); phase = i mod 3217 (3216 − (−i mod 3217) for i < 0); the axis is high when phase < 1608 (a square wave of period about 2π). 1D: 1 where x is high. 2D, 3D: 1 where an even number of axes are high, else 0 |
| 3 | Triangle | @5aabd0 | not decoded yet |
| 4 | RND Discrete | @5aaaa0 | not decoded yet |
| 5 | RND Linear | @5ac850 | lattice noise, linear blend |
| 6, 26 | RND Continuous, Time Random | @5ac460 | lattice noise, smooth blend |
| 7 | RND Saw | @5ab8b0 | not decoded yet |
| 8 | Vortex | @5aed40 | not decoded yet |
| 9 | Fractal | @5acfb0 | four RND Continuous octaves on rotated, scaled axes: n(2p)/15 + 2/15·n(R₁p) + 4/15·n(R₂p, z/2) + 8/15·n(R₃p, z/4). R₁ rotates by −60°; R₂ is ×0.5 and rotated by 120°; R₃ is ×0.25 and rotated by 135° |
| 10 | Turbulence | @5ace90 | two RND Continuous octaves (1/3 and 2/3 weights, R₁ and R₃ axes), each after a 2D domain warp (@5acc00: x += n·amp/512, then y likewise, scale 1.2, amp 2 then 3) |
| 11 | Spots | @5ad880 | p × 2.5 is fed to the spot-cell helper (@5ad280, cell size s = 20) twice, the second time moved by (+210.31, −210.35, +210.37); the sum is clipped to ≤ 1. The helper: cell i = floor(x/s) per axis, local f = x − i·s; one spot per cell at a hashed centre in the cell's middle half, `P(h) % (s/2) + s/4` per axis (hashes: 1D h = P(P(i) + (i≫8)); 2D h = P(P(i) + (i≫8) + j) for x and P(h + 1) for y; 3D c = P(P(P(i) + (i≫8) + j) + (j≫8) + k) for x, h_y = P(k + 1 + c) for y, P(h_y + 1) for z); returns exp(−(9.5/(s/2))·d) for the distance d to the cell's spot |
| 24 | city blocks (name not matched to a menu entry) | @5adee0, @5adc00 | q = (½ + x/4, ½ + y/4, ⅞ + z/4). In the unit cell holding q, hashed like the lattice noise (1D: P(P(i) + (i≫8)); 2D: P(P(i) + (i≫8) + j); 3D: P(that + (j≫8) + k)): a hash above 128 doubles q and tries again, at most twice. Otherwise the value is twice the distance, on the axes dims uses, to the nearest cell face |
| 12–16, 18, 20–23, 25 | … Distance Origin | – | not decoded yet. Table of kernel functions: @5af120 (a jump table over `mov eax, fn; ret` stubs) |
| 17 | Waves | @5adac0 | sum of six radial sine waves around the table centres: frequency starts at 0.7 and grows ×1/0.7 per wave; weight starts at 0.2 and shrinks ×0.7; each term is (sin(d·f) − (−1))·w; clamped to ≤ 1. dims picks 1D/2D/3D distance |
| 19 | Linear Sine | @5aa5c0 | triangle wave of period 2π per axis (x/π folded to 0..2), multiplied over the dims |

Kernels not decoded yet fall back to RND Continuous in vybe3d, so textures that use them have the right structure and colours but not the right pattern.

### Octave modes (@0x5b05c0 picks the wrapper; d = detail)
Without a kernel, every mode returns 0.5. With d = 0, every mode returns k(p).
| # | Name | Function | Behaviour |
|---|---|---|---|
| 0 | Standard | @5af190 | d octaves: p ×0.5 and weight ×2 each time; weighted mean |
| 1 | Irregular | @5af270 | as 0 with weight ×1.8 |
| 2 | More Irregular | @5af360 | as 0 with weight ×1.5 |
| 3 | Maximum | @5af650 | each octave moves p by a fixed affine map (x′ = 425 + 0.656x − 0.1153y, y′ = 0.656y + 0.1153x + 733, z′ = 523 + 0.6666z), weight ×1.5; returns max(k·w)/w_last |
| 4 | MultiFractal | @5af8b0 | p (x, y, z) pre-scaled by 0.5^max(d−1, 1); then each octave rotates x, y by 20° (0.9396, 0.342) and doubles p; term = (term_prev + 0.1)·k·w with w ×0.65, starting from k at the pre-scaled point; weighted mean |
| 5 | With Rotation | @5af750 | each octave: x′ = (425 + 0.984x − 0.173y)·0.65, y′ = (0.173x + 0.984y + 733)·0.65, z′ = (z + 523)·0.65; weight ×1.8; weighted mean |
| 6 | Minimum | @5af520 | same map with factor 0.75; returns the minimum |
| 7 | Multiply | @5af450 | same map with factor 0.6; returns the product |
| 8 | Difference | @5afa60 | \|k(p) − k(p + 0.15)\|·(d + 8), clamped to 1, averaged over octaves (p ×0.5, w ×1.8) |
| 9 | (listed as Minimum90) | @5aff60 | max over p and its 90° rotations (−z, y, x), then (−y, x, z) in 1D or (x, z, y) otherwise. d ≥ 3 averages it with the same at p/2 |
| 10–12 | Maximum90, Auto-phased, Displaced Max | – | not decoded yet; vybe3d uses Standard |

### Filters (@0x5a41d0; X = value; params n (int), a, b (f32); clamp = to 0..1; s(t) = 3t² − 2t³)
| # | Name | Result |
|---|---|---|
| 0 | none | X |
| 1 | quantize | y = aX + b; the first i/n (i = 0..n−1) with y ≤ i/n, else 1 |
| 2 | saw | s(frac(aX + b)) |
| 3 | sine | clamp(b + (sin(aX) + 1)/2) |
| 4 | abs | t = clamp(\|aX + b\|); t < 0.5 → (t + 0.5)·t, else t |
| 5 | power | clamp(X^a + b) (a = 2 squares, a = 0.5 takes the root) |
| 6 | Gaussian | exp(−((X + b)·a)²), not clamped |
| 7 | clip | clamp(aX + b) |
| 8 | altitude − slope | y = bX + a·(1.2·alt − 0.5·n·slope); w = 4·(alt − 0.33): w ≤ 0 → 0, w < 1 → clamp(w·y), else clamp(y) |
| 9 | slope | clamp((a·slope + b)·X) |
| 10 | altitude | clamp((a·alt + b)·X) |
| 11 | orientation | clamp((a·orient + b)·X) |
| 12 | smooth clip | s(s(clamp(aX + b))) |
| 13 | snow puddles | s(s(clamp((aX + b + alt)·max(0, 0.9 − n·slope)))) |

Altitude, slope and orientation come from the surface. In the editor's flat preview they are the row and column position (below).

### Colour maps (@0x5a4d60; colours c0, c1, c2 = k21–23; t = value)
Every map takes a **base colour** from its caller and uses it in place of c0 (@5a4d60's fourth argument): components and the final map pass c0 itself; combination mode 1 with colour sub-mode 1 passes the colour so far (A's), so B's map runs from A's colour to c1 and c2 ("colour over": A shows wherever B's value is low). 0 none (c0) · 1/2/3 put t·255 into red, green or blue of c0 · 4 **spline**: smoothstep from c0 to c1 over t in 0..0.5, then c1 to c2 · 5 linear c0 → c1 · 6 linear c0 → c1 → c2 (halves) · 7 randomized · 8 earth map (uses fractal noise and the altitude) · 9 banded: two sine-weighted blends · 10 perturbed (fractal noise moves t) · 11 interferences (per-channel sines) · 12 interpolation + interferences · 13 altitude · 14 spline with snow · 15 slope · 16 orientation. 7–16 are not reproduced yet (vybe3d uses the spline).

### Combination (@0x5a7180; mode m from word 3/4, sub-modes colour C, bump B, alpha A)
- **Blend factor** for m = 8 Blend v1 (A's value), 9 Blend v2 (B's value), 10 Blend Slope, 11 Blend Altitude, 12 Blend Orientation, 13 Fast Slope (smooth), 14 Blend Random (fractal noise), 15 Blend Min (3·(vA − vB) clamped), 16 Blend Max (3·(vB − vA) clamped).
- **Colour** (C ≥ 1): B's colour comes from its map; then it is merged into A's colour with @0x5a6ae0 by m: 0/1 keep A (but m = 1 with C = 1 replaces A by B's map run from A's colour, above), 2 average, 3 multiply, 4 the colour with the larger value, 5 the smaller, 6 add (saturating), 7 subtract, 8–16 blend by the factor, 17 overlay, 18 difference. Sub-modes 2–6 first turn A's value into grey or normal colours (not reproduced yet).
- **Value** (A ≠ 7; A = 6 takes B's value): by m: 0/1 keep A, 2 mean, 3 product, 4 max, 5 min, 6 A + B − 0.5, 7 A − B (both clamped to 0..1), 17 overlay, 18 \|B − A\|, otherwise blend by the factor.
- **Bump** (B ≥ 1): 6 takes B's gradient; 2 and 3 first set it from a value; then the gradients are merged (@0x5a6ea0, not decoded yet: vybe3d adds them).

### Finishing (@0x5a7e50, word 0x106)
1: colour = final map(value) when the colour bit is set; the gradient becomes the value · 2: value = mean of the colour channels; the gradient comes from the colour (as a normal map) · 3: only that gradient · 4: colour from the gradient; value from the gradient's sum · 5: colour = final map(value). Any other mode with a non-zero final map mixes 25% of the mapped colour into the colour.

### Mapping scale (measured, not decoded)
vybe3d draws a texture at a point q = (mapping-space point) · k · (base scale). k was measured against Bryce's material previews (a unit sphere) by matching the pattern size of every exactly reproduced texture there; the medians are Object Space ≈ 0.33 (per unit of the object's own −1..1 box), World Space ≈ 0.5 (measured on the ground instead: `statue`'s checker floor, unprojected from Bryce's render, has 1.34-unit squares where 0.5 gives 1.30; per unit of a default-sized object's half width, so the pattern keeps its world size whatever the object's size) and Parametric ≈ 0.2 (drawn in object space; surface coordinates aren't reproduced yet).

World Space and World Top are laid out from the world's origin, not the object's: moving an object moves it through the pattern. The axes are Bryce's, left-handed, so vybe3d's z is negated. Evidence: rendered that way, the CD scene `Clouds` goes from a render error of 39.9 to 4.9 and `statue` from 36.7 to 7.3. The viewport bakes these textures around the object instead, so its pattern doesn't sit where the render's does.

### Flat preview (@0x5b0b30, the `.brt` `txtprevcimage`)
Row r and column c of the n × n preview evaluate p = (0.2·c/n, 0.2·(1 − r/n), 0). The slope is c/n and the altitude is 1 − r/n.

## Picture textures (`CPictTexture` + `C3dCImage`)
A picture texture is a material texture slot with tag `pctx`. The CD has 137 of them in scenes,
materials and object libraries; all decode.

`CPictTexture` payload, 0x27c bytes: the common header, then the same base block as a procedural
texture (0x108 version 1, 0x10c mapping mode, 0x114 scale × 3), and at 0x1f4 a version (1) and at
0x1f8 the resource id of its image. Modes on the CD: 1, 2 (80 of 137), 3, 6, 9 and 10.

`C3dCImage` has two entries. The payload is an `rle2` stream, the previews' format
(`preview.md`); its first plane is the alpha channel. The second entry (80 bytes) gives the
size, big-endian in every file: the tag `imgeiv32`, then at 0x08 channels (4), 0x0c width,
0x10 bytes per row (4 × width), 0x14 height.

**Sampling** (@0x5c77f0, the texture's vtable 0x62c4b0): the image is read at u = x, v = y of
the texture-space point. It repeats every 1, v runs upwards (row = (1 − v) × height), the four
nearest pixels are blended, and the fourth byte is the texture's value (alpha).

**How the point is made** is not decoded; vybe3d's version (`vybe_render::mapping::PictureFrame`,
mirrored in `scene.wgsl`) is measured against Bryce's renders of the CD scenes. Parametric modes
(2, 3) wrap by shape: round spheres, cylinders, cones and the rest once around the y axis,
starting a quarter turn from atan2(x, z) (Earth's continents), v from bottom to top; flat shapes
from above. A surface is two half widths, and each half width holds 12.5 × scale repeats
(AnimateTutor's umbrella; CameraScene's towel, a World Space mapping, gives the same constant).
A zero scale shows the image once. Other modes project the point along z (from above on flat
objects). The layout on cube faces, and keeping v just inside the top and bottom edges, are
vybe3d's own choices, not measured. Still off: where the beach ball's shell sits, and modes 6, 9
and 10 aren't checked.

## Enumerations (from the editor UI resources in `prog/Data/dteditors.dat`, `menu` resources)
- **Noise type**: as in the kernel table above.
- **Noise mode**: Standard, Irregular, More Irregular, Maximum, MultiFractal, With Rotation, Minimum, Multiply, Difference, Minimum90, Maximum90, Auto-phased, Displaced Max.
- **Filter**, **colour map**, **combination**: as above.
- **Output type** per component: colour, alpha channel, bump map.
- **Preview shape**: sphere, cube, flat.

## Usage on the CD (585 textures in `.mat` and `.brt`)
Kernels: RND Continuous 411 · RND Linear 87 · Waves 57 · Fractal 55 · Sine 53 · Techno 52 · Fract Stone 49 · Turbulence 47 · Linear Sine 42 · Spots 40 · Stucco 32 · RND Lines 31 · the rest under 20. Modes: Standard 601, Maximum 102, Irregular 101, With Rotation 98, More Irregular 62, Minimum90 47. Filters: Clip 420, none 212, slope 124, Gaussian 101, altitude 71. Colour maps: spline 352, none 343, linear 3-colour 234, linear 2-colour 69.
