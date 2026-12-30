# Sky payloads: `C3dBaseSky`, `C3dSunLight`, `.bsk` libraries

Decoder: `crates/vybe-formats/src/sky.rs`. It is verified on all 147 presets in the CD's sky libraries (`prog/Presets/Sky Presets.bsk` + `cd/Sky Libraries/*.bsk`) and the 54 skies inside the sample `.br3` scenes.

## Common object header (all C3d payloads)
| Offset | Type | Field |
|---|---|---|
| 0x000 | u32 | byte-order marker: little-endian `1` = Windows file. Anything else (Mac files write `0`) means every field is big-endian |
| 0x004 | u32 | header version (1) |
| 0x008 | char[256] | object name (e.g. `current sky`, `sunlight`) |

Each field is swapped by its own width (u32/f32 by 4, f64 by 8), so a Mac file reads correctly if you read each field big-endian. The evidence is the `C3dBaseSky` read function @0x5957f0, which calls `ByteFlip_` per field when the marker ≠ 1. The writer is @0x52ce00.

## `C3dBaseSky` (0x540 bytes; writer @0x596620, channel map @0x596fb0)
The sky block starts at 0x108 with `u32 version = 2` and `u32 flags`. Offsets below are absolute in the payload. The names are the original animation channel names (string table @0x62a770, indices 0–42). The channel switch gives each channel's in-memory offset and type, and the writer's copy loop maps in-memory offsets to file offsets.

| Off | Type | Channel | Meaning |
|---|---|---|---|
| 0x10c | u32 | – | flags (see below) |
| 0x110 | f64 | Sky_eSkyLevel | cloud height |
| 0x118 | rgb f32×3 | Sky_eCumulusC | cumulus colour |
| 0x124 | rgb | Sky_eCirrusC | cirrus colour |
| 0x130 / 0x138 | f64 | Sky_eCloudX / Z | cloud offset |
| 0x140 | f64 | Sky_eCover | cloud cover |
| 0x148 | f64 | Sky_eAmplitude | cloud amplitude (can be negative) |
| 0x150 | f64 | Sky_eFrequency | cloud frequency |
| 0x158–0x16f | 3×f64 | – | unknown (zero in every CD file) |
| 0x170 | rgb | Sky_eBaseC | base sky colour |
| 0x17c | rgb | Sky_eHorizontC | horizon colour |
| 0x188 | rgb | Sky_eDomeC | dome colour |
| 0x194 | rgb | Sky_eDefaultC | default colour |
| 0x1a0 | f64 | Sky_eShadowInt | shadow intensity, stored inverted: 0 = full shadows, 1 = none (see shading.md). vybe3d turns it round when reading |
| 0x1a8 | rgb | Sky_eAmbientC | ambient colour |
| 0x1b4 | f64 | Sky_eAmbientInt | ambient intensity |
| 0x1bc | rgb | Sky_eHazeC | haze colour |
| 0x1c8 | f64 | Sky_eHazeAmount | haze amount (0–~4) |
| 0x1d0 | rgb | Sky_eFogC | fog colour |
| 0x1dc | f64 | Sky_eFogThick | fog height |
| 0x1e4 | f64 | Sky_eFogAmount | fog amount (0–1) |
| 0x1ec / 0x1f0 | u32 | – | class tags of the two cloud textures (`xtrb` = C3dTexture, 0 = none) |
| 0x1f4 / 0x1f8 | u32 | – | resource ids of the two cloud `C3dTexture`s |
| 0x1fc | u32×43 | – | per-channel animation track handles |
| 0x2a8.. | f64 | Sky_eMoonPhAng, MoonPhES, MoonPhTA, MoonPhHard, BaseIllScl, MaxIllScl, LinkColBl, LinkValBl, RingInt, RingPriWid, RingSecWid, RBowDist, RBowVisi, RBowPriWid, RBowSecWid, RBowGndFad, RBowGndPos, RBowCldFad, RBowCldPos, VisiAirDen, WindDir, WindSpeed, WindTurb | consecutive f64s, 0x2a8–0x358 |
| 0x360 / 0x368 | 2×f64 | – | unknown |

**Flags (0x10c, in memory at sky+0x160).** Evidence comes from the sun/sky colour routine @0x58ef90, the cloud evaluator @0x5913c0, and Bryce's own preset thumbnails (`preview.md`).

| Bits | Meaning | Evidence |
|---|---|---|
| 0x0f | sky mode: `0x0` Atmosphere Off, `0x3` Soft Sky, `0x5` Darker Sky, `0x9` Custom Sky | Only these four nibbles occur across all 147 presets (8/48/24/67). @0x58ef90 copies 0x170/0x17c into the working sky colours when 0x8 is set, and computes them from the sun otherwise. All haze-free Atmosphere Off presets render as a flat 0x194 colour, matching to the unit (`cd_skies.rs`). Soft/Darker presets keep the factory 0x170 = blue, 0x17c = white, i.e. unused |
| 0x02 / 0x04 | Soft / Darker variants also tint the sun halo (working colour at sky+0x36c) | @0x58f4ff, @0x58f5b7 |
| 0x10 | clouds on (evaluated only for rays going up) | @0x5913c0 |
| 0x20 | cumulus layer (first cloud texture, 0x1f4) | ibid., reads texture slot sky+0x5a8 |
| 0x40 | stratus layer (second cloud texture, 0x1f8) | ibid., sky+0x5ac |
| 0x80, 0x400, 0x800 | haze and fog are drawn only when 0x80 is set and 0x400 and 0x800 are clear; 0x80 without 0x400 also lets haze widen the sun glow and dim the sun. 0x800 also flattens the sky to the default colour | @0x594620, @0x58ef90, @0x5913c0 |
| 0x2000 / 0x200000 | haze / fog are tinted by the sun | @0x594620 |
| 0x100000 | the sun disc grows as the sun gets low | @0x5913c0 |
| 0x100 | adds a sky light to object lighting (see *The light on objects*) | @0x5e2680 (object lighting) |
| 0x200 | sun linked to the camera view | @0x58ef90 |
| 0x1000 | the clouds cast shadows (see *Cloud shadows*) | @0x594130 |
| 0x8000 | stars, when their textures are there (not drawn yet) | @0x5913c0 |
| 0x10000 / 0x2000000 | rings around the sun and moon; the second, wider one too | @0x5913c0 |
| 0x20000 / 0x40000 | the moon shows its picture / a phase | @0x5913c0 |
| 17, 26, 28, 29 | occasionally set in CD files, never seen tested | |

**Colour roles.** Here is what the UI controls map to (user guide ch. 6):
- 0x170 is Custom mode's *Sky Color* and 0x17c its *Horizon Color*.
- 0x188 is the *Sky Dome Color*. It is a colour wash over the whole scene that keeps the sky tinted after sunset, not the zenith colour.
- 0x194 is the Atmosphere Off background. Haze still blends the haze colour into it, so it is exact only when haze = 0.

**Soft/Darker sky colours** come from the sun's elevation e = clamp(sun.y, −1, 1) (@0x58ef90; constants at 0x62a830–0x62a9a8; HLS→RGB is @0x5cbd60, arguments H, L, S all 0–1):
- sky colour: if e ≥ 0, HLS((200 − 55e)/255, (1 + e)·64/255, 240/255). If e < 0, HLS((200 + 55e)/255, (1 + 2e)·64/255, 240/255), or black once L ≤ 0.
- horizon glow: (e + 1, 0, 0) for e < 0; (1, 2e, e) for e ≤ 0.5; (1, 1, (128 + 127(2e − 1))/255) above that.

Custom mode uses the file's sky colour (0x170) and horizon colour (0x17c) in their place.

## The sky's colour (@0x5913c0, set up at @0x58ef90)
For a ray along *d*, with *s* towards the sun, f = (d·s + 1)/2, e = s.y, and
h = clamp(0.2·haze amount, 0, 1) (0 when haze is off):

1. Start with the sky colour and blend towards the horizon colour (the "horizon glow" above)
   by min(½h·(1 − |d.y|)², 1). So without haze the horizon colour never shows.
2. Blend towards the **glow colour** by f^p. The glow colour is the mean of the sun's disc
   colour and:

| mode | glow, as HLS (0–255 except S) | exponent p |
|---|---|---|
| Soft, e ≥ 0 | (160 + 60(1 − e), 200, 1) | 3 − h |
| Soft, e < 0 | (220, 200 + 128e, 1 + e) | 3 − h |
| Darker, e ≥ 0 | (140 + 115(1 − e), 200 − 60(1 − e), 1) | 4 + 6(1 − e) − 2h |
| Darker, e < 0 | (255, 140 + 128e, 1 + e) | 4 + 6(1 − e) − 2h |
| Custom | the sun's halo colour | 6 |

3. The sun: its angular radius is 1.22° × *b*, where *b* is f64 0x2c8 (BaseIllScl). With flag
   0x100000, *b* moves towards f64 0x2d0 (MaxIllScl) by (1 − |e|)³. The cosine of the radius
   is capped at 0.999403. Inside the disc the colour is the disc colour + 0.305; outside it
   blends towards the disc colour by f^170.
4. Multiply by 0.7 + 0.5f.
5. Opposite the sun, blend towards (−½e, −½e, −0.625e) by
   (1 − f)^2p · e^(−10·brightest sky colour channel).

Clouds go over this, then haze and fog.

**Rings** (flag 0x10000) are drawn around the sun before its disc, and around the moon. With
*c* the cosine of the angle from the light, θ the ring's angle and *R* its width (f64 0x2f0 at
22°, f64 0x2f8 at 46° with flag 0x2000000 too), a ring covers cos(θ + 0.8R) < c < cos(θ − 0.2R).
Its colour is HLS(h, ½, ½), h going from 0 to 1 across it, blended 0.95 of the way to the
light's colour; it shows by (1 − distance from cos θ, as a share of that side) ×
RingInt (f64 0x2e8) × 0.9 (46°: 0.06), and for the moon × its strength below.

**The moon** is opposite a sun below the horizon, coloured (0.5, 0.5, 0.625) × −e. Its
strength is e^(−10·brightest sky colour channel). After the opposite-the-sun blend:

1. Its rings.
2. A halo adds (moon colour + (0.055, 0.066, 0.125)) × ((d·m + 1)/2)^120 × strength.
3. The disc's angular radius *r* is 1.8° × *b* (as for the sun). Inside it, with flag 0x20000
   the disc is (sky + 0.305·T) × ((texel − 28) × 0.55 + 148.3)/255, T going from white towards
   the horizon glow by |d.y|^1.5; without the flag it's sky + 0.305. The picture is image
   0x44c of `prog/Data/moonimage.dat` (a `C3dCImage`; 0x44d is a joke one). Its coordinates
   are the direction over d·m, turned into the moon's frame, over tan *r*, taking the middle
   0.98 of the picture.
4. With flag 0x40000 the disc blends from the sky to that by
   (1 − es) · max(0, n·L)^hardness + es: n the normal of a ball, (x, y, −cos(90°·√(x²+y²)))
   normalised, L = (−cos ta · sin a, −sin ta · sin a, −cos a), a, es, ta and hardness the
   f64s at 0x2a8, 0x2b0, 0x2b8 and 0x2c0. The strength is then also multiplied by
   2^(−5.77·a′/180), a′ = min(a, 360 − a), but by no less than es.

## Cloud shadows (@0x594130)
With flags 0x1, 0x10 and 0x1000 set and 0x800 clear, a shadow ray that escapes upwards (called
from @0x5e3f40 in place of the sky colour) crosses the cloud sheets. Each sheet that is on
scales the light by (1 − density) × the ray's upward component, with the density the sheet is
drawn with. So solid cloud puts the sun out altogether, and even a clear patch dims a low sun.
vybe3d applies it to the sun only, and only in ray-traced renders.

Evidence: `beaut desert2` (cover 2.1, so solid cloud) shows no sunlight at all in Bryce; with
this rule its render error goes from 39.6 to 9.1, and no other CD scene changes.

## Haze and fog (@0x594620)
One routine serves every ray, in Bryce units. A ray that hits something uses the distance to
the hit. A ray that sees sky uses cloud height / (2·|d.y|).

**Fog** first, when fog height H and amount A are above 0, from 0.3906 to the distance t: the
depth at each end is max(1 − height/H, 0); thickness = mean depth × (t − 0.3906), times 10A
when A < 0.1; the colour blends towards the fog colour by
min(thickness / (19.53 − 18.53A), 1).

**Haze** next, when its amount a is above 0. A ray going up only counts as far as
cloud height / (2·d.y). With x = max(distance − 4.883, 0) / (390.625 − 76.17a), each channel
blends towards the haze colour by 1 − e^(−k·x), where k = (kr, 1, kb) · (1 − e^(−2.4a)),
kr = 1 + (max(2 − 4|e|, ½) − 1)·L, kb = 1 + (max(4|e|, ½) − 1)·L, and L is the mean of the
haze colour's channels. So distance turns blue under a high sun and red under a low one.
(vybe3d keeps the divisor at least 1; amounts past 5.1 would make it negative.)

**Sun tint** (flag 0x2000 for haze, 0x200000 for fog): before blending, the colour moves
towards the sun's disc colour by B·max(d·s, 0), where B is the product of the two sun-link
amounts (f64 0x2d8 and 0x2e0). On the other side it moves towards
min(−e·(½, ½, 0.625), c) + c, with c = (0.374, 0.374, 0.438), by 0.85·B·max(−d·s, 0).

The dome colour wash isn't part of either routine.

## Cloud layers (@0x5913c0, set up at @0x58ef90)
Only rays going up see them. Positions are in Bryce units and frame; each layer is a flat
sheet, met at distance *t* = (height − eye height) / d.y, which is negative for an eye above
the sheet (the ray still reads it; `TheLight`'s camera is four times its height up), and sampled at
`(u, w) = (eye + t·d + k·offset) · frequency · 0.00256` from the horizontal components.

The offset is the clouds' drift, which Bryce works out from the wind over time (@0x597540).
Without animation tracks for both `Sky_eWindDir` (40) and `Sky_eWindSpeed` (41) it is zero,
and the value stored at 0x130 is left over: `syncro velo` stores 1294 but renders with none.
With flag 0x80000 the camera's x and z are also subtracted from each layer's offset
(@0x58ffaa; not implemented).

| layer (flag) | height H | k | texture | sample points | density |
|---|---|---|---|---|---|
| "cumulus" (0x20), drawn first | cloud height + 24.41 | ½ | 0x1f4 | (u + w/2, w, H) | clamp(cover + (v − ½)·amplitude, 0, 1) |
| "stratus" (0x40), in front | cloud height | 1 | 0x1f8 | (u + 360.3, w + 360.3, H) | d = cover + (2v − 1)·amplitude, drawn if > 0 |

*v* is the texture's value. With flag 0x400000 the third coordinate is 34.18 and 9.77 instead
of each sheet's height. Flag 0x80000 (the clouds move with the camera) isn't implemented; no CD
scene that draws clouds sets it.

**Break-up.** Both densities are then multiplied by 1 − s·(1 − n) (the high sheet's before it
is clamped), where s is `Sky_eWindTurb` (0x358): traced in `Storm`, and changing that field in a
copy of the scene changes what the renderer holds. n is 0.8 × the sum of RND Linear noise (3D)
at (u·m/b, c/b, w·m/b) times b, for b = 1, ½, ¼ … while b > 0.001, clamped to 0..1; (u, w) are
the sheet's sample coordinates before any shift, and m is 40 for the high sheet and 20 for the
low one. c comes from a value that was 0 in the traces; vybe3d uses 0.

**Colours**, with e = sun.y, disc and halo the sun's colours, and
moon = min((0.5, 0.5, 0.625)·(−e), (0.374, 0.374, 0.438)):

- dusk = HLS(trunc(255 + 150e) mod 255 / 255, 0.51, 1), and w = 2^(−14.427·|e|).
- body = (cumulus colour + (dusk − cumulus colour)·w) × (1 + 3e if e > −0.125 else 0.625).
- shade = ambient colour (0x1a8) + (dusk − ambient colour)·0.75w.
- lit = disc if e ≥ 0 else moon.
- high = disc blended towards moon by clamp(−4e, 0, 1). (It takes the place of the cirrus
  colour, which the sky doesn't use.)

**The cumulus sheet** is `lerp(high, horizon, (1 − |d.y|)⁴)` over the sky by its density, where
*horizon* is the working horizon colour above.

**Animated values.** Bryce renders an animated sky value from its `Sky_e*` track, not from the
sky record. In copies of `Storm`, changing cover or amplitude in the record changed nothing;
changing the track keys did. Colour changes in the record did take effect. A track is its own
resource: byte-order marker, key count at 0x8, keys from 0x94 (scalar keys 0x34 bytes, colour keys
0x38), each with its time (f64) at +0 and its value at +0x2c. vybe3d reads the record; the two
agree for `Storm` at its saved time (other scenes not checked).

**The stratus sheet**, with f = (d·sun + 1)/2 and d the density (at most 4):

1. v₂ = the texture at (u/2, w/2, H), v₃ = at (u, w, H/2) (without the 360.3 shift).
2. colour = lerp(shade, lit, clamp(f² + v₂ − ½)), then lerp(body, that, clamp(2v₃ − 0.6)).
   A texture with a bump output then lights the sheet: colour × clamp(1 + 2 n·s, 0.125, 1.5),
   n the bump gradient of the v₃ read, taken as it is in the texture's space, and s towards
   the sun. `old canyon`'s does (traced: its gradients match ours).
3. colour × (1 − 0.15d − ½f).
4. Thin cloud near the sun shines: lerp(colour, lit, clamp((1 − d)·f²)).
5. It goes over what's behind by min(d, 1).

## The light on objects (@0x58ef90)
The same routine that works out the sky's colours leaves on the sun object the light that
objects get, which its lighting method (vtable 0x62b4c0, slot +0x1b4, @0x5a0270) hands back:

- **Sun up** (direction y ≥ 0): the sun's direction and disc colour.
- **Sun down:** a moon. The direction is the sun's reversed, and the colour is
  (0.5, 0.5, 0.625) × −y, at most (0.374, 0.374, 0.438). The sky still draws the sun where it
  is.
- **Intensity:** the sun's stored intensity × 1.1255 (constant @0x62a9f0), either way.

vybe3d takes the sun-up colour from the sun's light colour (0x284) rather than its disc
colour; the two differ in only two CD scenes, and their renders score the same either way.

**Sky light colour** (sky flag 0x100; scene record 0x33c). In Custom mode it's the dome colour
(0x188). Otherwise it's ½·(dome + 0.2·(2 × sky colour + halo colour + cloud colour + the
light colour above)). Bryce adjusts the halo and cloud colours for the sun's height first;
vybe3d uses the stored ones.

Evidence: over the CD scenes these rules take the median render error from 19.4 to 14.8 (the
moon and intensity), and `Et eggs`, whose dome colour is white, from 46.2 to 24.7 (the sky
light).

## `C3dSunLight` (0x380 bytes)
This class inherits from the generic object (`Obj_e*` channels 0–6, writer @0x578b60, block 0x108–0x27f; layout TBD in `object.md`) and from the light (writer @0x55e200).

| Off | Type | Field |
|---|---|---|
| 0x280 | u32 | light block version (1) |
| 0x284 | rgb | Light_C, light colour |
| 0x290 | f64 | Light_Int, intensity |
| 0x298 | f64, f64 | unknown (1.0, 0.0 on the CD) |
| 0x2a8 / 0x2ac | u32 | gel texture class tag / resource id |
| 0x2b0 | u32×4 | channel handles 7–10 |
| 0x110 | u32 | object flags: bit 0x100 = the light is switched on. Bryce's object lighting (@0x5e2680) skips lights without it, the sun included; clear only in `statue` and `Skeleton Dream` among the CD scenes. vybe3d reads a switched-off sun as intensity 0 |
| 0x340 | u32 | sun block version (1) |
| 0x344 | rgb | SunL_eDiscClr, sun disc colour |
| 0x350 | rgb | SunL_eHaloClr, halo colour |
| 0x35c | f64×3 | SunL_eSunVctr, unit direction to the sun, in Bryce's left-handed frame (z away from the viewer). With sky flag 0x200 it's relative to the camera: x right, y up, z ahead (@0x58ef90 rotates it by the view) |
| 0x374 | u32×3 | channel handles 11–13 |

## Library grouping
In a `.bsk`, each preset is several resources sharing one id: `C3dBaseSky`, `C3dSunLight`, `CPresetDescr` (preset name as a NUL-terminated string at offset 0, 321 bytes), and `skyprevcimage` (Bryce's 130×86 rendered thumbnail, `rle2`: `preview.md`). The cloud `C3dTexture`s are referenced by id from the sky.
