# Terrains (`C3dHeightField`)

How Bryce stores a terrain and turns it into a surface when rendering. Implementation:
`crates/vybe-core/src/import.rs` (`terrain_mesh`). Work in progress: storage is only partly
decoded (see the end).

## Class
`C3dHeightField` (name string @0x634a3c) has its vtable at @0x6290c0. Slot 6 (@0x551640)
returns the class name. Slot 3 (@0x551650) returns its type code. The grid object hangs off
object offset 0xb40, and a small helper @0x551620 gives its byte size as width × height × 2:
one unsigned 16-bit height per vertex.

## Heights
A vertex's height is its 16-bit value minus 32767.5 (the double @0x628fc0), so heights are
centred on zero. Grid x and z run from −n/2 to n/2 in whole steps. The lookups clamp
out-of-range indices to the edge (@0x555680 builds a vertex position this way, @0x555700
returns a clamped height).

## Storage
In scene (`.br3`) and object library (`.obp`) files, a `C3dHeightField` payload is the 0x280-byte
shape block (docs/formats/scene.md) followed by the grid block. Decoded from every terrain on the
CD (127 grids in 22 files, both byte orders):

| Off | Type | Field |
|---|---|---|
| 0x280 | u32 | version (1) |
| 0x284 | u32 | 0 |
| 0x288 | 6 × f64 | box in grid units: x, height, z minimum, then maximum (±(n/2 + 0.01), ±32767.51; ±65535.01 in height for a lattice) |
| 0x2d0 | 2 × f64 | clipping bracket, lower and upper, as fractions of the full height (−0.0001 and 1.0001 when nothing is clipped) |
| 0x2e0 | u32 | n, samples per side (64, 128, 256, 512 or 1024 on the CD) |
| 0x2e4 | u32 | 1 for a symmetrical lattice (only in object libraries), else 0 |
| 0x2e8 | u32 | packing: 0 = raw, or the tag 0x726c655f (bytes `_elr`) = run-length encoded |
| 0x2ec | u32 | packed byte length (when packed) |
| 0x384 | – | the grid, row by row |

- **Raw:** n² unsigned 16-bit heights in the payload's byte order (payload size 0x384 + 2n²).
- **Run-length encoded:** pairs of big-endian u16 (count, height), *big-endian even in
  little-endian payloads*. The counts add up to exactly n² in every CD grid and the pairs fill
  the packed length exactly. Terrains drawn on a black background (towels, lattice shapes)
  pack small: a 256² grid in 1684 bytes.

The origin matrix of a terrain scales grid units to a unit box: x and z by 1/n, height by
1/65535 (1/256 and 1.5259e−5 for a 256² grid), so the object's placement then sizes it like
any other shape. Evidence: Terrain1's terrain, placed this way, matches Bryce's render of the
scene ridge for ridge.

**Clipping:** samples whose height (as a fraction of 65535) falls outside the bracket are cut
out of the render (the user guide's Clipping Bracket). vybe3d drops each triangle with a
clipped corner. A tutorial towel (bracket 0.0117–1.0) keeps only its raised shape.

## Surface: two flat triangles per cell
The ray–terrain test for one cell (@0x5dc8c0) intersects two planar triangles. With the cell
spanning x₀..x₀+1 and z₀..z₀+1 (the constant −1.0 @0x62c7d8 is subtracted from x₀):

- first triangle: x ≥ x₀, z ≥ z₀ and x + z ≤ x₀ + z₀ + 1, through corners (x₀, z₀), (x₀+1, z₀)
  and (x₀, z₀+1);
- second triangle: the rest of the cell, x + z ≥ x₀ + z₀ + 1.

So every cell is split along the **same** diagonal, from (x₀+1, z₀) to (x₀, z₀+1). The split
never adapts to the terrain. Before testing the triangles, the cell is skipped if the ray's
height range misses the cell's lowest-to-highest corner range.

A double-sided variant (@0x5dd440) tests four triangles: the same pair, plus a mirrored pair
whose normals are flipped (the normal code below negates for triangles 2 and 3).

## Shading normal: smooth, from the grid
The normal used for shading is **not** the triangle's (@0x5de8c0). For each of the cell's four
corners it takes a central difference of the clamped neighbouring heights,

    n = normalize(−2·(h[x+1] − h[x−1]),  4,  −2·(h[z+1] − h[z−1]))

(the squared length adds 16, the constant −16.0 @0x62c7f8 being subtracted), in grid units
(cell size 1, heights in 16-bit steps). It then interpolates the four corner normals
bilinearly by the hit's position inside the cell, and normalizes the result. Shading is
therefore smooth across triangle and cell borders, while silhouettes and shadows follow the
flat triangles.

## New terrains and pictures
A new terrain (@0x555800) gets a **128 × 128** grid (it allocates 0x8000 bytes and stores the
size 0x80), filled from an 8 × 8 grid of random values that is then grown to full size.

Applying pictures in the Terrain Editor (the "pictures apply" handler near @0x4e7744):
1. An image the size of the terrain's current grid is created, and the source picture(s) are
   drawn into it with Axiom's `CImage::Resample` in mode 1 (@0x4e7b60), then blended.
   `Resample` copies unchanged when the sizes match (`ResampleCopy`). Otherwise mode 1 is
   bilinear: `BilinearScDown` averages the block of source pixels behind each target pixel (a
   256² picture into a 128² grid takes the mean of each 2 × 2), and `BilinearScUp` interpolates.
2. The image is desaturated, then copied into the grid (@0x556360): each height is the mean
   of the pixel's three channels. Rows are copied bottom-up, so grid row 0 is the picture's
   last row.

So with the default grid, a 256² picture (all of the CD's Terrain Maps are about that size) is
averaged down to 128², which rounds off sharp crests. Larger grids are a choice in the
editor's resolution menu.

## What vybe3d does
Two surfaces, chosen by `TerrainSurface` in `crates/vybe-core/src/import.rs`:

- **Bryce** (exact): `fit_to_grid` resamples the picture to the 128² grid the same way
  (copy, block average or bilinear), and `terrain_mesh` builds the same triangles (fixed
  split) with Bryce's central-difference normal at every vertex, edges clamped the same way.
  The GPU preview blends vertex normals across each triangle rather than bilinearly across the
  cell, so its shading is close to Bryce's but not identical.
- **Smooth** (the default, a deliberate improvement): `smooth_grid` evaluates the full
  picture as a uniform cubic B-spline surface at twice its resolution (at most 512²), then
  builds it the same way. Bryce's surface renders a coarse picture of a sharp shape (the CD's
  concentric-ring maps, for instance) with crests that ripple from pixel to pixel. The
  B-spline filters that ripple out and keeps broad shapes, at the cost of slightly lower
  sharp peaks.

## Open questions
- **Lattices.** Decoded (flag at 0x2e4) and drawn as the surface mirrored below its base; not
  checked against a Bryce render yet (none of the CD scenes has one).
- **Orientation.** Grid rows run bottom-up through the picture, but how grid x and z map onto
  the world (and so which way the fixed diagonal runs relative to the picture) is not traced
  yet. vybe3d keeps the picture's top row at the back.
- **Value scale.** Whether image channels reach the grid as 8-bit or widened to 16-bit. It
  does not change the shape, since heights are rescaled to the terrain's height.
- **Resolution menu.** The sizes the Terrain Editor offers besides 128.
- **Proportions.** The library terrains' object scales put height at 4–26% of width (mostly
  7.5–12.6%), from `Obj_eScale` (three big-endian doubles at 0xc0 in the Mac files).
  vybe3d places new terrains at 10%.
