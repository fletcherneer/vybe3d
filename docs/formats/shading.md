# Surface shading (Bryce's ray tracer)

How Bryce 3D turns a material into a colour where a ray meets a surface. Implemented in
`crates/vybe-render` (`surface.rs`, `shade.rs`). Addresses are in `Bryce 3D.exe`.

## Spheres are exact
Bryce's sphere is a true ball, not a mesh: hit points read in the Materials Lab lie on its
radius (`preview.md`). vybe3d traced a 48 × 24 mesh, up to 0.018 Bryce units inside it. On
`Foliage II` the textures, normals and lit colours at Bryce's own points matched all along; the
shift of where they were read was the whole difference, and it showed on every fine texture.
An ellipsoid is the same ball in the object's space. The other round primitives are still
meshes here; whether that shows hasn't been measured.

## The per-ray routine (@0x5e3f40)
For a ray that hits an object, Bryce:
1. **Copies the material into a surface record** (@0x5678a0): the channels' own colours and
   values, as below.
2. **Applies textures** (@0x561a30) when the material's flag 0x40 is set (it has textures) and
   texture rendering is on. Each texture is evaluated once at the hit point; the channels that
   use it then take its colour, value or bump gradient (see *Textured channels*).
3. **Lights the surface** (@0x5e2680, below). The result is the ray's colour. With material
   flag 0x2000 the lighting adds to the colour of a ray traced straight on through the
   surface, so the surface glows over what is behind it.
4. **Reflects**, when reflections are on: asks for the reflection tint and amount (@0x5e3480),
   and if amount × tint × the ray's weight averages over 0.001, traces the mirror ray
   d − 2(n·d)n and adds its colour × that weight.
5. **Transmits**, when transparency is on: asks for the transmitted tint and amount (@0x5e3630),
   bends the ray by Snell's law with the ratio of the refraction indices on the two sides
   (unless refraction is off or the ratio is 1), traces it, and adds its colour × weight the
   same way. Past the critical angle (total internal reflection) the ray goes **straight on**,
   not back (@0x5e6f40). Water with an index below 1 (0.59 in `CreatingObjects_Completed`)
   does that at every grazing view: Bryce shows the ground under it, not the sky.
6. Applies haze and fog along the ray (@0x594620, `sky.md`).

A bump can tip the normal past the viewer. Then, and also when the mirrored ray would go
under the surface or the bent ray would come back out, Bryce puts the surface's own normal
(turned to the viewer) in place of the bumped one, for the ray and for the strength asked
with it. Two render flags switch this on (0x10 mirroring, 0x20 bending); they were on in the
Materials Lab (0x23bf) and in the three tutorial scenes read (0x3bf, 0x63bf, 0x23bf). Traced on
the water of `CreatingObjects_Completed`: its mirrored rays are the flat mirror wherever the
bumped normal faces away.

So the three terms simply add: a glass sphere with diffusion still shows its diffuse colour
under the transmitted light. Bryce clamps the final colour per channel.

Material flag 0x4 replaces the surface record before lighting: diffusion, specularity,
reflection and bump become 0, the ambient colour becomes the diffuse colour, ambience becomes
0.3·(1 − transparency) and transparency becomes 0.7 − 0.3·transparency. A glowing surface also
doesn't refract or reflect what's behind it, whatever its index: measured, not found in the
code, from the spotlight beams of `Calypso SpaceBase`, through which Bryce shows the towers
undistorted. Flag 0x8 turns refraction off (index 1).

## The Fuzzy shading mode (material flag 0x2, @0x5e3f40)
Also how most cloud presets get their soft edges. Before lighting, Bryce traces straight
through the surface and keeps that colour. If the ray is leaving the object (it was already
inside it), that colour is the whole result: from inside, such a surface isn't there.
Otherwise it keeps the record's transparency *t* aside and sets it to 0, so there is no
transmitted ray, no Fresnel reflection and no light from behind; the surface is lit and
reflects as if solid; and at the end

    colour = behind + opacity × (surface − behind)

The mix comes last: *surface* has already had its haze and fog for the distance to it, and
*behind* only what its own ray picked up. So where the opacity is 0 nothing at all shows of the
object (the cloud balls of *B3d Box anim*).

A ray's distance (+0x68) is a running total: each hit adds its own length, and the straight-on
ray behind a fuzzy surface starts from its parent's total (traced: it is the distance from the
eye). So what's seen through such a surface is hazed as if it weren't there. The volume and
additive cases copy the total too (read, not traced; vybe3d doesn't yet). Reflected and bent
rays weren't traced; vybe3d starts them from 0.

No tint, refraction or refraction index plays a part. The **opacity** is 1 − *t* on a flat
object (the object's method at +0x17c says whether it has an inside; planes don't). On a
solid it comes from how much of the object the ray crosses (@0x5e79e0). Take the points where
the ray goes in and comes out, in object space scaled so the object's bounds are 2 across
each way, and *d* the distance between them. With *m* the material's own transparency value:

    k = clamp(2 − (0.5 − m)·1.8, 1, 3)
    opacity = clamp(min((d/k)², 2) − (1 + m)·(t − m), 0, 1)

So it is solid through the middle and fades where the ray only clips it. A shadow ray loses
(1 − *m*) × opacity of its light, keeps its colour, and counts a solid once.

Additive surfaces (flag 0x2000) cast no shadow on anything outside them. A shadow ray that
starts inside one is still stopped by its far side.

Flag 0x1 isn't read anywhere in the renderer. vybe3d once took it for "Fuzzy" and guessed a
rule for it. The importer for an older format (@0x5fba30) numbers the modes additive (0x2000),
this one (0x2), both, light (0x4) and a fifth (0x20, only seen on volume materials).

## Without refraction (material flag 0x8)
The transmitted ray is traced and added as above (index 1), and then the same colour, going
straight on, is mixed in again by the transparency: colour + t × (behind − colour). A clear
surface therefore loses its own light instead of adding it to what shows through, which keeps
glass like `Bright Bubble` from washing out to white. (vybe3d traces the ray once for both.)

## Inside an object (@0x5e3f40)
A ray that starts inside an object (after being transmitted into it) has its result multiplied,
over the length it travels there, by two things from that object's material:
- its **volume colour** (material +0x328), or white with flag 0x8. With flag 0x4000 the tint
  sets in with distance: white + (colour − white) × min(1, 0.03·*d*²). Flag 0x8000 fades it by
  height (not implemented).
- a **density** factor max(*m*, 1 − (1 − *m*)·0.02·*d*) with *m* = e^(−2·(index − 1)); 1 when
  the index is 1 or less, or with any of the flags 0x2, 0x4 or 0x100–0x400. A ray that gets
  away without hitting anything gets *m*.

*d* is in Bryce units. Shadow rays get both too (not with flags 0x2000 or 0x80); vybe3d applies
them where a shadow ray leaves an object. This is where water gets its colour: `Deep Blue` and
`Oasis` have white-ish transparent colours and a blue volume colour.

## Surface record
Filled from the material (in-memory channel offsets in brackets):

| Field | From |
|---|---|
| diffuse colour, diffusion | `DiffuseC`, `Diffuse` |
| ambient colour, ambience | `AmbientC`, `Ambient` |
| specular colour, specularity | `SpecularC`, `Specular` |
| halo colour | `SpecExp` |
| transparent colour, transparency | `TransC`, `Trans` |
| reflection, bump, metallicity | `Reflect`, `Bump`, `Metallic` |
| refraction index | `Refract` |
| Fresnel strength *f* | 1 − e^(−10·(index − 1)) when transparency ≠ 0 and index > 1, else 0 (@0x5626d0) |

## Lighting (@0x5e2680)
The normal is flipped to face the viewer. For each light that is on, with colour **L** and
intensity *I* at the point, unit vector **l** towards it:
- *c* = n·l. If *c* < 0 the light only counts when the surface is transparent: then *c* = −*c*
  and *I* is multiplied by the transparency (light through the back).
- **Shadows** (when on in the render options, and not turned off for the light or the
  surface): the shadow test gives a colour **S** and amount *s* (1 = unblocked). With *k* the
  shadow strength, the light becomes *I*·(*s* + (1 − *k*)(1 − *s*)) and **L**·(**S** +
  (1 − *k*)(1 − **S**)). *k* = 0 skips the test; at *k* = 1 the shadow is complete.
  The shadow ray starts at the hit point, moved along the surface's own normal to the light's
  side (@0x5e7070). So a plane lit through itself is not in its own way (traced on
  `sulfur planet`'s cloud plane), and a solid lit through itself is shadowed by its far wall
  only (traced on a `Glass Bubble` sphere in the Materials Lab: the test returns exactly its
  transparency).
- **Diffuse** = **D** · diffusion · *c*.
- **Specular**, per colour channel *i*: with the mirror of **l**, r = 2*c*n − l, and the view
  vector v, *e*ᵢ = 255·(1 − haloᵢ) and the term is max(r·v, 0)^*e*ᵢ. It is multiplied by the
  specular colour, the specularity, the metallic tint 1 − (1 − **D**)·metallicity and **L** (so
  the light colour counts twice in highlights). Bryce also multiplies the metallicity by |n·v|
  raised to a material field that is always 0, that is by 1.
- The light adds (diffuse + specular) · **L** · *I*, divided by (*d* + 1) for a point light at
  distance *d* in Bryce units (or (*d* + 1)² with the light's flag 0x80000000). Lights with flag
  0x400, like the sun, have no falloff. **L** and *I* come from each light (scene.md, Lights):
  spotlights shape *I* by their cone.

Then two terms that don't depend on the lights:
- **Ambient** = the sky's ambient colour × ambient intensity × ambient colour × ambience (the
  scene record's colour and intensity fields, taken to be the sky's by their role).
- **Sky light** (sky flag 0x100): when the normal points up, + 0.5 · n_y · (diffusion +
  ambience) · the sky light colour (sky.md, *The light on objects*) · **D**.

## Reflection and transmission amounts
With *u* = |n·v|:
- **Shadow transparency** (@0x5e32f0, what a shadow ray passing through the surface keeps):
  *t* = transparency · (1 + *f*·((0.98·*u*)^0.8 − 1)), then *t* · (1 + *f*·*u*⁴).
- **Reflection** (@0x5e3480): tint = 1 − (1 − **D**)·metallicity; amount = reflection +
  transparency·*f*·(1 − (0.98·*u*)^0.8). What the glass stops transmitting at grazing angles
  it reflects instead.
- **Transmission** (@0x5e3630): amount = transparency · (1 + *f*·((0.98·*u*)^0.8 − 1)); tint
  = transparent colour × (1 + *g*·(**D** − 1)) with *g* = 1 − e^(−3·max(index − 1, 0)), so
  denser glass takes on its diffuse colour.

## Textured channels (@0x561a30)
Each channel with a texture source reads the texture in its column:
- **Colour channels** take the texture's colour (@0x561110).
- **Diffusion, ambience, specularity, metallicity** take its value (@0x5613d0).
- **Transparency** = min(1, (1 − value) + the channel's own transparency).
- **Reflection** = own reflection × value (0 if own reflection is 0). Bryce then writes
  specularity twice: min(1, specularity + value), immediately overwritten by
  max(0, diffusion − value). vybe3d keeps the second, as Bryce does.
- **Bump** (@0x561540): the normal becomes normalize(n − 20·bump·∇), with ∇ the texture's
  gradient. World space runs z the other way in vybe3d, so ∇'s z is mirrored with it.
  In Object and World Space ∇ is used as it is. In the other modes (@0x5b10c0) it is
  ∇.x·T1 + ∇.y·T2 (∇.z is dropped), T1 and T2 being set where the texture point is made
  (@0x55f440):
  - Parametric, Parametric Scaled: the shape's own directions of u and v.
  - Spherical, Cylindrical: T1 goes round the object, T2 is **the object's up axis**.
  - On a sphere every one of these has the up axis for T2, leaning out of the surface by the
    latitude (traced: it fits Bryce's bumped normals on `Oily Gray Matter` and `Eroded Gold`
    exactly, where a direction along the surface was 1 to 20 degrees out).
  - Random: T1 and T2 are the world's x and z (Bryce's), whatever the surface and the
    texture's rotation (`Nasty Green Slime` and `Pearl Wave` were 12 to 22 degrees out).

  vybe3d finds T1, and T2 on other shapes, from how u and v change over the surface, turned by
  the texture's rotation.
  Which side of a surface faces the viewer is judged without the bump (measured: `boo
  lean-waist` and `disco rock` have no black specks where bumps tip past a grazing view).
  Material flag 0x10 fades the bump with distance, by 2^(−1.4427·s·d·k): s the bump texture's
  x scale, d the ray's length to the hit in Bryce units, k 0.00016 for a procedural texture and
  0.0004 for a picture. `20·bump·∇` comes off the normal as it is in every mapping mode: the
  object's scale is never applied to it (@0x561540).
  A cube's normal is the **positive** axis of the face that was hit, whichever side of the cube
  it is on: the bump comes off that, and the result is then turned to the viewer. So on the -x,
  -y and -z faces the bump's tilt is mirrored (traced on a default cube and on `Kairock`, whose
  rocks are bumps on such a face). Spheres have outward normals.

Sources 2 and 4 (the blends of `material.md`) mix the column-A and column-B results: source 2
by (point height / scene height)², source 4 by column C's value clamped to 0..1.

## Not decoded yet
Gels on spotlights (radial lights' are read, scene.md), soft shadows and blurred reflections, and the sky's
moon and rings (`sky.md`).

## Solid volumes (@0x5e8610, material flag 0x200)
The object holds shapes cut from its textured density, each sample lit like a surface.
- **Steps.** Samples start where the ray enters and go on every *step* (the clouds' formula,
  from the quality setting) in the object's own space; the last step is cut to end on the way
  out. Coarse settings therefore leave contour bands, which presets rely on.
- **Opacity** per sample as for clouds (steps 1–4 below); a step then adds
  1 − (1 − *a*)^(40·step) of what is still visible, stopping at 0.999.
- **Textures** are read with the normal set towards the viewer (minus the ray's direction).
- **Normal.** *a* is read again 0.001 object units back along each of Bryce's axes; the normal
  is (a(p−δx) − a, a(p−δy) − a, a(p−δz) − a), normalised, turned to the viewer. Where the
  density is flat it is zero, so the sample gets ambient light only.
- **Lighting.** Transparency and reflection are set to 0, then the usual surface lighting
  applies (traced: points, normals, channels and results match to about six digits).
  Reflection's texture still cuts specularity to diffusion − *t*.

The result is laid over what's behind as for clouds.

## Sampling and anti-aliasing

A pixel's ray goes through its **top left corner**: image point (*x*, *y*), not (*x*+½, *y*+½).
A scene rendered to disk (@0x428090) traces every pixel; its sampling mode 0, the one seen in
use, adds no offset (mode 1 aims at the centre, others take several rays; @0x5d8c50).

**Edge pass** (render flag 0x2000, on by default; @0x4285ca for disk, @0x5ec5e1 for previews).
A pixel whose colour and its right, lower and lower-right neighbours' differ pairwise by more
than **20** levels in any channel takes seven more rays, at these offsets from its corner:
(½,0), (¼,¼), (¾,¼), (0,½), (½,½), (¼,¾), (¾,¾). It becomes the mean of the eight. The first
pass's colours are the ones compared. The last row and column are left alone. Colours are
clipped to 0..1 per ray and cut down (not rounded) to 8 bits.

**Materials Lab previews** (@0x5ed4a0) don't trace every pixel. Starting from 4 × 4 cells, the
four corners are traced; if any two differ by more than 20 levels the cell is halved, its
quarters visited top left, top right, bottom right, bottom left, down to single pixels.
Otherwise it is filled bilinearly in steps of 1/256 (top and bottom edges first), and a filled
pixel is never traced later. So thin detail that misses the corners vanishes: fine stripes come
out dashed. The edge pass follows.

Checked by logging the surface points a preview shades: they project to exactly these pixel
positions, in this order.

## Value channels with a filled slot
A value channel whose source word says "its own value" but whose first texture slot is filled
is textured all the same (18 volume presets store reflection, bump and metallicity that way).
vybe3d's decoder reports such a channel as using column A.

## Volumes (@0x5e7ce0, material flag 0x100)
The object holds matter rather than having a surface. Samples are taken along the ray from
where it enters to where it leaves, in the object's own space. The step is
0.001 + 0.999·e^(8·log₁₀ *quality*) (so a higher stored "quality" is coarser). At each sample
the textures are evaluated there, and:

1. *density* = the `HTDensity` value, or with a textured density min(1, 1 − *t* + value);
   the opacity starts at *a* = 1 − *density*.
2. *a* is multiplied by 1 − e^(−(e^(6·(1−*edge*)) + 5)·*d*), where *d* comes from a method of
   the object given the point (taken to be the depth below its surface).
3. Past 100 units along the ray, *a* fades out by 200.
4. *a* = *a*^*sharpness*, at most 1; the step then adds 1 − (1 − *a*)^(20·step) of what is still
   visible, in the sample's diffuse colour, and the march stops at 0.999.

The march returns that colour (the sum of each step's colour times what it added) and the total
opacity, and no lighting is applied to it. Laying it over what's behind weights the colour by the
opacity a second time: behind + opacity × (colour − behind), or with material flag 0x2000,
behind + opacity × colour (@0x5e3f40, after the call). Thin matter is therefore darker than its
material, which the CD scene `Clouds` confirms.

### Visible lights (light flag 0x200)
The lamp is also drawn: a ball, or for a spotlight its cone, of the light's size wearing the light object's material, either
a surface (`VLX`: additive with flat glow) or a volume (`Skeleton Dream`: a light volume). It
is lit like any object, its own lamp included, and vybe3d doesn't let it shade that lamp.

### Light volumes (@0x5e9f20, material flag 0x400)
The same march, but a sample's opacity comes from the light reaching it. With *a* the sample's
own opacity (steps 1–4 above), each light adds *a* × intensity × 0.09 (0.02 for the sun), the
intensity after distance, cone and whatever the shadow ray lets through, without the sky's
shadow strength. The sum, at most 1, takes *a*'s place, and the step adds
1 − (1 − sum)^(10·step). The colour is the diffuse colour multiplied by every light's colour in
turn. A light volume casts no shadow.

Every light that is switched on (flag 0x100) counts, visible or not, the sun included, and
each dims with distance as its own flags say. Traced on the CD scene `VLX`, sample by sample:
its hidden second lamp makes the whole volume show, and the visible one's intensity falls
with the square. A light that is blocked still multiplies the colour, by black: in `VLX` the
dark between the beams is matter the second lamp makes opaque and the blocked first one makes
black. vybe3d leaves out step 3. All
three kinds of volume are sampled at Bryce's own places (below); spacing clouds evenly and
finely instead loses the bands that fire and cloud presets count on. Light volumes (below) are the 0x400 mode. 
