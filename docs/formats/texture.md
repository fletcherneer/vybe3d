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
| 0x10c | u32 | mapping mode (1 on 262 of the 391 material textures). Names, in order, from the editor's `mapm` menu in `prog/Data/materialcomposer.dat`: 0 Object Space, 1 World Space, 2 Parametric, 3 Parametric Scaled, 4 World Top, 5 Spherical, 6 Cylindrical, 7 Reflection Map, 8 Random, 9 Object Top, 10 Object Front. How each makes its point is under "Mapping" below |
| 0x110 | u32 | flag (almost always 0) |
| 0x114 | f64×3 | scale per axis (0.125–1 is typical; 0 when unused) |
| 0x12c | f64×3 | offset, added to the mapped point after the scale |
| 0x144 | f64×4 | rotation quaternion x, y, z, w; w = 0 means none (`Asteroid Cloud` and `boo lean-waist` use it) |
| 0x164–0x170 | u32×4 | runtime channel handles (ignored) |

### Texture block (offsets are **words** from 0x1f4, so byte = 0x1f4 + 4·w)
| Word | Meaning |
|---|---|
| 0 | version 1 |
| 1 | component count, 1–3 |
| 2 | outputs the texture produces: bit 0 alpha, bit 1 colour, bit 2 bump |
| 3 | how A and B combine (combination enum below) |
| 4 | how (A+B) and C combine |
| 5 | warp noise word, packed like a component's k2 (kernel 0 = none) |
| 6 | warp amplitude (int; ÷ 3600 when used) |
| 7, 8 | warp angles a, b (degrees) |
| 9–11 | warp scales s0, s1, s2 |
| 12–15 | final filter: kind, n, a (f32), b (f32), as in the component filter |
| 16–20 | final colour map: mode, a word, three colours (as in the component map) |
| 0x15 | component A, 0x44 words (below) |
| 0x59 | component B |
| 0x9d | component C |
| 0xe1 | runtime output colour; 0xe2–0xe9 runtime gradient and value (ignored) |
| 0xea–0xfb | warp matrix, 9 f64 (derived; some presets have none saved) |
| 0xfc–0xff | runtime: warp kernel, wrapper, detail, dims |
| 0x100, 0x102, 0x104 | A+B combination: colour, bump and alpha sub-modes (params 6–8 of @0x5a7180) |
| 0x101, 0x103, 0x105 | (A+B)+C combination: colour, bump and alpha sub-modes |
| 0x106 | finishing mode, 0–5 (@0x5a7e50) |
| 0x107 | colour space: 0/4 = RGB, 1 and 2 = HLS conversions (@0x5cbb40 / @0x5cbd60) |
| 0x108 | OR of the components' bump flags: 4 exactly when one outputs a bump (all 585 CD textures). Picks the warp's path |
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
| 20 | colour space the map's colours are combined in: 0 RGB, 64 HLS (step 6) |
| 21–23 | three colours, `0x00RRGGBB` |
| 24–41 | the noise matrix, 9 f64 (derived, recomputed on load) |
| 42–45 | runtime: kernel, mode wrapper, detail, dims |
| 46–63 | the phase matrix, 9 f64 (derived) |
| 64–67 | runtime: phase kernel, wrapper, detail, dims |

**Noise matrix** (@0x5b06e0). With a, b in radians, row 0 = s0·(cos a, sin a·cos b, −sin a·sin b), row 1 = s1·(−sin a, cos a·cos b, cos a·sin b), row 2 = s2·(0, sin b, cos b). The point used by the kernel is `M·p`. The CD test recomputes it and compares it with the stored copy.

**Phase matrix** (@0x5b07e0): the same construction with a = k10 + 90°, b = k11 and scales k12–14 / 360.

**Warp matrix:** the same construction with a = word 7 + 90°, b = word 8 and scales words 9–11 as they are.

## Evaluation (@0x5a8170)
For a point p (texture space):

0. **Warp** (@0x5a6570, taken when word 0xfc holds a kernel). If the amplitude (word 6) isn't 0, the point is moved before any component reads it, the same way as a component's phase (step 2) but with the warp's matrix and noise, and amp = word 6 / 3600. Without a bump (word 0x108 = 0, @0x5a5830) each further axis reads the point the noise left behind, as in a phase. With one (@0x5a5970) the point and its three neighbours (+0.001 along each axis) are each warped, and each further axis turns the untouched noise-space point instead. Found by tracing the running program: its values at traced points match only with this step.

   A kernel with amplitude 0 still takes this path, and then neither routine writes the three bump neighbour points: they keep what was there, zeros until some warped texture has run. So the bump of such a texture compares the value at the origin of texture space with the value at the point, the same on all three axes. `Mud and Snow` and other presets look the way they do because of it; vybe3d reproduces the from-start case.

1. Each component transforms p by its matrix (@0x5a60b0). For bump, it also makes three points offset by −0.001 × each matrix column.
2. **Phase** (@0x5a5830). If the amplitude is non-zero and a phase kernel is set, let q = P·p (the phase matrix). Then x += amp·N(q), y += amp·N(q.y, q.z, q.x) when dims ≥ 1, and z += amp·N(q.z, q.x, q.y) when dims = 2. Here N is the phase kernel run through its own mode wrapper, with amp = k9·0.1.
3. value = filter(mode(kernel, M·p, dims, detail)) (@0x5a68a0).
4. **Bump**: g = (v(px) − v, v(py) − v, v(pz) − v) / √(0.5/(detail+1) + |…|²).
5. If component A has the colour bit, its colour is map(value).
6. Combine A with B (@0x5a7180) using word 3 and words 0x100/0x102/0x104, then C with words 4 and 0x101/0x103/0x105. Two details of the colour sub-modes 1–5:
   - If the new component's map and the one before it (A's, then B's) differ in word 20, the colour that stands for the result so far is first converted into the new map's space: HLS→RGB when the new word is 0, else RGB→HLS (@0x5a73fa).
   - Sub-mode 3 ("B as grey") gives the result B's value *before* the two sides are merged, so modes that compare values see them equal.
   - **Unwritten slopes.** A component writes its slope only when its bump setting (k1) is on. B and C are evaluated into stack buffers that are never cleared, so otherwise their slope is whatever was there, and while rendering that is the surface normal (traced: the result is a unit vector matching the point's latitude, and value = (x + y + z + 1.5)/3 matches to all digits). A's slope lives in the texture's own block, so it keeps the previous result. Where the finishing mode is 4 (colour and value from the slope), presets such as *Christmas Ball #7* are in effect coloured by the normal; vybe3d supplies the normal in that case only. The standalone evaluator (`re/texture-oracle`) has zeros there, as has Bryce's own flat preview.
   - **Colour output turned on.** In memory, a texture that a material's colour channel reads
     has the colour bit set even when the file doesn't (traced: *Turbu Clouds* holds 7 where its
     file has 5, *Alien Cherries* 3 where it has 1; the code that sets it wasn't found). Its
     finishing step then writes a colour: mode 5 with no final map mode gives the map's first
     colour, mode 7 blends the final map into the components' colour.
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
| 3 | Triangle | @5aabd0 | high(t) = (t mod 2π < π), where a negative t counts down from 2π. 1D: high(x). Otherwise 1 where an odd number of high(x), high(x/2 + 0.866y), high(x/2 − 0.866y) hold |
| 4 | RND Discrete | @5aaaa0 | one level per cube of side π: the lattice hash of trunc(x/π), then trunc(−y/π) in 2D, or trunc(y/π) and trunc(−z/π) in 3D (the negated ones are subtracted), /255 |
| 5 | RND Linear | @5ac850 | lattice noise, linear blend |
| 6, 26 | RND Continuous, Time Random | @5ac460 | lattice noise, smooth blend |
| 7 | RND Saw | @5ab8b0 | m = the sum of the axes dims uses + 8/255·Σn(axis) (n as in 14); with w = m mod 2π (a negative m counting down from 2π), value = w/π, or 2 − w/π when w > π |
| 8 | Vortex | @5aed40 | not decoded yet |
| 8 | Vortex | @5aed40, @5aea80 | kernel 9 (Fractal) read at p moved by five grids of whirlpools in (x, y): (cell size, most turn in radians) = (80, 8), (170, 6), (280, 7), (120, −9), (320, 12). A whirlpool: cell (i, j), h = P(P(i) + (i≫8) + j), centre (h mod size/2 + size/4, P(h+1) mod size/2 + size/4), reach r = trunc(size/2 − distance of the centre from the cell's middle); a point at d ≤ r turns about the centre by ((r − d)/r)⁴ × turn. In 3D, first θ = 0.2·√(x² + z²) + 2 gives x += 0.2(x cos θ − z sin θ) and z += 0.2(z cos θ + x sin θ), and the grids (80, 8), (170, 6), (120, 9) run in (z, y + 40), adding to the x and y offsets. 1D uses the first four grids and returns (g(v/2) + 2g(v/4))/765 for v = the moved y and g the smooth 1D lattice table noise |
| 21 | (name not matched) | @5ab0d0 | a = n + 8·m, b = n + 7·o, where n = 2D noise at (x/2, z/2), m = 3D noise at (z/10, x/10, y/10), o = 3D noise at (x/10, z/10, y/10 + 12.7). g_k(v) = table noise with a value every k units (0 between). best = max(g₄(b + y/2), g₈(a + y/2 + 2.5), g₄(x/2 + b) in 2D/3D, g₄(z/2 + a) in 3D). q = (255 − best)·4/255; value = max(0, 1 − e^(−q²) − 0.2·noise(p) − noise(0.75·(x, z, y))·g₄((a + x)/5)/255) |
| 22 | (name not matched) | @5ae810 | (b − a)·t + a of lattice noise n. 1D: a = n(p), b = n(1.2x + 77.33), t = n(0.075x + 177.66). Else with R(s) = (x/2 − s·y, s·x + y/2, z) and s = sin 60°: q = 0.0333·R(−s), m = (n(q) + 1)/2, f = (n(q + 123.15) + 2)/2, a = n(f·p), b = n(m·R(s)), t = n(0.33·(x/2 + s·y, x/2 − s·y, z)) |
| 9 | Fractal | @5acfb0 | four RND Continuous octaves on rotated, scaled axes: n(2p)/15 + 2/15·n(R₁p) + 4/15·n(R₂p, z/2) + 8/15·n(R₃p, z/4). R₁ rotates by −60°; R₂ is ×0.5 and rotated by 120°; R₃ is ×0.25 and rotated by 135° |
| 10 | Turbulence | @5ace90 | two RND Continuous octaves (1/3 and 2/3 weights, R₁ and R₃ axes), each after a 2D domain warp (@5acc00: x += n·amp/512, then y likewise, scale 1.2, amp 2 then 3) |
| 11 | Spots | @5ad880 | p × 2.5 is fed to the spot-cell helper (@5ad280, cell size s = 20) twice, the second time moved by (+210.31, −210.35, +210.37); the sum is clipped to ≤ 1. The helper: cell i = floor(x/s) per axis, local f = x − i·s; one spot per cell at a hashed centre in the cell's middle half, `P(h) % (s/2) + s/4` per axis (hashes: 1D h = P(P(i) + (i≫8)); 2D h = P(P(i) + (i≫8) + j) for x and P(h + 1) for y; 3D c = P(P(P(i) + (i≫8) + j) + (j≫8) + k) for x, h_y = P(k + 1 + c) for y, P(h_y + 1) for z); returns exp(−(9.5/(s/2))·d) for the distance d to the cell's spot |
| 24 | city blocks (name not matched to a menu entry) | @5adee0, @5adc00 | q = (½ + x/4, ½ + y/4, ⅞ + z/4). In the unit cell holding q, hashed like the lattice noise (1D: P(P(i) + (i≫8)); 2D: P(P(i) + (i≫8) + j); 3D: P(that + (j≫8) + k)): a hash above 128 doubles q and tries again, at most twice. Otherwise the value is twice the distance, on the axes dims uses, to the nearest cell face |
| 12 | Fract Stone | @5ad940 | q = (p + 1)/2; v = kernel 4 at q. If v > 0.1, q doubles and v is read again; then likewise if v > 0.6, then v > 0.9. The value is \|sin q.x\|, \|sin q.x · sin q.y\| or the product of all three, by dims |
| 13 | stripes | @5aaed0 | H(i) = P[(P[i & 255] + (i ≫ 8)) & 255]/255. 1D: H(trunc(x/π)). Otherwise the mean of H(trunc(t/π)) for t = x, x/2 + 0.866y, x/2 − 0.866y |
| 14 | RND Lines | @5ab5d0 | n(t) = smooth one-dimensional noise over H's table values (0..255), with i = trunc(t) (not floored). m = the least n over x (1D), x, y (2D) or x, y, z (3D); value = 1 − e^(−(3m/255)²) |
| 15 | Techno | @5ac310 | a = lattice noise at p/4, b at p; v = s³(clamp(1.5a + 0.4b − 0.5)); value = s²(clamp(\|2.3·(v − 0.5)\|)), where sⁿ is s applied n times |
| 16 | triangular lines | @5abde0 | as 14 with m the least n over x, x/2 ± 0.866y, and in 3D also z, z/2 ± 0.866y. 1D: n(x) |
| 18 | contours | @5ad120 | v = 12·(lattice noise at p + lattice noise at (−x/4 + 0.433y, −y/4 − 0.433x, z)); value = clamp(n(v)/255) (the turn uses 0.433018 for half of sin 60°) |
| 20 | blotches | @5aaff0 | s³(clamp(1.5a + 0.5b − 0.5)), with a and b as in 15 |
| 23 | Leopard | @5ae5d0 | a warp (@5ae4f0): θ = 2π·noise(p/8), x += cos θ, y −= sin θ, then again with θ = 2π·noise(0.06q) at the new point. Then dots (@5adf40): cell = floor(q/2), a shift of P-hash(cell)/256 (0..1); with c = floor(q − shift), only cells whose c is even on every axis hold a dot, d = 4·Σf² (f = distance of frac(q − shift + ½) from 0 or 1), value = √(1 − d) (and (√ + ½)·√ when √ < ½) × (½ + hash(c)/512). The greatest of 2 reads (4 in 3D) shifted by (9, 120, 332), (822.5, 821.5, 441), (321.5, 555.5, 842.5) |
| 25 | Distance Origin | @5aa7d0 | min(1, length of p over the axes dims uses) |
| 17 | Waves | @5adac0 | sum of six radial sine waves around the table centres: frequency starts at 0.7 and grows ×1/0.7 per wave; weight starts at 0.2 and shrinks ×0.7; each term is (sin(d·f) − (−1))·w; clamped to ≤ 1. dims picks 1D/2D/3D distance |
| 19 | Linear Sine | @5aa5c0 | triangle wave of period 2π per axis (x/π folded to 0..2), multiplied over the dims |

Every kernel was checked by running the original's function on the user's own exe (its
code mapped into a small 32-bit harness) and comparing values at random points.

### Octave modes (@0x5b05c0 picks the wrapper; d = detail)
Without a kernel, every mode returns 0.5. With d = 0, every mode returns k(p), except Difference and Auto-phased, which still do their own thing.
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
| 10 | (listed as Maximum90) | @5afc40 | as 9, keeping the smallest instead of the largest |
| 11 | Auto-phased | @5b0280 | θ = 2π·(n(A)/3 + 2n(B)/3) for n = 3D lattice noise and (x, y, z) = p/4: A = warp₂(x/2 + s·y, y/2 − s·x), z; B = warp₃(0.17675(x − y), −0.17675(x + y)) read with its two results swapped, z/4 (s = sin 60°, warp_a the domain warp of Turbulence with scale 1.2, amplitude a). The point is then (x + 12cos θ, y + 12 sin θ, z)/2 (unscaled p), and d further octaves halve it with weight ×1.8; weighted mean |
| 12 | Displaced Max | @5b04f0 | each octave p ← 0.95p + 331.33 per axis; returns the largest k |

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
Every map takes a **base colour** from its caller and uses it in place of c0 (@5a4d60's fourth argument): components and the final map pass c0 itself; combination mode 1 with colour sub-mode 1 passes the colour so far (A's), so B's map runs from A's colour to c1 and c2 ("colour over": A shows wherever B's value is low).

Below, *linear* is c0 → c1 → c2 over two halves of t, *spline* the same with each half smoothstepped, both clamped to the end colours; a mix's step is truncated toward zero (@5a4990). *fractal* is kernel 9 at the component A point with y and z swapped. A colour byte made from a number keeps the low byte of the truncated value.

| # | Name | Result (@0x5a4d60) |
|---|---|---|
| 0, > 16 | none | the base colour |
| 1, 2, 3 | red, green, blue | the base with t·255 in that channel |
| 4 | spline | spline(t) |
| 5 | linear | base + (c1 − base)·t, unclamped |
| 6 | linear 3 | linear(t) |
| 7 | randomized | linear(t), each channel moved by 127·(m − 0.5), clamped, where m = (n(q) + 1.8·n(q/2))/2.8 of lattice noise; q = p, (z, x, y), (y, z, x) for R, G, B (@5a45a0) |
| 8 | earth | t < 0.2: (16v, 16 + 64v, 64 + 92v) with v = 5t. Else white if 1.25(t − 0.2) + 0.4·fractal + 0.85 − slope > 0.96, else linear(t) |
| 9 | banded | mix(mix(base, c2, (sin 2πt + 1)/2), c1, (sin 4πt + 1)/2) |
| 10 | perturbed | linear(clamp(fractal − 0.5 + t)) |
| 11 | interferences | per channel 127·sin(⌊base/2⌋·t) + 127 |
| 12 | interpolation + interferences | linear(t) plus 64·sin(4πt), 64·sin(6πt), 64·sin(8πt), clamped |
| 13 | altitude | white if alt + 0.4·fractal − slope > 0.95; else with h = alt + 0.1·fractal: h ≤ 0 → (224, 224, 64), h < 0.08 and slope < 0.12 → (255, 224, 127), else spline(t) |
| 14 | spline with snow | white if alt + 0.4·fractal − 2·slope > 0.85, else spline(t) |
| 15, 16 | slope, orientation | spline(clamp((2·x − 0.25)·t)) with x the slope or orientation |

### Combination (@0x5a7180; mode m from word 3/4, sub-modes colour C, bump B, alpha A)
- **Blend factor** for m = 8 Blend v1 (A's value), 9 Blend v2 (B's value), 10 Blend Slope, 11 Blend Altitude, 12 Blend Orientation, 13 Fast Slope (smooth), 14 Blend Random (fractal noise), 15 Blend Min (3·(vA − vB) clamped), 16 Blend Max (3·(vB − vA) clamped).
- **Colour** (C = 1…6; others leave A alone): B's colour comes from its map, then what stands for each side is merged into A's by mode m (@0x5a6ae0). C = 1: the two colours (but m = 1 replaces A by B's map run from A's colour). C = 2: A is grey of A's value. C = 3: B is grey of B's value, **and B's value replaces A's** for what follows. C = 4: A is its own gradient drawn as a normal colour. C = 5: B's gradient replaces A's and B is that gradient as a normal colour. C = 6: B's colour outright. Merge by m: 0/1 keep A, 2 average, 3 multiply, 4 the side with the larger value, 5 the smaller, 6 add (saturating), 7 subtract, 8–16 mix by the factor, 17 overlay, 18 difference.
- A **normal colour** is 128 − trunc(−128·g/√(g·g + 0.005)) per axis, clamped.
- **Value** (A ≠ 7; A = 6 takes B's value): by m: 0/1 keep A, 2 mean, 3 product, 4 max, 5 min, 6 A + B − 0.5, 7 A − B (both clamped to 0..1), 17 overlay, 18 \|B − A\|, otherwise blend by the factor.
- **Bump** (B ≥ 1): 6 takes B's gradient. Otherwise B = 2 first sets A's gradient to A's value, B = 3 sets B's gradient to B's value, and the two merge by m (@0x5a6ea0): 0/1 keep A, 2 mean, 3 product, 4 the side with the larger value, 5 the smaller, 6 sum clamped to −1…1, 7/18 A − B, 17 overlay, otherwise mix by the factor.

**Slopes carried over between points.** In the finishing mode that colours from the slope (4),
a texture whose components write none shows whatever its memory holds, and that isn't simply
this point's normal. Traced on `Busy Marble` in the Materials Lab: the output slope stayed the
same over several points and equalled the normal of an earlier one; the write seen was the
bump merge (@0x5a6ea0). So the picture depends on the order Bryce evaluates points in. Not
reproduced: vybe3d uses the current normal, and `Busy Marble` renders without its streaks.

### Finishing (@0x5a7e50, word 0x106)
1: colour = final map(value) when the colour bit is set; the gradient becomes the value · 2: value = mean of the colour channels; the gradient comes from the colour (as a normal map) · 3: only that gradient · 4: colour from the gradient; value from the gradient's sum · 5: colour = final map(value). Any other mode with a non-zero final map mixes 25% of the mapped colour into the colour.

### The point is shared and moved
The noise modes work on the caller's copy of the point (@0x5a68a0 hands them the component's
slot), and leave it where their last octave was: Standard, Irregular, More Irregular and
Difference halve it d times; Maximum and Multiply leave it stepped d times; Displaced Max
moves only y and z; the others leave it alone. Two things read it afterwards. The phase turns
the *moved* point one place for its next axis, and the noise colour maps (7, 8, 10, 13, 14)
read component A's point after its noise (and phase).

### Checked against the original
The preview evaluator (@0x5a8170) takes a texture block laid out in memory like the file's (one
padding word after the output colour), so it can be run on the user's own exe in a small
32-bit harness. On 962 distinct CD textures at 48 points each, vybe3d's values all match,
colours match on all but 15 and bumps on all but 18. Ten of the colour misses are a quirk:
converting from HLS with a hue of 255, the original writes nothing, leaving what was there.

### Mapping (@0x55f440)
How a surface point becomes the point a texture is evaluated at, before the texture's own scale
and angles. Bryce's z runs opposite to vybe3d's.

| Mode | Point |
|---|---|
| 0 Object Space | each axis of the object-space point over the object's extent along it |
| 1 World Space | world position in Bryce units × 0.5 |
| 2 Parametric | (u, v, 1) across the shape's surface |
| 3 Parametric Scaled | the same × the object's size × 0.5 |
| 4 World Top | World Space; after placement y takes z |
| 5 Spherical, 6 Cylindrical | (t, v, 1): t = atan(−x/z)/2π, plus ½ where z ≤ 0 (−¼ to ¾), about the object's own y axis; v = 1 − acos(y/‖p‖)/π (spherical) or y's fraction of the object's height (cylindrical) |
| 7 Reflection Map | from the normal: longitude atan(−x/z)/2π (−¼ to ¾), latitude (π − acos y)/π, 1 |
| 8 Random | Fractal noise at 10 × the object-space point, again with x and y traded and z × −10, 1 |

In modes 2–10 the third coordinate is then set to 1, after the scale, rotation and offset below (the last store of each case in @0x55f440), so their textures are read on the plane z = 1 whatever the z scale.

The mapped point m then becomes scale × (R·m) + offset (@0x5c9360, @0x5c8e20, @0x5c8e80), where
R is the quaternion's matrix with rows (1−2(y²+z²), 2(xy+zw), 2(xz−yw)),
(2(xy−zw), 1−2(x²+z²), 2(yz+xw)) and (2(xz+yw), 2(yz−xw), 1−2(x²+y²)).

The **altitude** the texture's filters and colour maps read is this point's y, so a World Space
texture's altitude is the height in the world and an Object Space one's runs −½ to ½. The
rendering path passes it that way (@0x5b10c0, with slope = 1 − |normal y| and
orientation = 2 × normal x clamped to 0–1); confirmed by
`sulfur planet`, whose ground only shows its speckle with the world height.

### Flat preview (@0x5b0b30, the `.brt` `txtprevcimage`)
Row r and column c of the n × n preview evaluate p = (0.2·c/n, 0.2·(1 − r/n), 0). The slope is c/n and the altitude is 1 − r/n.

## Picture textures (`CPictTexture` + `C3dCImage`)
A picture texture is a material texture slot with tag `pctx`. The CD has 137 of them in scenes,
materials and object libraries; all decode.

`CPictTexture` payload, 0x27c bytes: the common header, then the same base block as a procedural
texture (0x108 version 1, 0x10c mapping mode, 0x114 scale × 3), and at 0x1f4 a version (1) and at
0x1f8 the resource id of its image.

**Mirrored tiling** (base block flag 0x110 bit 0, procedural and picture textures alike,
@0x55f440 then @0x55f300): after the point is made, its x and y run 0 up to 1 and back down
instead of starting over (a triangle wave of period 2), stopping at 0.99. One picture and five
procedural textures on the CD set it. Modes on the CD: 1, 2 (80 of 137), 3, 6, 9 and 10.

`C3dCImage` has two entries. The payload is an `rle2` stream, the previews' format
(`preview.md`); its first plane is the alpha channel. The second entry (80 bytes) gives the
size, big-endian in every file: the tag `imgeiv32`, then at 0x08 channels (4), 0x0c width,
0x10 bytes per row (4 × width), 0x14 height.

**Bump** (@0x5c77f0): the slope is the fall in alpha from the pixel read to the next one
across, and the rise to the next one down, unblended. It goes straight onto the normal in Object
and World Space, and along the directions the picture runs on the surface otherwise.

**Sampling** (@0x5c77f0, the texture's vtable 0x62c4b0): the image is read at u = x, v = y of
the texture-space point. It repeats every 1, v runs upwards (row = (1 − v) × height), the four
nearest pixels are blended (across, then down, each step cut to whole levels), and the fourth byte is the texture's value (alpha).

**How the point is made** follows the procedural "Mapping" modes above where vybe3d has them
(`vybe_render::mapping::PictureFrame`, mirrored in `scene.wgsl`). Images repeat 17 × scale + 1
times each way, moved by the base block's offset at 0x12c. Parametric and the other wrapped modes
(2, 3, 5, 6) wrap by shape: round spheres, cylinders, cones and the rest once around the y axis,
starting a quarter turn from atan2(x, z) (Earth's continents), v from bottom to top; flat shapes
from above. World Space projects along z with v turned over; Object Space from above; Object Top
and Front span the object once.

**Object Top and Front on a sphere cover half of it** (@0x55f440, modes 9 and 10). A point past
the threshold (below it for Top; for Front, on Bryce's +z side of it) is not projected: the
texture is read at (offset x, offset y, 1), skipping scale and mirroring. The threshold is the
middle of the bounds for a sphere and their far edge for every other shape, so only spheres
show it: the white crescent on the `Terrain Editor` presets (their gradient's top corner,
traced). vybe3d does this for pictures; procedural textures don't have modes 9 and 10 yet. The layout on cube faces, and keeping v just inside the top and
bottom edges, are vybe3d's own choices. Still off: where the beach ball's shell sits.

## Enumerations (from the editor UI resources in `prog/Data/dteditors.dat`, `menu` resources)
- **Noise type**: as in the kernel table above.
- **Noise mode**: Standard, Irregular, More Irregular, Maximum, MultiFractal, With Rotation, Minimum, Multiply, Difference, Minimum90, Maximum90, Auto-phased, Displaced Max.
- **Filter**, **colour map**, **combination**: as above.
- **Output type** per component: colour, alpha channel, bump map.
- **Preview shape**: sphere, cube, flat.

## Usage on the CD (585 textures in `.mat` and `.brt`)
Kernels: RND Continuous 411 · RND Linear 87 · Waves 57 · Fractal 55 · Sine 53 · Techno 52 · Fract Stone 49 · Turbulence 47 · Linear Sine 42 · Spots 40 · Stucco 32 · RND Lines 31 · the rest under 20. Modes: Standard 601, Maximum 102, Irregular 101, With Rotation 98, More Irregular 62, Minimum90 47. Filters: Clip 420, none 212, slope 124, Gaussian 101, altitude 71. Colour maps: spline 352, none 343, linear 3-colour 234, linear 2-colour 69.
