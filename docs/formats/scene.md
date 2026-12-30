# Scenes: `.br3` documents

A Bryce scene is a CCmF container (`ccmf.md`) holding the object tree, the objects, their
materials and textures, the sky and sun, the cameras and the animation tracks. Decoder:
`crates/vybe-formats/src/scene.rs`, verified on all 54 scenes on the CD. Addresses are in
`Bryce 3D.exe`.

Materials (`material.md`), textures (`texture.md`), the sky and the sun (`sky.md`) use the same
payloads as in preset libraries. In a scene the sun has its own resource id, not the sky's.

## Object types
Bryce numbers its document object classes; the class-name table @0x62d050 is indexed by that
number, and the per-type loader @0x60b3c0 switches on it to pick each class's creator:

| # | Class | # | Class | # | Class |
|---|---|---|---|---|---|
| 0 | C3dCube | 9 | C3dCylinder | 18 | C3dSphereLight |
| 1 | C3dSphere | 10 | C3dCircle | 19 | C3dConeLight |
| 2 | C3dPlane | 11 | C3dSquare | 20 | C3dCylLight |
| 3 | C3dSlab | 12 | C3dBaseMaterial | 21 | C3dCubeLight |
| 4 | C3dHeightField | 13 | C3dTexture | 22 | C3dPyrLightType |
| 5 | C3dCone | 14 | CPictTexture | 23 | C3dBaseCamera |
| 6 | C3dTorusType | 15 | C3dCImage | 24 | C3dGroupType |
| 7 | C3dTriMeshType2 | 16 | C3dBaseSky | 25 | matprevcimage |
| 8 | C3dPyramid | 17 | C3dSunLight | 26 | brycedocset |

`brycedocset` is empty (0 bytes) in every CD scene.

## The object tree: `C3dRootObjList`, `C3dObjList`
One `C3dRootObjList` (resource id 1) lists the scene's top level; each group's members are in a
`C3dObjList` with the group's own resource id. Both have the same layout (no 0x108 object header):

| Off | Type | Field |
|---|---|---|
| 0x0 | u32 | byte-order marker (as in every payload) |
| 0x4 | u32 | version (1) |
| 0x8 | u32 | entry count |
| 0xc | 16 B × count | entries |

Each entry is `u32 category, u32 class, u32 resource id, u32 members`. `category` and `class`
are four-character codes stored as u32s, so they read byte-reversed in the file: the category is
`camr` for cameras and `3dob` for objects; classes seen are `base` (camera), `cube`, `sphr`,
`plne`, `cone`, `cylr`, `hfld`, `grou` and others per type. `members` is the id of a `C3dObjList`
with the same id as the object, or 0. Groups list their members there, and so does any object
that others are linked to (in *Calypso SpaceBase* a sphere has a group of cone lights linked to
it). Categories seen: `camr` cameras, `3dob` objects, `lght` lights.

The root lists the cameras first: the scene's `perspective` camera, the six orthogonal views,
`director` and `dot0`–`dot7`, plus any saved camera positions (up to 53 cameras in a scene, some
names repeated). Then come the objects.

## Objects (shapes, groups, lights, cameras)
Every object payload starts with the common 0x108-byte header (`sky.md`), then the object block
written by @0x578b60 (read back by @0x578390, which only byte-swaps each field). Offsets are
absolute:

| Off | Type | Field |
|---|---|---|
| 0x108 | u32 | version (1) |
| 0x10c | u32 | flags. 0x800: the object follows a path. 0x20000000: the current (rendering) camera, set by the camera writer @0x5314c0 |
| 0x110 | u32 | more flags (0x10000000 on objects inside a group) |
| 0x114 | u32 | material class code (`base` = C3dBaseMaterial, 0 = none) |
| 0x118 | u32 | material resource id |
| 0x11c | 12 × f64 | **origin matrix** (see below) |
| 0x17c | 12 × f64 | **placement matrix** (see below) |
| 0x1dc | u32 | unknown |
| 0x1e0 | u32 | wireframe colour, 0x00RRGGBB |
| 0x1e4 | 7 × u32 | resource ids of the object's animation tracks, by channel (0 = none) |
| 0x200 | u32 | path-related value (object +0x6a0, channel 1) |

The block is 0x178 bytes, so a plain shape payload is 0x280 (640) bytes. Groups add 4 bytes,
cameras a camera block, and terrains and meshes their geometry.

### Placement
Both matrices are four rows of three doubles: the object's x, y and z axes, then a translation.
A point `p` in the object's own space maps to `p.x·row0 + p.y·row1 + p.z·row2 + row3`.

- The **placement matrix** (0x17c) is the object's position, rotation, scale and shear at the
  document's current time, relative to its parent group.
- The **origin matrix** (0x11c) is a translation by the object's origin point (its `Obj_eOrigin`
  value): the offset of the object's own space from its pivot. Terrains also carry their grid
  scaling here.

So an object's space maps to its parent's by the origin matrix, then the placement matrix. Its
children (group members and linked objects) hang off its placement matrix only: the origin shifts
the object, not what it carries. In *torus ballet* the second torus, linked to the first (origin
4 up its own z), is only where Bryce draws it when that origin is left out. A path's points are
different: they're in the path's own space, so its origin applies to whatever rides it. Evidence: in *random spheres* all 20
spheres have position keys (0, 1, 0) at time 0 and an identity placement translated by 1 in y,
and Bryce's render at time 0 shows them all in one place; the scene's camera has origin
(0, 3, −14.142), which this rule turns into an eye at (10, 3, −10) facing the spheres, as in
Bryce's render. A beach ball with origin (1.634, −1.544, 4.912) has exactly that translation in
its origin matrix.

Bryce's world is **left-handed**: x to the right, y up, z away from the viewer. vybe3d's is
right-handed, so opening a scene negates z: points map to (x, y, −z) and each linear part L to
F·L·F with F = diag(1, 1, −1), which keeps rotations proper and shapes unmirrored. Evidence: read
as right-handed, every render comes out as the mirror image of Bryce's (AnimateTutor's umbrella
and floats on the left instead of the right).

Primitives in their own space: sphere radius 1, cylinder and cone y −1…1 with radius 1
(AnimateTutor's umbrella cone, sphere and floats line up with Bryce's render to a few pixels at
640 × 480), but the **cube spans ±0.5**. Evidence for the cube: in the Boolean Arches model,
the cubes and cylinders that cut its openings have matching sizes only then (a cylinder of
radius 1.52 and half-length 2.56 over a cube scaled 3.03 × 3.03 × 5.12), and 17 cubes in CD
scenes rest exactly on the ground at that size, none at ±1.

### Hidden objects
Bit 0x01 of the flags word at 0x110 marks an object that isn't drawn, though its children are.
Evidence: the spheres other things are linked to (`Et eggs`' camera parent among them) carry it,
and Bryce's renders don't show them. The bit 0x20 of the word at 0x10c, set on the same spheres,
is not it: Earth's globe has it and is drawn (it's probably the selection).

### Booleans
Bits of the flags word at 0x110 say what an object does within its group: 0x08 positive,
0x10 negative, 0x20 intersect, none of them neutral. A negative member's volume is taken from
the group's positive members, and intersect members limit them to what's inside any one of them
(Et eggs' shell pieces are a terrain intersected with seven scattered spheres); neutral
members are left alone, and negative and intersect members aren't drawn. Positive members
merge: a surface inside a fellow positive member isn't there. That matters where the other
member is see-through, so vybe3d merges with see-through spheres, cubes and cylinders: it drops
a member wholly inside one, and trims the inside part off primitives that stick out (terrains
and meshes are left whole). Evidence: the cones inside *syncro velo*'s glass sphere don't show
in Bryce's render, nor does the floor inside *City Desert Dusk Landing*'s domes, and no ray
Bryce lights lands on the middle of the panes through them. Objects outside any
group never cut each other, and a loose negative or intersect object is just not drawn
(`Kairock` has a positive cube and a negative terrain side by side; Bryce's render shows the
cube whole). An infinite plane's Object Space textures are read at (point − plane position) / (20 × its
scale) in Bryce units (traced in `sulfur planet`: a cloud plane at (0, 20, 40.5) with scale 0.4
and texture scale 0.125 reads its texture at (point − position) / 64, and at y = 0).

A ground plane in
such a group can't be cut as a mesh: vybe3d brings the negative member along marked as cutting
the ground, leaves the ground open inside it and draws only what of it lies underground (the
walls of the hole). `Et eggs` has such cracks in its sand. Bryce under Wine renders them narrower, with
black walls, and drops much of the egg shells (their shadows stay), but the movie beside the scene
on the CD ends on whole shells and the same wide cracks as vybe3d. Why Bryce differs isn't known. Members may be
groups, which are evaluated the same way first. A cut face wears its cutter's material
(`Et eggs`: plain green terrain cut by marbled spheres renders in Bryce as marbled eggs among
green shell pieces). vybe3d makes such a surface an object of its own where the two materials
differ. An imported mesh that isn't watertight is only trimmed (its faces are clipped, and
none of the cutter's are added): TheLight's lightning, an open mesh with 546 unmatched edges, is
kept inside its glass by an intersecting sphere. Evidence: the model libraries' previews (the Wagon Wheel's rim is a cylinder less a
smaller negative one; the Wrench's jaws are negative groups).

### Object libraries (`.obp`)
Each model has one `C3dRootObjList`; its `objpresetdesc` (the name, NUL-terminated) and
`objprevcimage` (Bryce's 96 × 96 picture of it) share that resource id. Ids are unique only
within a model: a model's resources are written together, ending with its `objpresetdesc`, so
they are the ones whose data entry lies after the previous description's and no later than its
own. A few resources of a model saved again lie further back (the Umbrella's group in the
installed program's `Tutorial.obp`), so ids a model lacks are looked up in the rest of the file.

### Imported meshes: `C3dTriMeshType2`
After the common object header and shape block, at 0x280 (all 166 on the CD, in scenes and
object libraries, fit this to the byte):

| offset | type | meaning |
|--------|------|---------|
| 0x280 | u32 | version: 1 or 2 |
| 0x284 | u32 | number of points |
| 0x288 | u32 | number of smoothing normals (0 = faceted) |
| 0x28c | u32 | number of faces |
| 0x290 | u32 | number of picture coordinates (0 in version 1) |
| 0x294 | 6 × f64 | bounding box, minimum then maximum, 2% larger than the points |
| 0x35c | points × 3 f64 | points, in the object's own space |
| then | normals × 3 f64 | unit normals |
| then | coordinates × 8 bytes | picture coordinates (not decoded) |
| then | faces × 64 or 76 bytes | faces |

A face is three point indices, three normal indices, in version 2 three picture-coordinate
indices, the face normal (3 × f64) and four more u32s (not decoded). In all 101,559 faces
(b − a) × (c − a) points along the face normal, in Bryce's coordinates; mirroring z for vybe3d
therefore swaps two corners. The placement matrices apply to the points as they are. Evidence:
duck, TheLight and Skeleton Dream render with their meshes where Bryce draws them.

### Torus: `C3dTorusType`
After the shape block, a 0x14-byte block at 0x280 (payload 0x294 = 668 bytes):

| Off | Type | Field |
|---|---|---|
| 0x280 | u32 | version (1) |
| 0x284 | f64 | tube radius |
| 0x28c | f64 | ring radius (centre of the tube) |

The outer radius is their sum: 2 for most CD tori (0.5 + 1.5 by default, other pairs summing to
2 where the torus was reshaped in its editor, which keeps the outer size), 4 for a few. The
radii are in the torus's own space, before placement: AnimateTutor's floats (1.1, 2.9, scaled
0.27) match Bryce's render only with them used as they are.

### Lights: `C3dSphereLight`, `C3dConeLight`, …
Every light class writes a 0xc0-byte light block after the shape block (writer @0x55e200; channel
switch @0x55de00; the channel names `Light_C`, `Light_Int`, `Light_Rad`, `Light_ShAmb` are listed
in reverse channel order, as the torus's `Tor_eMinorRad`/`Tor_eMajorRad` are):

| Off | Type | Field |
|---|---|---|
| 0x280 | u32 | version (1) |
| 0x284 | 3 × f32 | `Light_C`, colour (channel 7, object +0xb30) |
| 0x290 | f64 | `Light_Int`, intensity (channel 8, object +0xb40): 3.4–20 on the CD |
| 0x298 | f64 | 1.0 in every CD light |
| 0x2a0 / 0x2a4 | u32 | 0 in every CD light |
| 0x2a8 / 0x2ac | u32 | gel: the class code and id of a texture on the light, or 0 |
| 0x2b0 | 4 × u32 | track ids for channels 7–10 |

A sphere (radial) light is 0x340 bytes. A cone light (spotlight, writer @0x53c030) adds version
1 and `ConL_eFallOff` (f64, object +0xb60) at 0x340. The CD's square lights (`C3dCubeLight`) have
colour and intensity 0.

A square light is a cube in its own space (±0.5, like the cube). Where it is a positive member of
a group, its surface is part of the group's solid and Bryce draws it with its material (the
additive panes around the domes of *City Desert Dusk Landing*). On its own it isn't seen (the
64-unit one there, and *Techno City*'s four: Bryce never lights a ray on it).

How they light a point (the light's vtable slot +0x1b4, used by the lighting routine
@0x5e2680, see shading.md):
- **Radial** (@0x59cf60): colour × the light object's own diffuse colour (or a texture sampled
  around it when its material has flag 0x40, a gel), intensity as stored. The gel is the material's
  diffuse colour on a unit sphere in the light's own space, at the direction of the point being
  lit; it draws the spokes on the ground inside *City Desert Dusk Landing*'s domes. vybe3d reads
  gels on radial lights with a procedural texture.
- **Spotlight** (@0x539bc0): the point is taken into the light's own space, where the cone has
  its apex at y = 1 and a base of radius 1 at y = −1 (so the object's scale shapes the cone).
  Above the apex, or more than atan(½) off the axis (cosine 0.894427), there's no light.
  Inside, with *t* = (cos − 0.894427) / (1 − 0.894427): intensity × *t*^falloff (falloff 0 =
  even light to the edge, 1 = linear).
- Then the lighting routine divides by (*d* + 1), *d* the distance in Bryce units (the
  constant −1.0 @0x62c920 is subtracted from the distance), or by (*d* + 1)² with light flag
  0x80000000; flag 0x400 (the sun) has no falloff. Flag 0x200 marks a visible light (the light editor's surface or volume visible light).
  Flag 0x800 turns the light's shadows off (the
tests of bits 0x400, 0x800 and 0x80000000 in the lighting loops, e.g. @0x5e9f20).

vybe3d renders radial lights and spotlights this way (gels, visible lights and light from square
lights not yet).

### Animation tracks (`Obj_e*`, `Cam_e*`, …)
Object channels (switch @0x571f30, names @0x629dc0): 0 unused, 1 `Obj_ePathT`, 2 `Obj_ePosition`,
3 `Obj_eOrient`, 4 `Obj_eScale`, 5 `Obj_eShear`, 6 `Obj_eOrigin`. Each track is its own resource
(the class name is the channel name) with no object header. The key size depends on the channel:
0x5c for position and origin, 0x50 for orientation, 0x44 for scale and shear (from payload sizes).

| Off | Type | Field |
|---|---|---|
| 0x0 | u32 | byte-order marker |
| 0x8 | u32 | key count |
| 0x94 | key size × count | keys |

A key holds its time in seconds (f64 at +0), an interpolation code (u32 at +8, 2 in every key
seen), the value (at +0x2c; three doubles for position, scale, shear and origin; orientation
is a quaternion x, y, z, w) and, in position keys, an f32 −1.0 at +0x50. Its rotation's rows
(the images of the object's axes) are (1−2(y²+z²), 2(xy−wz), 2(xz+wy)), (2(xy+wz),
1−2(x²+z²), 2(yz−wx)), (2(xz−wy), 2(yz+wx), 1−2(x²+y²)).

The placement matrix usually holds the values at the saved time, but not always. In *torus
ballet* (saved at 10.04 s) the first torus is about 3° from its orientation key at that time,
and Bryce draws the key: its traced hit points fit a torus of radii 3 and 1 turned as the key
says, and no torus turned as the placement says. vybe3d therefore takes the position,
orientation and scale from a key at the saved time, for tracks of two keys or more. A track of
one key is left alone: several are far from what Bryce draws (a scale of 64 in *old canyon*).
Values between two keys aren't interpolated.

## Cameras: `C3dBaseCamera`
A camera is an object (its matrices place it; it looks along its own +z axis) followed by a
0xa8-byte camera block at 0x280 (writer @0x5314c0, channel switch @0x531b20):

| Off | Type | Channel | Field |
|---|---|---|---|
| 0x280 | u32 | – | version (1) |
| 0x284 | 3 × f64 | `Cam_eCraOrient` | orientation angles (radians) |
| 0x29c / 0x2a0 | u32 | – | two flags |
| 0x2cc | f64 | `Cam_eBank` | bank. The camera's matrices already hold it: vybe3d takes its roll from the up axis (−0.02 rad in `old canyon`, a tilt of up to 7 px) |
| 0x2d4 | f64 | `Cam_eFOV` | field of view, radians (1.047 = 60° by default) |
| 0x2dc / 0x2e4 | f64 | – | unknown (1.0 in every camera seen) |
| 0x2ec / 0x2f4 | f64 | `Cam_ePanX` / `Cam_ePanY` | pan |
| 0x2fc / 0x304 | f64 | `Cam_eZoomX` / `Cam_eZoomY` | zoom |
| 0x30c | 7 × u32 | – | track ids for channels 7–13 (the `Cam_e*` channels above, in table order @0x627b58) |

The payload is 0x328 (808) bytes.

**Zoom** (both values are equal in every CD camera) multiplies the tangent of the half field of
view: above 1 shows more, below 1 magnifies. Evidence: with it, the coast of B3d_Box_anim (zoom
2.25), old canyon's peaks (0.60) and Calypso SpaceBase's towers (1.21) fall where Bryce renders
them. Whether zoom also scales the pan is not settled (they differ by a few pixels at most).

**The picture's shape** comes from the document settings: the second entry of the `brycedocset`
resource (416 bytes) starts with width and height as u32s, big-endian in all 54 CD scenes; their
ratio equals the shape of Bryce's render of each (4:3, 1:1, 5:3, 1.74 and 2.19 occur).

**The angle the picture spans** from side to side is 0.8 × `Cam_eFOV`, whatever its shape (zoom
then multiplies the tangent of half of that); the vertical angle follows from the shape.
Measured, by scanning the framing against Bryce's renders: the cleanest 4:3 scenes (`Clouds`,
heir spinner, Terrain1, Lava lake) all fit best within 0.3% of this, and it also places
`Techno City` (5:3, zoom 0.355), Calypso SpaceBase (1.74, zoom 1.21) and old canyon (108°).

**Pan** slides the picture without turning the camera: by `panX` of the picture's width to the
right and `panY` of its height down. Evidence: TheLight's camera has pan (0.256, 0.101), and its
glass sphere sits that far right of and below where an unpanned camera puts it.

### Which camera renders
The camera list has a fixed layout in nearly every scene: 0 is the camera object (`perspective`,
flag 0x10000), 1–6 the orthographic views (`top`, `right`, …, FOV 0.175), 7 the Director's view
(`director`), and from 8 on the eight saved views (`dot0`…`dot7`, or `director`/`perspective`
once a view has been saved into them). Flag 0x40 is set on all of them except the Director.

The list's first place holds the view that was showing when the file was saved. When that
isn't the camera object, the camera object (flag 0x10000) is a `C3dBaseCamera` resource outside
the list. Evidence: `Et eggs` (`dot0` first) and `statue` (`top` first), whose renders match
the unlisted `perspective` camera; `wet dune2` keeps one too, unflagged.

A camera can be linked to an object, which makes it that object's child in the tree, placed
relative to it (`Et eggs`: `perspective` is a child of `Sphere 1`; its world position is what
Bryce renders from).

A camera following a path (flag 0x800) is a child of the `C3dPath` object, and its stored
translation isn't its position: it sits on the path at the document's saved time. `statue` was
saved at the end of its animation, and its camera's place is the path's last point, from which
Bryce renders it. vybe3d places such a camera at the first point (time 0) or the last (time =
length); in between it leaves the camera out, as the curve and the `Obj_ePathT` track (100-byte
keys) aren't decoded.

Any other object with flag 0x800 is placed the same way: `bouncing bal`'s sphere is stored below
the ground, and Bryce draws it at the last point of its path (the document was saved at the end).

### Paths (`C3dPath`)
After the object block: u32 version (1) at 0x280, u32 2 at 0x284, u32 point count at 0x288,
the curve's bounds (two f64 triples) at 0x28c, then from 0x2bc one 0x64-byte record per point,
starting with its position (3 × f64, in the path's own space). `statue`'s is 0x2bc + 3 × 0x64 =
1000 bytes, the payload's size.

### Document times
In the document settings (the `brycedocset` resource's second entry), big-endian f32s: the
animation's length at 0x3c and the saved time at 0x44. Across the CD scenes the saved time is
0 or a value up to the length.

Bryce renders through the camera object when the writer @0x5314c0 has set flag 0x20000000 on it
(it was the active view when the file was saved), and otherwise through the Director's view.
Checked against Bryce's own renders of the CD scenes: the flagged scenes (Disco Gateway, Earth,
Storm, Watertest, Clouds, disco rock) match the camera object, and the others (AnimateTutor,
RenderTut, boo lean-waist, torus ballet) the Director. vybe3d picks the flagged camera, else the
first `director` without flag 0x40, else the first `perspective`, else the first camera.

`Kairock` looks like a top view in Bryce's render but is the perspective camera, close to the
front face of a large cube with a rocky bump texture.

## Not decoded yet
Mesh picture coordinates, the extra group word, and the document settings other than the picture's size (current time and so on).
Picture textures are in texture.md.
