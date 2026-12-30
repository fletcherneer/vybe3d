# `.vybe` — vybe3d project file

vybe3d's own document format (our design, not a Bryce format). Reader/writer:
`crates/vybe-core/src/project.rs`.

## Container

A standard zip archive (deflate) with the extension `.vybe`. Any zip tool can open it.

| Entry            | Required | Contents                                                       |
|------------------|----------|----------------------------------------------------------------|
| `manifest.json`  | yes      | `{"format": "vybe3d project", "version": 9, "generator": "vybe3d 0.1.0"}` |
| `scene.json`     | yes      | the scene (below)                                              |
| `thumbnail.png`  | no       | RGBA/RGB PNG of the viewport at save time, ≤ 320 px wide (Open Recent shows it) |
| `meshes/<n>.mesh`| no       | geometry for `embedded` objects (below)                        |
| `terrains/<n>.r16`| no       | an edited terrain's heights: `size`² little-endian u16, row by row |
| `pictures/<n>.png`| no      | the user's own pictures (8-bit RGBA, at most 2048 px a side)   |

Readers refuse a `format` other than `"vybe3d project"`. They also refuse a `version` newer
than the one they write, with a "made by a newer vybe3d" message. Version 2 added object
materials; version 1 files still load (below). Version 3 added infinite planes, version 4 object skew, `ground` and lights, version 5 pictures, version 6 scene textures, version 7 groups and, on the sky, `origin` (the library scene it came from) and `clouds`
(cloud textures that no library file holds). Version 10 added `cut_from` on objects and `gel` on
lights. Version 9 added edited textures (below). Version 8 added edited terrains: the source
`{ "kind": "terrain", "grid": "terrains/0.r16", "size": 128, "clip": [0, 65535], "lattice": false }`
(`clip` is the lowest and highest height shown). Entries they don't know are
ignored. Size caps: JSON 64 MiB, a mesh 1 GiB, the thumbnail 8 MiB,
a picture 64 MiB.

Saving is atomic. The writer writes `<file>.saving` next to the target and then renames it over
the target, so a crash never leaves a half-written project.

## `scene.json`

```json
{
  "objects": [ /* bottom layer first */
    { "id": 1, "name": "Ball",
      "source": { "kind": "primitive", "name": "Sphere" },
      "position": [0, 10, 0], "rotation": [0, 0, 0], "scale": [10, 10, 10],
      "material": { "preset": { "library": "Metals", "name": "Polished Gold" },
                    "material": { /* vybe_formats::material::Material fields */ },
                    "preview_color": [0.8, 0.66, 0.2] },
      "visible": true, "locked": false }
  ],
  "sky": { "preset": { "library": "Sky Presets", "name": "Caribbean Clear" },
           "sky": { /* vybe_formats::sky::Sky fields */ },
           "sun": { /* vybe_formats::sky::SunLight fields */ } },
  "camera": { "yaw": 0.6, "pitch": 0.2, "distance": 110, "target": [0, 8, 0], "fov_deg": 55 },
  "ground": false,
  "lights": [
    { "name": "Spotlight 1", "kind": "spot", "falloff": 1.5, "color": [1, 1, 1],
      "intensity": 20, "matrix": [[5,0,0,0],[0,5,0,0],[0,0,5,0],[10,40,0,1]], "visible": true }
  ]
}
```

- `source.kind` is `primitive` (by shape name), `library` (`path` relative to the imported
  library; a terrain inside a scene file there is `<scene>.br3#<object id>`), `embedded` (`mesh`, an entry in the zip) or `plane` (`name`: `Ground plane`,
  `Water plane` or `Cloud plane`). A plane's geometry is implied and only `position[1]`, its
  height, counts: its rotation and scale are kept but ignored.
- `id` stays the same across saves and duplicates never reuse one. On load, `0` and clashing
  ids are renumbered.
- `lights` (optional, version 4): lights besides the sun, from Bryce scenes. `kind` is
  `point` or `spot`; `matrix` (four columns) places the light, and for a spotlight shapes its
  cone (apex at y = 1, base of radius 1 at y = −1, shining down); `falloff` is how a spotlight
  fades towards its edge; `dimming` is how it weakens with distance (`squared` or `none`; absent
  means linear) `shadows` is `false` when it casts none, and `glow` is the material of a visible light (absent for other
  lights): such a lamp is also drawn as a ball (a spotlight: its cone) of its own size, and makes beams in light volumes. `gel`
  (optional, version 10) is a radial light's textured material, stored like an object's: it colours
  the light by direction. Unknown kinds or dimmings and numbers that aren't finite are refused.
- `camera.roll` (optional, version 4): radians the camera leans to the right around its view;
  absent means level.
- `camera.shift` (optional, version 4): lens shift `[x, y]` in normalised device coordinates
  (2 is the whole width or height), from a Bryce camera's pan. Absent means none.
- `ground` (optional, version 4): `false` when there's no ground at y = 0 unless a ground plane
  is added, as in Bryce's scenes. Absent means the usual vybe3d ground.
- `rotation` is in degrees, applied Y, then X, then Z.
- `group` (optional, version 7) is `{"id": …, "name": …}`: objects sharing an id are the parts
  of one model. A `library` path may name part of a file: `scene.br3#<object id>`, or
  `models.obp@<model id>#<object id>` for a model library.
- `cut_from` (optional, version 10): the primitive (`"Cube"`, …) an embedded mesh was cut from,
  so its textures still wrap it as one.
- `cuts_ground` (optional): `true` for an object that opens a hole in the ground when
  rendered. Absent means not.
- `skew` (optional, version 4) is a 3×3 matrix as three columns, applied in the object's own
  space before `scale`: shear from a Bryce scene that rotation and scale can't express. Absent
  means none.
- `material.material` holds every field of the decoded Bryce material (docs/formats/material.md):
  colour channels as `{"color": [r, g, b], "source": …, "textures": […]}`, value channels with
  `"value"` instead of `"color"`. Colours are display RGB 0..1, as Bryce stores them. Missing
  fields take Bryce's default material; numbers that aren't finite are reset and colours clamped.
  `preset` records where it came from (for Revert): library, name and, since names repeat
  within a library, `id`, the preset's resource id in that file (found by name when missing,
  as in older projects); `preview_color` is the average colour of
  Bryce's preview of that preset, which stands in for picture textures and for presets whose
  library is missing.
  Texture references are resource ids in the preset's library: the textures themselves are
  never stored in the project.
- `material.picture` (optional, version 5) is the picture the user put on the object:
  `{"name": "label", "mapping": 2, "scale": [0.04, 0.04, 0.04], "image": "pictures/0.png"}`.
  `mapping` is 2 (around the shape) or 0 (flat), `scale` × 17 + 1 is the number of repeats (`offset`,
  optional, shifts it in images)
  across and up. The channels that show it are in `material.material`, as texture references
  with id 4294967295. Objects showing the same image share one entry. Pictures of a library
  preset are read from the library again after opening.
- `material.scene` (optional, version 6) is a Bryce scene file in the library, relative to the
  data directory (`cd/.../x.br3`). The procedural textures and pictures the material refers
  to by resource id are read from it, so none of them are stored.
- `material.edited` (optional, version 9) is a list of `[id, texture]`: textures the user changed
  or made. They stand in for the texture of that id wherever it would otherwise come from, and are
  stored in the project even when the original is in the library.
- `material.textures` and `material.pictures` (optional, version 6) hold what came with a
  material from a scene outside the library, which counts as the user's own, like its
  terrains: `textures` is a list of `[id, texture]` (the decoded fields, texture.md) and
  `pictures` a list of `[id, picture]` in the shape of `material.picture`. A texture with no
  or more than three components, or noise fields out of range, is refused.
- Version 1 objects have `"color": [r, g, b]` instead of `material`. They load as Bryce's default
  material in that colour. An object with neither gets the default for its geometry.
- `visible` defaults to `true` and `locked` to `false`.
- `sky.sky` / `sky.sun` hold every field of the decoded Bryce sky (docs/formats/sky.md). Colours
  are `[r, g, b]` arrays, and missing fields take their defaults. `preset` only records where
  the sky came from (for Revert in the sky editor), because the settings themselves are stored
  in full.
- `sky` and `camera` are optional.

### Object sources

| `kind`      | Field  | Meaning |
|-------------|--------|---------|
| `primitive` | `name` | A built-in shape: Sphere, Cube, Cylinder, Cone, Torus, Pyramid, Disc, Square. |
| `library`   | `path` | An asset from the user's Bryce library, as a `/`-separated path relative to the data directory (e.g. `cd/OBJ Models/oldtree.obj`). |
| `embedded`  | `mesh` | The name of a `meshes/*.mesh` entry in this archive. |

Library assets are **referenced, never embedded**: project files contain no Bryce CD data, so
they can be shared freely. A reader resolves the path against its own data directory and
accepts only plain path components (no `..`, no root). If the asset is missing, the object
loads as a placeholder box and keeps its `library` source, so saving again doesn't lose the link.
Files imported from outside the library are embedded, as are the user's own pictures. Objects that share one mesh share one
entry.

## `.mesh` blob (little-endian)

| Offset   | Size     | Field |
|----------|----------|-------|
| 0        | 8        | magic `VYMESH\0\x01` |
| 8        | 4        | `n`, the vertex count (u32) |
| 12       | 4        | `m`, the index count (u32, a multiple of 3) |
| 16       | 12·n     | positions, f32×3 |
| …        | 12·n     | normals, f32×3 |
| …        | 12·n     | vertex colours, f32×3 |
| …        | 4·m      | triangle indices, u32, each < n |

The total size must equal `16 + 36·n + 4·m` and every float must be finite. Anything else is
rejected.
