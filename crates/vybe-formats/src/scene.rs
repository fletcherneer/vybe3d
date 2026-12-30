//! Scene documents (`.br3`): the object tree, objects and their placement, cameras, plus the
//! sky, sun, materials and textures they use. Layout: `docs/formats/scene.md`.

use std::collections::{HashMap, HashSet};

use vybe_ccmf::{CcmfFile, Resource};

use crate::Result;
use crate::material::Material;
use crate::picture::{self, Picture};
use crate::preview::{self, Preview};
use crate::reader::{Error, OBJECT_HEADER, Payload};
use crate::sky::{Sky, SunLight};
use crate::texture::Texture;

/// An affine transform as Bryce stores it: the x, y and z axes, then the translation. A point
/// `p` maps to `p.x·m[0] + p.y·m[1] + p.z·m[2] + m[3]`.
pub type Matrix = [[f64; 3]; 4];

/// The largest width or height a document size is believed.
const MAX_DOCUMENT_SIZE: u32 = 20_000;

/// The identity transform.
pub const IDENTITY: Matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];

/// `a`, then `b`.
pub fn compose(a: &Matrix, b: &Matrix) -> Matrix {
    let mut out = [[0.0; 3]; 4];
    for (i, row) in a.iter().enumerate() {
        let v = transform_vector(b, *row);
        out[i] = if i == 3 {
            [v[0] + b[3][0], v[1] + b[3][1], v[2] + b[3][2]]
        } else {
            v
        };
    }
    out
}

/// Where `m` takes the point `p`.
pub fn transform_point(m: &Matrix, p: [f64; 3]) -> [f64; 3] {
    let v = transform_vector(m, p);
    [v[0] + m[3][0], v[1] + m[3][1], v[2] + m[3][2]]
}

/// Where `m` takes the direction `v` (no translation).
pub fn transform_vector(m: &Matrix, v: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|k| v[0] * m[0][k] + v[1] * m[1][k] + v[2] * m[2][k])
}

/// What kind of object a document object is, from its class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Cube,
    Sphere,
    /// An infinite plane (ground, water or cloud).
    Plane,
    /// An infinite slab.
    Slab,
    Terrain,
    Cone,
    Torus,
    /// An imported triangle mesh.
    Mesh,
    Pyramid,
    Cylinder,
    /// A flat disc (`C3dCircle`).
    Disc,
    Square,
    Group,
    /// A camera placed in the object tree (linked to an object).
    Camera,
    /// A motion path for animation (not rendered).
    Path,
    /// A light other than the sun, by its class name (`C3dSphereLight`, …).
    Light(String),
    /// Any other class, by name.
    Other(String),
}

impl Kind {
    fn from_class(class: &str) -> Self {
        match class {
            "C3dCube" => Kind::Cube,
            "C3dSphere" => Kind::Sphere,
            "C3dPlane" => Kind::Plane,
            "C3dSlab" => Kind::Slab,
            "C3dHeightField" => Kind::Terrain,
            "C3dCone" => Kind::Cone,
            "C3dTorusType" => Kind::Torus,
            "C3dTriMeshType2" => Kind::Mesh,
            "C3dPyramid" => Kind::Pyramid,
            "C3dCylinder" => Kind::Cylinder,
            "C3dCircle" => Kind::Disc,
            "C3dSquare" => Kind::Square,
            "C3dGroupType" => Kind::Group,
            "C3dBaseCamera" => Kind::Camera,
            "C3dPath" => Kind::Path,
            c if c.ends_with("Light") || c.ends_with("LightType") => Kind::Light(c.to_owned()),
            c => Kind::Other(c.to_owned()),
        }
    }
}

/// One object in the scene: a shape, group, light or camera body.
#[derive(Debug, Clone, PartialEq)]
pub struct Object {
    pub id: u32,
    pub name: String,
    pub kind: Kind,
    /// Flags at 0x10c (0x800 = on a path, 0x20000000 = the rendering camera).
    pub flags: u32,
    /// Flags at 0x110 (0x10000000 inside a group).
    pub flags2: u32,
    /// Resource id of the object's `C3dBaseMaterial`, if it has one.
    pub material: Option<u32>,
    /// Translation by the object's origin point (terrains also scale their grid here).
    pub origin: Matrix,
    /// Position, rotation, scale and shear at the document's current time, relative to the
    /// parent group.
    pub placement: Matrix,
    /// Wireframe colour, 0x00RRGGBB.
    pub wire_color: u32,
    /// Resource ids of the object's animation tracks, by channel (0 = none).
    pub tracks: [u32; 7],
    /// A torus's tube and ring radii, in its own space (outer radius = their sum, 2 unless
    /// the torus was reshaped in its editor).
    pub torus: Option<[f64; 2]>,
    /// A terrain's (or lattice's) height grid.
    pub terrain: Option<HeightField>,
    /// An imported mesh's triangles.
    pub mesh: Option<TriMesh>,
    /// A light's settings.
    pub light: Option<LightBlock>,
    /// A group's members, or the objects linked to this one: both are placed relative to it.
    /// A path's control points, in its own space.
    pub path: Option<Vec<[f64; 3]>>,
    pub children: Vec<Object>,
}

/// The light block every light class writes after the shape block (docs/formats/scene.md).
#[derive(Debug, Clone, PartialEq)]
pub struct LightBlock {
    /// `Light_C`.
    pub color: crate::Rgb,
    /// `Light_Int`: the light's strength before distance falloff.
    pub intensity: f64,
    /// `ConL_eFallOff` of a spotlight: how its light fades towards the cone's edge (0 = not at
    /// all, 1 = linearly, else as that power).
    pub cone_falloff: Option<f64>,
}

/// A terrain's height grid (docs/formats/terrain.md).
#[derive(Debug, Clone, PartialEq)]
pub struct HeightField {
    /// Samples per side.
    pub size: usize,
    /// `size` × `size` heights, row by row: 0 is the lowest, 65535 the highest.
    pub heights: Vec<u16>,
    /// The clipping bracket, as fractions of the full height: samples outside it aren't
    /// rendered. (−0.0001, 1.0001) when nothing is clipped.
    pub clip: [f64; 2],
    /// A symmetrical lattice (mirrored below its base) rather than a terrain.
    pub lattice: bool,
}

impl HeightField {
    /// The largest grid accepted (the Terrain Editor's largest is 1024).
    pub const MAX_SIZE: usize = 4096;

    /// Height as a fraction of the full range, 0..1.
    pub fn height(&self, x: usize, z: usize) -> f32 {
        f32::from(self.heights[z * self.size + x]) / f32::from(u16::MAX)
    }

    /// Whether a sample's height (0..1) is inside the clipping bracket.
    pub fn kept(&self, h: f32) -> bool {
        let h = f64::from(h);
        h >= self.clip[0] && h <= self.clip[1]
    }
}

/// An imported triangle mesh (`C3dTriMeshType2`), in its object's own space.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TriMesh {
    pub points: Vec<[f32; 3]>,
    /// Smoothing normals; empty for a faceted mesh.
    pub normals: Vec<[f32; 3]>,
    pub faces: Vec<Face>,
}

/// One triangle. Its points run so that (b − a) × (c − a) points along `normal`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    pub points: [u32; 3],
    /// Indices into [`TriMesh::normals`]; meaningless when there are none.
    pub normals: [u32; 3],
    pub normal: [f32; 3],
}

impl Object {
    /// The object's own space to its parent's: origin, then placement.
    pub fn local(&self) -> Matrix {
        compose(&self.origin, &self.placement)
    }
}

/// A camera: its body places it (it looks along its own +z axis), plus the lens settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Camera {
    pub body: Object,
    /// Field of view, radians.
    pub fov: f64,
    /// Orientation angles, radians (`Cam_eCraOrient`).
    pub orientation: [f64; 3],
    pub bank: f64,
    pub pan: [f64; 2],
    pub zoom: [f64; 2],
}

impl Camera {
    /// Bryce marks the camera it renders through with this flag.
    pub const CURRENT: u32 = 0x2000_0000;
    /// Set on the camera object itself (`perspective`), wherever the file keeps it.
    pub const CAMERA_OBJECT: u32 = 0x1_0000;
    /// The camera moves along an animation path, so its stored placement isn't where it is.
    pub const ON_PATH: u32 = 0x800;
    /// Set on the camera object, the orthographic views and saved views, clear on the
    /// Director's view.
    pub const NOT_DIRECTOR: u32 = 0x40;
    /// The name Bryce gives the Director's view (saved views taken from it share it).
    pub const DIRECTOR: &str = "director";

    /// The camera's space to the world.
    pub fn matrix(&self) -> Matrix {
        self.body.local()
    }
    /// Eye position in the world.
    pub fn eye(&self) -> [f64; 3] {
        transform_point(&self.matrix(), [0.0; 3])
    }
    /// The direction the camera looks (its +z axis), not normalised.
    pub fn forward(&self) -> [f64; 3] {
        transform_vector(&self.matrix(), [0.0, 0.0, 1.0])
    }
    /// The camera's up direction (its +y axis), not normalised.
    pub fn up(&self) -> [f64; 3] {
        transform_vector(&self.matrix(), [0.0, 1.0, 0.0])
    }
}

/// A decoded scene.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    /// The top-level objects, groups holding their members.
    pub objects: Vec<Object>,
    pub cameras: Vec<Camera>,
    pub sky: Option<Sky>,
    pub sun: Option<SunLight>,
    /// The picture's width and height as the document sets them; only their ratio matters to
    /// the camera. `None` when the file doesn't say.
    pub size: Option<[u32; 2]>,
    /// The time the document was saved at and the animation's length, in seconds.
    pub times: Option<[f32; 2]>,
    /// Every material in the file, by resource id.
    pub materials: Vec<(u32, Material)>,
    /// Every procedural texture in the file, by resource id.
    pub textures: Vec<(u32, Texture)>,
    /// Every picture texture whose image decodes, by resource id.
    pub pictures: Vec<(u32, Picture)>,
}

impl Scene {
    /// The camera Bryce renders through: the camera object when it's flagged current, else
    /// the Director's view (the first `director` without [`Camera::NOT_DIRECTOR`]), else the
    /// first named `perspective`, else the first listed.
    pub fn camera(&self) -> Option<&Camera> {
        let all = || self.cameras.iter();
        all()
            .find(|c| c.body.flags & Camera::CURRENT != 0)
            .or_else(|| {
                all().find(|c| {
                    c.body.name == Camera::DIRECTOR && c.body.flags & Camera::NOT_DIRECTOR == 0
                })
            })
            .or_else(|| all().find(|c| c.body.name == "perspective"))
            .or_else(|| self.cameras.first())
    }
    pub fn material(&self, id: u32) -> Option<&Material> {
        self.materials
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, m)| m)
    }
    pub fn texture(&self, id: u32) -> Option<&Texture> {
        self.textures.iter().find(|(i, _)| *i == id).map(|(_, t)| t)
    }
    /// Every object (group members included) with its object-to-world transform.
    pub fn flatten(&self) -> Vec<(&Object, Matrix)> {
        fn walk<'a>(objs: &'a [Object], parent: &Matrix, out: &mut Vec<(&'a Object, Matrix)>) {
            for o in objs {
                out.push((o, compose(&o.local(), parent)));
                walk(&o.children, &compose(&o.placement, parent), out);
            }
        }
        let mut out = Vec::new();
        walk(&self.objects, &IDENTITY, &mut out);
        out
    }
}

/// The mesh block: a version, then the counts, the bounds, and from `MESH_DATA` the arrays.
const MESH_BLOCK: usize = 0x280;
const MESH_POINTS: usize = 0x284;
const MESH_NORMALS: usize = 0x288;
const MESH_FACES: usize = 0x28c;
const MESH_UVS: usize = 0x290;
const MESH_DATA: usize = 0x35c;
const VECTOR_LEN: usize = 24;
const UV_LEN: usize = 8;
const FACE_LEN: usize = 64;
const FACE_LEN_UV: usize = 76;

/// End of the object block (the last field is the u32 at 0x200).
const OBJECT_LEN: usize = 0x204;
const ORIGIN_MATRIX: usize = 0x11c;
const PLACEMENT_MATRIX: usize = 0x17c;
const TRACKS: usize = 0x1e4;
/// The camera block follows the object block (0x108 + 0x178).
const CAMERA_BLOCK: usize = 0x280;
/// The height-field block that follows the shape block (docs/formats/terrain.md).
const HEIGHT_BLOCK: usize = 0x280;
const HEIGHT_CLIP: usize = 0x2d0;
const HEIGHT_SIZE: usize = 0x2e0;
const HEIGHT_KIND: usize = 0x2e4;
const HEIGHT_PACKING: usize = 0x2e8;
const HEIGHT_PACKED_LEN: usize = 0x2ec;
const HEIGHT_DATA: usize = 0x384;
/// The packing tag of run-length encoded grids (bytes `_elr` in the file).
const RLE: u32 = 0x726c_655f;

/// The light block that follows the shape block: version, colour (f32 × 3), intensity (f64),
/// …, 0xc0 bytes in all; a cone light's own block (version, falloff f64) follows it.
/// A path's block: version, a word, the point count, the curve's bounds, then the points.
const PATH_BLOCK: usize = 0x280;
const PATH_COUNT: usize = 0x288;
const PATH_POINTS: usize = 0x2bc;
const PATH_POINT_LEN: usize = 0x64;

const LIGHT_BLOCK: usize = 0x280;
const LIGHT_LEN: usize = 0x340;
const CONE_LIGHT_LEN: usize = 0x34c;

/// The torus block that follows the shape block: version, then tube and ring radii (f64).
const TORUS_BLOCK: usize = 0x280;
const TORUS_LEN: usize = 0x294;
const CAMERA_LEN: usize = 0x328;
/// Material class code `base` (C3dBaseMaterial), as read from the file.
const BASE_MATERIAL: u32 = u32::from_be_bytes(*b"base");
/// Groups nest; deeper than this means the file loops.
const MAX_DEPTH: usize = 64;

fn matrix(p: &Payload, o: usize) -> Matrix {
    std::array::from_fn(|r| p.vec3d(o + r * 24))
}

/// Decodes an object payload of class `class`.
pub fn decode_object(class: &str, id: u32, data: &[u8]) -> Result<Object> {
    let p = Payload::new("object", data, OBJECT_LEN)?;
    p.expect_version(OBJECT_HEADER, &[1])?;
    let material_class = p.u32(0x114);
    let material = (material_class == BASE_MATERIAL && p.u32(0x118) != 0).then(|| p.u32(0x118));
    let kind = Kind::from_class(class);
    let torus = if kind == Kind::Torus {
        let t = Payload::new("C3dTorusType", data, TORUS_LEN)?;
        t.expect_version(TORUS_BLOCK, &[1])?;
        let radii = [t.f64(TORUS_BLOCK + 4), t.f64(TORUS_BLOCK + 12)];
        if !radii.iter().all(|r| r.is_finite() && *r >= 0.0) {
            return Err(Error::Scene(format!("torus radii {radii:?}")));
        }
        Some(radii)
    } else {
        None
    };
    let terrain = if kind == Kind::Terrain {
        Some(decode_height_field(data)?)
    } else {
        None
    };
    let mesh = if kind == Kind::Mesh {
        Some(decode_tri_mesh(data)?)
    } else {
        None
    };
    let light = match &kind {
        Kind::Light(class) => Some(decode_light(class == "C3dConeLight", data)?),
        _ => None,
    };
    let path = if kind == Kind::Path {
        Some(decode_path(data)?)
    } else {
        None
    };
    Ok(Object {
        id,
        name: p.object_name(),
        kind,
        flags: p.u32(0x10c),
        flags2: p.u32(0x110),
        material,
        origin: matrix(&p, ORIGIN_MATRIX),
        placement: matrix(&p, PLACEMENT_MATRIX),
        wire_color: p.u32(0x1e0),
        tracks: std::array::from_fn(|i| p.u32(TRACKS + 4 * i)),
        torus,
        terrain,
        mesh,
        light,
        path,
        children: Vec::new(),
    })
}

/// A path's control points, in its own space.
fn decode_path(data: &[u8]) -> Result<Vec<[f64; 3]>> {
    let p = Payload::new("C3dPath", data, PATH_POINTS)?;
    p.expect_version(PATH_BLOCK, &[1])?;
    let count = p.u32(PATH_COUNT) as usize;
    let need = count
        .checked_mul(PATH_POINT_LEN)
        .and_then(|n| n.checked_add(PATH_POINTS))
        .filter(|&n| n <= data.len())
        .ok_or_else(|| Error::Scene("path: points run past the end".into()))?;
    let p = Payload::new("C3dPath", data, need)?;
    Ok((0..count)
        .map(|i| p.vec3d(PATH_POINTS + i * PATH_POINT_LEN))
        .collect())
}

/// Decodes a `C3dTriMeshType2`'s triangles: points, smoothing normals, picture coordinates
/// (skipped) and faces, one after another.
fn decode_tri_mesh(data: &[u8]) -> Result<TriMesh> {
    let bad = |what: String| Error::Scene(format!("mesh: {what}"));
    let p = Payload::new("C3dTriMeshType2", data, MESH_DATA)?;
    let version = p.expect_version(MESH_BLOCK, &[1, 2])?;
    let [points, normals, faces, uvs] =
        [MESH_POINTS, MESH_NORMALS, MESH_FACES, MESH_UVS].map(|o| p.u32(o) as usize);
    let face_len = if version == 2 { FACE_LEN_UV } else { FACE_LEN };
    // Version 2 faces carry three picture-coordinate indices before the normal.
    let face_normal = if version == 2 { 36 } else { 24 };
    let need = [
        (points, VECTOR_LEN),
        (normals, VECTOR_LEN),
        (uvs, UV_LEN),
        (faces, face_len),
    ]
    .iter()
    .try_fold(MESH_DATA, |sum, &(n, len)| {
        n.checked_mul(len).and_then(|b| sum.checked_add(b))
    })
    .filter(|&n| n <= data.len())
    .ok_or_else(|| bad("counts run past the end".into()))?;
    let p = Payload::new("C3dTriMeshType2", data, need)?;
    let vector = |o: usize| -> Result<[f32; 3]> {
        let v = p.vec3d(o).map(|c| c as f32);
        if v.iter().all(|c| c.is_finite()) {
            Ok(v)
        } else {
            Err(bad(format!("a coordinate at {o:#x} isn't a number")))
        }
    };
    let list = |start: usize, n: usize| -> Result<Vec<[f32; 3]>> {
        (0..n).map(|i| vector(start + VECTOR_LEN * i)).collect()
    };
    // A degenerate face has no normal, and Bryce stored what the division gave: take it as
    // none (zero).
    let normal = |o: usize| -> [f32; 3] { vector(o).unwrap_or_default() };
    let normal_start = MESH_DATA + VECTOR_LEN * points;
    let face_start = normal_start + VECTOR_LEN * normals + UV_LEN * uvs;
    let faces = (0..faces)
        .map(|i| {
            let o = face_start + face_len * i;
            let face = Face {
                points: std::array::from_fn(|k| p.u32(o + 4 * k)),
                normals: std::array::from_fn(|k| p.u32(o + 12 + 4 * k)),
                normal: normal(o + face_normal),
            };
            let inside = |ids: [u32; 3], n: usize| ids.iter().all(|&i| (i as usize) < n);
            if !inside(face.points, points) || (normals > 0 && !inside(face.normals, normals)) {
                return Err(bad(format!("face {i} points outside the mesh")));
            }
            Ok(face)
        })
        .collect::<Result<_>>()?;
    Ok(TriMesh {
        points: list(MESH_DATA, points)?,
        normals: (0..normals)
            .map(|i| normal(normal_start + VECTOR_LEN * i))
            .collect(),
        faces,
    })
}

/// Decodes a light's settings (sphere, cone and square lights share the first block).
fn decode_light(cone: bool, data: &[u8]) -> Result<LightBlock> {
    let p = Payload::new("light", data, if cone { CONE_LIGHT_LEN } else { LIGHT_LEN })?;
    p.expect_version(LIGHT_BLOCK, &[1])?;
    let cone_falloff = if cone {
        p.expect_version(LIGHT_LEN, &[1])?;
        Some(p.f64(LIGHT_LEN + 4))
    } else {
        None
    };
    let light = LightBlock {
        color: p.rgb(LIGHT_BLOCK + 4),
        intensity: p.f64(LIGHT_BLOCK + 0x10),
        cone_falloff,
    };
    let finite = light.color.0.iter().all(|c| c.is_finite())
        && light.intensity.is_finite()
        && light.cone_falloff.is_none_or(f64::is_finite);
    if !finite {
        return Err(Error::Scene(format!("light settings {light:?}")));
    }
    Ok(light)
}

/// Decodes a `C3dHeightField`'s grid: raw 16-bit samples in the payload's byte order, or
/// run-length encoded as big-endian (count, height) pairs.
fn decode_height_field(data: &[u8]) -> Result<HeightField> {
    let bad = |what: String| Error::Scene(format!("terrain: {what}"));
    let p = Payload::new("C3dHeightField", data, HEIGHT_DATA)?;
    p.expect_version(HEIGHT_BLOCK, &[1])?;
    let size = p.u32(HEIGHT_SIZE) as usize;
    if !(2..=HeightField::MAX_SIZE).contains(&size) {
        return Err(bad(format!("grid size {size}")));
    }
    let count = size * size;
    let body = &data[HEIGHT_DATA..];
    let heights = match p.u32(HEIGHT_PACKING) {
        0 => {
            let raw = body
                .get(..count * 2)
                .ok_or_else(|| bad(format!("{} bytes for a {size}² grid", body.len())))?;
            raw.as_chunks::<2>()
                .0
                .iter()
                .map(|&b| {
                    if p.big_endian() {
                        u16::from_be_bytes(b)
                    } else {
                        u16::from_le_bytes(b)
                    }
                })
                .collect()
        }
        RLE => {
            let len = p.u32(HEIGHT_PACKED_LEN) as usize;
            let packed = body
                .get(..len)
                .ok_or_else(|| bad(format!("packed length {len} past the end")))?;
            let mut heights = Vec::with_capacity(count);
            for &[c0, c1, h0, h1] in packed.as_chunks::<4>().0 {
                let run = usize::from(u16::from_be_bytes([c0, c1]));
                let h = u16::from_be_bytes([h0, h1]);
                if heights.len() + run > count {
                    return Err(bad("runs overflow the grid".into()));
                }
                heights.resize(heights.len() + run, h);
            }
            if heights.len() != count {
                return Err(bad(format!(
                    "runs fill {} of {count} samples",
                    heights.len()
                )));
            }
            heights
        }
        other => return Err(bad(format!("unknown packing {other:#x}"))),
    };
    let clip = [p.f64(HEIGHT_CLIP), p.f64(HEIGHT_CLIP + 8)];
    if !clip.iter().all(|c| c.is_finite()) {
        return Err(bad(format!("clipping bracket {clip:?}")));
    }
    Ok(HeightField {
        size,
        heights,
        clip,
        lattice: p.u32(HEIGHT_KIND) == 1,
    })
}

/// Decodes a `C3dBaseCamera` payload.
pub fn decode_camera(id: u32, data: &[u8]) -> Result<Camera> {
    let body = decode_object("C3dBaseCamera", id, data)?;
    let p = Payload::new("C3dBaseCamera", data, CAMERA_LEN)?;
    p.expect_version(CAMERA_BLOCK, &[1])?;
    Ok(Camera {
        body,
        orientation: p.vec3d(0x284),
        bank: p.f64(0x2cc),
        fov: p.f64(0x2d4),
        pan: [p.f64(0x2ec), p.f64(0x2f4)],
        zoom: [p.f64(0x2fc), p.f64(0x304)],
    })
}

/// One entry of an object list: category code, class code, resource id, members list id.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Entry {
    category: u32,
    id: u32,
    members: u32,
}

/// Category code of cameras in object lists (`camr`).
const CAMERA_CATEGORY: u32 = u32::from_be_bytes(*b"camr");

fn decode_list(data: &[u8]) -> Result<Vec<Entry>> {
    let p = Payload::new("C3dObjList", data, 12)?;
    let count = p.u32(8) as usize;
    let need = count
        .checked_mul(16)
        .and_then(|n| n.checked_add(12))
        .ok_or_else(|| Error::Scene(format!("object list count {count} is impossible")))?;
    let p = Payload::new("C3dObjList", data, need)?;
    Ok((0..count)
        .map(|i| {
            let o = 12 + 16 * i;
            Entry {
                category: p.u32(o),
                id: p.u32(o + 8),
                members: p.u32(o + 12),
            }
        })
        .collect())
}

/// Reads a scene document.
pub fn read(file: &CcmfFile) -> Result<Scene> {
    read_resources(file, &file.resources()?)
}

/// Reads the document made of `resources`: a whole scene file, or one model of a library.
/// Where a path's end is at `[time, length]`: only its two ends are known, since the curve
/// between its points isn't decoded.
fn path_point(points: &[[f64; 3]], [time, length]: [f32; 2]) -> Option<[f64; 3]> {
    if time <= 0.0 {
        points.first().copied()
    } else if time >= length {
        points.last().copied()
    } else {
        None
    }
}

/// A camera linked to an object is that object's child, placed relative to it. Gives each such
/// camera its place in the world. One following a path sits on the path at the saved time (its
/// object in the tree moves there too, so that what's linked to it comes along); where that
/// can't be worked out, its stored placement is wrong, so it's dropped from the cameras.
fn place_linked_cameras(
    cameras: &mut Vec<Camera>,
    objects: &mut [Object],
    times: Option<[f32; 2]>,
) {
    fn walk(
        cameras: &mut [Camera],
        placed: &mut Vec<u32>,
        objects: &mut [Object],
        parent: &Matrix,
        times: Option<[f32; 2]>,
    ) {
        for o in objects {
            // Children hang off the placement: the origin only shifts the object itself.
            let world = compose(&o.placement, parent);
            for c in &mut o.children {
                // Cameras and objects alike ride a path at the saved time.
                if c.flags & Camera::ON_PATH != 0
                    && let Some(point) = o
                        .path
                        .as_deref()
                        .zip(times)
                        .and_then(|(p, t)| path_point(p, t))
                {
                    let mut local = c.local();
                    // The path's points are in its own space, origin and all.
                    local[3] = transform_point(&o.origin, point);
                    (c.origin, c.placement) = (IDENTITY, local);
                    placed.push(c.id);
                }
                let Some(camera) = cameras.iter_mut().find(|k| k.body.id == c.id) else {
                    continue;
                };
                // A path camera that couldn't be placed is left as it is, and dropped below.
                if camera.body.flags & Camera::ON_PATH != 0 && !placed.contains(&c.id) {
                    continue;
                }
                camera.body.origin = IDENTITY;
                camera.body.placement = compose(&c.local(), &world);
            }
            walk(cameras, placed, &mut o.children, &world, times);
        }
    }
    let mut placed = Vec::new();
    walk(cameras, &mut placed, objects, &IDENTITY, times);
    cameras.retain(|c| c.body.flags & Camera::ON_PATH == 0 || placed.contains(&c.body.id));
}

/// An object's placement in the file can lag behind its animation: Bryce shows a track's key at
/// the saved time instead (traced on the CD scene `torus ballet`). Only tracks of two keys or
/// more count; a lone key is often far from what Bryce draws.
fn apply_saved_time_keys(
    file: &CcmfFile,
    resources: &[Resource],
    objects: &mut [Object],
    now: f64,
) -> Result<()> {
    let tracks: HashMap<u32, &Resource> = resources
        .iter()
        .filter(|r| r.type_name.starts_with("Obj_e"))
        .map(|r| (r.id, r))
        .collect();
    let mut stack: Vec<&mut Object> = objects.iter_mut().collect();
    while let Some(o) = stack.pop() {
        let key = |channel: usize| -> Result<Option<[f64; 4]>> {
            let Some(r) = tracks.get(&o.tracks[channel]) else {
                return Ok(None);
            };
            let width = if channel == ORIENT_TRACK { 4 } else { 3 };
            Ok(key_at(&file.resource_data(r)?, now, width))
        };
        let (position, orientation, scale) =
            (key(POSITION_TRACK)?, key(ORIENT_TRACK)?, key(SCALE_TRACK)?);
        if let Some(p) = position
            && o.flags & Camera::ON_PATH == 0
        {
            o.placement[3] = [p[0], p[1], p[2]];
        }
        reshape(&mut o.placement, orientation, scale);
        stack.extend(o.children.iter_mut());
    }
    Ok(())
}

/// The value of a track's key at `now`, when the track has at least two keys and one of them is
/// at that time. `width` is the number of values in a key.
fn key_at(data: &[u8], now: f64, width: usize) -> Option<[f64; 4]> {
    let p = Payload::new("animation track", data, TRACK_KEYS).ok()?;
    let count = p.u32(TRACK_KEY_COUNT) as usize;
    let size = (data.len() - TRACK_KEYS).checked_div(count)?;
    if count < 2 || size < KEY_VALUE + 8 * width {
        return None;
    }
    let at = (0..count)
        .map(|k| TRACK_KEYS + k * size)
        .find(|&at| (p.f64(at) - now).abs() < SAME_TIME)?;
    let mut value = [0.0; 4];
    for (i, v) in value.iter_mut().take(width).enumerate() {
        *v = p.f64(at + KEY_VALUE + 8 * i);
    }
    value.iter().all(|v| v.is_finite()).then_some(value)
}

/// Turns and scales `m`'s axes as the keys say. A sheared or mirrored placement is left alone:
/// a quaternion and three scales couldn't put it back together.
fn reshape(m: &mut Matrix, orientation: Option<[f64; 4]>, scale: Option<[f64; 4]>) {
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let [x, y, z, _] = *m;
    let length = [x, y, z].map(|r| dot(r, r).sqrt());
    let square = [(x, y, 0, 1), (x, z, 0, 2), (y, z, 1, 2)]
        .iter()
        .all(|&(a, b, i, j)| dot(a, b).abs() <= SHEARED * length[i] * length[j]);
    let cross = [
        x[1] * y[2] - x[2] * y[1],
        x[2] * y[0] - x[0] * y[2],
        x[0] * y[1] - x[1] * y[0],
    ];
    if !square || dot(cross, z) <= 0.0 {
        return;
    }
    let turned = orientation.and_then(|q| {
        let n = q.iter().map(|v| v * v).sum::<f64>().sqrt();
        let [x, y, z, w] = q.map(|v| v / n);
        (n > 0.0).then_some([
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y - w * z),
                2.0 * (x * z + w * y),
            ],
            [
                2.0 * (x * y + w * z),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z - w * x),
            ],
            [
                2.0 * (x * z - w * y),
                2.0 * (y * z + w * x),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ])
    });
    for i in 0..3 {
        let axis = match turned {
            Some(t) => t[i],
            None => m[i].map(|v| v / length[i]),
        };
        let size = scale.map_or(length[i], |s| s[i].abs());
        m[i] = axis.map(|v| v * size);
    }
}

/// Animation track channels in an object's `tracks`.
const POSITION_TRACK: usize = 2;
const ORIENT_TRACK: usize = 3;
const SCALE_TRACK: usize = 4;
/// A track's payload: the key count, the first key, and a key's value within it. A key starts
/// with its time.
const TRACK_KEY_COUNT: usize = 0x8;
const TRACK_KEYS: usize = 0x94;
const KEY_VALUE: usize = 0x2c;
/// Seconds within which a key is at the saved time (stored as an f32).
const SAME_TIME: f64 = 1e-3;
/// Axes whose cosine is beyond this are sheared.
const SHEARED: f64 = 1e-4;

/// The saved time and the animation's length, from the document settings.
fn decode_document_times(d: &[u8]) -> Option<[f32; 2]> {
    let float = |o: usize| {
        let b = d.get(o..o + 4)?.try_into().ok()?;
        Some(f32::from_be_bytes(b))
    };
    let times = [float(DOCUMENT_TIME)?, float(DOCUMENT_LENGTH)?];
    times
        .iter()
        .all(|t| t.is_finite() && *t >= 0.0)
        .then_some(times)
}

const DOCUMENT_LENGTH: usize = 0x3c;
const DOCUMENT_TIME: usize = 0x44;

fn read_resources(file: &CcmfFile, resources: &[Resource]) -> Result<Scene> {
    // Object payloads by id; ids are unique across the document's objects.
    let mut by_id: HashMap<u32, &Resource> = HashMap::new();
    let mut lists: HashMap<u32, &Resource> = HashMap::new();
    let mut root = None;
    for r in resources {
        match r.type_name.as_str() {
            "C3dRootObjList" => root = Some(r),
            "C3dObjList" => {
                lists.insert(r.id, r);
            }
            t if is_object_class(t) => {
                by_id.entry(r.id).or_insert(r);
            }
            _ => {}
        }
    }
    let root = root.ok_or_else(|| Error::Scene("no C3dRootObjList".into()))?;

    let mut cameras = Vec::new();
    let mut objects = Vec::new();
    for e in decode_list(&file.resource_data(root)?)? {
        if e.category == CAMERA_CATEGORY {
            let r = by_id
                .get(&e.id)
                .ok_or_else(|| Error::Scene(format!("camera {:#x} is missing", e.id)))?;
            cameras.push(decode_camera(e.id, &file.resource_data(r)?)?);
        } else {
            objects.push(read_object(file, &by_id, &lists, e, 0)?);
        }
    }

    // While another view is showing, that view takes the camera object's place in the list
    // and the camera object is kept outside it.
    for r in resources.iter().filter(|r| r.type_name == "C3dBaseCamera") {
        if cameras.iter().all(|c| c.body.id != r.id) {
            let camera = decode_camera(r.id, &file.resource_data(r)?)?;
            if camera.body.flags & Camera::CAMERA_OBJECT != 0 {
                cameras.push(camera);
            }
        }
    }

    let first = |ty: &str| resources.iter().find(|r| r.type_name == ty);
    let sky = first("C3dBaseSky")
        .map(|r| Sky::decode(&file.resource_data(r)?))
        .transpose()?;
    let sun = first("C3dSunLight")
        .map(|r| SunLight::decode(&file.resource_data(r)?))
        .transpose()?;
    let mut materials = Vec::new();
    let mut textures = Vec::new();
    for r in resources {
        match r.type_name.as_str() {
            "C3dBaseMaterial" => materials.push((r.id, Material::decode(&file.resource_data(r)?)?)),
            "C3dTexture" => textures.push((r.id, Texture::decode(&file.resource_data(r)?)?)),
            _ => {}
        }
    }
    let settings = first("brycedocset")
        .map(|r| file.entry(r.aux_entry))
        .transpose()?;
    let size = settings.as_deref().and_then(decode_document_size);
    let times = settings.as_deref().and_then(decode_document_times);
    if let Some([now, _]) = times {
        apply_saved_time_keys(file, resources, &mut objects, f64::from(now))?;
    }
    place_linked_cameras(&mut cameras, &mut objects, times);
    let mut pictures = Vec::new();
    for r in resources.iter().filter(|r| r.type_name == "CPictTexture") {
        if let Some(p) = picture::load(file, resources, r)? {
            pictures.push((r.id, p));
        }
    }
    Ok(Scene {
        pictures,
        size,
        times,
        objects,
        cameras,
        sky,
        sun,
        materials,
        textures,
    })
}

/// Whether resources of this class can be an object in a list. Images, textures and materials
/// are `C3d` classes too, and their ids can clash with objects'.
fn is_object_class(class: &str) -> bool {
    class.starts_with("C3d") && !matches!(class, "C3dCImage" | "C3dTexture" | "C3dBaseMaterial")
}

/// One model of an object library (`.obp`).
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPreset {
    /// The id its root list, description and preview share.
    pub id: u32,
    pub name: String,
    /// Bryce's own render of the model.
    pub preview: Option<Preview>,
    /// It's terrains only, so it belongs with the terrains.
    pub terrain: bool,
}

/// What a library model is made of, or `None` for an animation path, which has no shapes of
/// its own to place.
fn model_content(resources: &[Resource]) -> Option<bool> {
    let has = |classes: &[&str]| {
        resources
            .iter()
            .any(|r| classes.contains(&r.type_name.as_str()))
    };
    if has(&["C3dPath"]) {
        return None;
    }
    let shapes = has(&[
        "C3dCube",
        "C3dSphere",
        "C3dCylinder",
        "C3dCone",
        "C3dPyramid",
        "C3dTorusType",
        "C3dCircle",
        "C3dSquare",
        "C3dTriMeshType2",
    ]);
    let terrain = has(&["C3dHeightField"]);
    (shapes || terrain).then_some(!shapes)
}

/// The models of an object library, without their geometry (see [`read_model`]). Animation
/// paths are left out.
pub fn read_library(file: &CcmfFile) -> Result<Vec<ModelPreset>> {
    let resources = file.resources()?;
    let find = |ty: &str, id: u32| resources.iter().find(|r| r.type_name == ty && r.id == id);
    let mut out = Vec::new();
    for r in resources.iter().filter(|r| r.type_name == "C3dRootObjList") {
        let name = match find("objpresetdesc", r.id) {
            Some(d) => {
                let d = file.resource_data(d)?;
                let end = d.iter().position(|&b| b == 0).unwrap_or(d.len());
                String::from_utf8_lossy(&d[..end]).trim().to_owned()
            }
            None => String::new(),
        };
        let preview = match find("objprevcimage", r.id) {
            Some(i) => Some(Preview::decode(
                &file.resource_data(i)?,
                preview::SWATCH_SIZE,
            )?),
            None => None,
        };
        // Only what's written with the model says what it is.
        let own = model_resources(&resources, r.id);
        let Some(terrain) = own.ok().and_then(|own| model_content(&own.held)) else {
            continue;
        };
        out.push(ModelPreset {
            id: r.id,
            name,
            preview,
            terrain,
        });
    }
    Ok(out)
}

/// The library model `id` as a scene of its own: its objects, materials, textures and
/// pictures. Ids are only unique within a model, so its own resources come before any others.
pub fn read_model(file: &CcmfFile, id: u32) -> Result<Scene> {
    let resources = file.resources()?;
    read_resources(file, &model_resources(&resources, id)?.all)
}

/// A model's resources are written together, ending with its description: everything whose
/// data lies after the previous description and no later than its own.
fn model_resources(resources: &[Resource], id: u32) -> Result<ModelResources> {
    let descriptions = || resources.iter().filter(|r| r.type_name == "objpresetdesc");
    let own = descriptions()
        .find(|r| r.id == id)
        .ok_or_else(|| Error::Scene(format!("no model {id}")))?;
    let after = descriptions()
        .map(|r| r.data_entry.max(r.aux_entry))
        .filter(|&end| end < own.data_entry)
        .max();
    let end = own.data_entry.max(own.aux_entry);
    let within = |r: &&Resource| after.is_none_or(|a| r.data_entry > a) && r.data_entry <= end;
    let others_root = |r: &Resource| r.type_name == "C3dRootObjList" && r.id != id;
    let held: Vec<Resource> = resources
        .iter()
        .filter(within)
        .filter(|r| !others_root(r))
        .cloned()
        .collect();
    let mut out = held.clone();
    // A few models were saved again and left something further back in the file: anything
    // the model doesn't hold itself is taken from there, the latest first.
    let own: HashSet<(&str, u32)> = held.iter().map(|r| (r.type_name.as_str(), r.id)).collect();
    out.extend(
        resources
            .iter()
            .filter(|r| !within(r) && !own.contains(&(r.type_name.as_str(), r.id)))
            .filter(|r| r.type_name.starts_with("C3d") && !others_root(r))
            .cloned(),
    );
    Ok(ModelResources { held, all: out })
}

/// The resources a model is read from: those written with it, and then the rest of the file
/// for what it lacks.
struct ModelResources {
    held: Vec<Resource>,
    all: Vec<Resource>,
}

/// Width and height from the start of the document settings (a `brycedocset` resource's
/// second entry). Big-endian in every CD file; a little-endian pair is accepted if the
/// big-endian one makes no sense.
fn decode_document_size(d: &[u8]) -> Option<[u32; 2]> {
    let word = |o: usize| d.get(o..o + 4).and_then(|b| <[u8; 4]>::try_from(b).ok());
    let (w, h) = (word(0)?, word(4)?);
    let sane = |s: &[u32; 2]| s.iter().all(|v| (1..=MAX_DOCUMENT_SIZE).contains(v));
    [
        [u32::from_be_bytes(w), u32::from_be_bytes(h)],
        [u32::from_le_bytes(w), u32::from_le_bytes(h)],
    ]
    .into_iter()
    .find(sane)
}

fn read_object(
    file: &CcmfFile,
    by_id: &HashMap<u32, &Resource>,
    lists: &HashMap<u32, &Resource>,
    e: Entry,
    depth: usize,
) -> Result<Object> {
    if depth > MAX_DEPTH {
        return Err(Error::Scene("groups nest too deep (a loop?)".into()));
    }
    let r = by_id
        .get(&e.id)
        .ok_or_else(|| Error::Scene(format!("object {:#x} is missing", e.id)))?;
    let mut o = decode_object(&r.type_name, e.id, &file.resource_data(r)?)?;
    if e.members != 0 {
        let list = lists
            .get(&e.members)
            .ok_or_else(|| Error::Scene(format!("group list {:#x} is missing", e.members)))?;
        for m in decode_list(&file.resource_data(list)?)? {
            o.children
                .push(read_object(file, by_id, lists, m, depth + 1)?);
        }
    }
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A track with keys of `(time, value)`, little-endian.
    fn track(keys: &[(f64, &[f64])]) -> Vec<u8> {
        const SIZE: usize = 0x50;
        let mut d = vec![0; TRACK_KEYS + keys.len() * SIZE];
        d[0] = 1;
        d[TRACK_KEY_COUNT..TRACK_KEY_COUNT + 4].copy_from_slice(&(keys.len() as u32).to_le_bytes());
        for (k, (time, value)) in keys.iter().enumerate() {
            let at = TRACK_KEYS + k * SIZE;
            d[at..at + 8].copy_from_slice(&time.to_le_bytes());
            for (i, v) in value.iter().enumerate() {
                let o = at + KEY_VALUE + 8 * i;
                d[o..o + 8].copy_from_slice(&v.to_le_bytes());
            }
        }
        d
    }

    #[test]
    fn the_key_at_the_saved_time_is_read_when_there_are_two_or_more() {
        let two = track(&[(0.0, &[1.0, 2.0, 3.0]), (10.0, &[4.0, 5.0, 6.0])]);
        assert_eq!(key_at(&two, 10.0, 3), Some([4.0, 5.0, 6.0, 0.0]));
        // Between keys, or a lone key: the placement stands.
        assert_eq!(key_at(&two, 5.0, 3), None);
        assert_eq!(key_at(&track(&[(0.0, &[1.0, 2.0, 3.0])]), 0.0, 3), None);
        // Damaged: cut short, no keys, a silly count, not a number.
        assert_eq!(key_at(&two[..TRACK_KEYS - 1], 10.0, 3), None);
        assert_eq!(key_at(&track(&[]), 0.0, 3), None);
        let mut huge = two.clone();
        huge[TRACK_KEY_COUNT..TRACK_KEY_COUNT + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(key_at(&huge, 10.0, 3), None);
        let nan = track(&[(0.0, &[0.0; 3]), (1.0, &[f64::NAN, 0.0, 0.0])]);
        assert_eq!(key_at(&nan, 1.0, 3), None);
    }

    #[test]
    fn keys_turn_and_scale_a_placement_but_not_a_sheared_one() {
        let start: Matrix = [
            [2.0, 0.0, 0.0],
            [0.0, 2.0, 0.0],
            [0.0, 0.0, 2.0],
            [7.0, 0.0, 0.0],
        ];
        // A quarter turn about x takes the y axis to z (Bryce's axes, row by row).
        let half = std::f64::consts::FRAC_PI_4;
        let quarter = [half.sin(), 0.0, 0.0, half.cos()];
        let mut m = start;
        reshape(&mut m, Some(quarter), None);
        assert!(
            approx(m[1], [0.0, 0.0, -2.0]) || approx(m[1], [0.0, 0.0, 2.0]),
            "{m:?}"
        );
        assert!(approx(m[0], [2.0, 0.0, 0.0]));
        assert_eq!(m[3], start[3]);
        reshape(&mut m, None, Some([1.0, 3.0, 4.0, 0.0]));
        assert!(approx(m[0], [1.0, 0.0, 0.0]), "{m:?}");
        let mut sheared = start;
        sheared[1] = [1.0, 2.0, 0.0];
        let before = sheared;
        reshape(&mut sheared, Some(quarter), None);
        assert_eq!(sheared, before);
        // A quaternion of nothing turns nothing.
        let mut m = start;
        reshape(&mut m, Some([0.0; 4]), None);
        assert_eq!(m, start);
    }

    fn approx(a: [f64; 3], b: [f64; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
    }

    /// An object payload in the given byte order.
    fn object(big: bool, name: &str, origin: Matrix, placement: Matrix, flags: u32) -> Vec<u8> {
        let mut b = vec![0u8; 0x280];
        let put32 = |b: &mut Vec<u8>, o: usize, v: u32| {
            b[o..o + 4].copy_from_slice(&if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            })
        };
        let put64 = |b: &mut Vec<u8>, o: usize, v: f64| {
            b[o..o + 8].copy_from_slice(&if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            })
        };
        if !big {
            put32(&mut b, 0, 1);
        }
        b[8..8 + name.len()].copy_from_slice(name.as_bytes());
        put32(&mut b, 0x108, 1);
        put32(&mut b, 0x10c, flags);
        put32(&mut b, 0x114, BASE_MATERIAL);
        put32(&mut b, 0x118, 0x42);
        for (base, m) in [(ORIGIN_MATRIX, origin), (PLACEMENT_MATRIX, placement)] {
            for (r, row) in m.iter().enumerate() {
                for (c, v) in row.iter().enumerate() {
                    put64(&mut b, base + r * 24 + c * 8, *v);
                }
            }
        }
        put32(&mut b, 0x1e0, 0x555555);
        put32(&mut b, TRACKS + 8, 0x77);
        b
    }

    fn translate(t: [f64; 3]) -> Matrix {
        let mut m = IDENTITY;
        m[3] = t;
        m
    }

    #[test]
    fn an_object_on_a_path_is_placed_on_it() {
        let decoded = |id: u32, flags: u32| {
            let data = object(false, "s", IDENTITY, translate([9.0, -9.0, 0.0]), flags);
            decode_object("C3dSphere", id, &data).unwrap()
        };
        let mut path = decoded(1, 0);
        path.placement = IDENTITY;
        path.path = Some(vec![[0.0, 4.0, 0.0], [5.0, 1.0, 5.0]]);
        for (times, at) in [
            (Some([10.0, 10.0]), [5.0, 1.0, 5.0]),
            // Between the ends the place isn't known, so it stays as stored.
            (Some([4.0, 10.0]), [9.0, -9.0, 0.0]),
        ] {
            path.children = vec![decoded(2, Camera::ON_PATH)];
            let mut tree = [path.clone()];
            place_linked_cameras(&mut Vec::new(), &mut tree, times);
            assert_eq!(tree[0].children[0].local()[3], at, "{times:?}");
        }
    }

    #[test]
    fn a_linked_camera_is_placed_from_its_parent() {
        let decoded = |id: u32, flags: u32| {
            let mut data = object(false, "c", IDENTITY, translate([1.0, 0.0, 0.0]), flags);
            data.resize(CAMERA_LEN, 0);
            data[CAMERA_BLOCK..CAMERA_BLOCK + 4].copy_from_slice(&1u32.to_le_bytes());
            decode_camera(id, &data).unwrap()
        };
        let mut parent = decoded(1, 0).body;
        parent.placement = translate([0.0, 2.0, 0.0]);
        parent.children = vec![decoded(2, 0).body];
        let mut cameras = vec![decoded(2, 0), decoded(3, 0)];
        place_linked_cameras(&mut cameras, &mut [parent.clone()], None);
        assert_eq!(cameras[0].eye(), [1.0, 2.0, 0.0]);
        // One that isn't in the tree stays where it was.
        assert_eq!(cameras[1].eye(), [1.0, 0.0, 0.0]);

        // On a path: at the path's end when the document is, and dropped when the place
        // can't be known.
        parent.path = Some(vec![[0.0, 0.0, 0.0], [5.0, 5.0, 5.0]]);
        parent.children = vec![decoded(2, Camera::ON_PATH).body];
        for (times, eye) in [
            (Some([0.0, 10.0]), Some([0.0, 2.0, 0.0])),
            (Some([10.0, 10.0]), Some([5.0, 7.0, 5.0])),
            (Some([4.0, 10.0]), None),
            (None, None),
        ] {
            let mut cameras = vec![decoded(2, Camera::ON_PATH)];
            let mut tree = [parent.clone()];
            place_linked_cameras(&mut cameras, &mut tree, times);
            assert_eq!(cameras.first().map(Camera::eye), eye, "{times:?}");
            if let Some(eye) = eye {
                // The object in the tree moved with it.
                let moved = compose(&tree[0].children[0].local(), &tree[0].placement);
                assert_eq!(moved[3], eye);
            }
        }
    }

    #[test]
    fn paths_and_document_times_reject_bad_data() {
        assert!(decode_path(&[]).is_err());
        let mut data = vec![0u8; PATH_POINTS];
        data[0] = 1;
        data[PATH_BLOCK..PATH_BLOCK + 4].copy_from_slice(&1u32.to_le_bytes());
        data[PATH_COUNT..PATH_COUNT + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_path(&data).is_err());
        data[PATH_COUNT..PATH_COUNT + 4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(decode_path(&data).unwrap(), Vec::<[f64; 3]>::new());

        assert_eq!(decode_document_times(&[0; 0x40]), None);
        let mut d = vec![0u8; 0x48];
        d[DOCUMENT_LENGTH..DOCUMENT_LENGTH + 4].copy_from_slice(&10f32.to_be_bytes());
        assert_eq!(decode_document_times(&d), Some([0.0, 10.0]));
        d[DOCUMENT_TIME..DOCUMENT_TIME + 4].copy_from_slice(&f32::NAN.to_be_bytes());
        assert_eq!(decode_document_times(&d), None);
    }

    #[test]
    fn document_sizes_in_either_byte_order() {
        let pair = |a: [u8; 4], b: [u8; 4]| [a, b].concat();
        let be = pair(400u32.to_be_bytes(), 183u32.to_be_bytes());
        assert_eq!(decode_document_size(&be), Some([400, 183]));
        let le = pair(640u32.to_le_bytes(), 480u32.to_le_bytes());
        assert_eq!(decode_document_size(&le), Some([640, 480]));
        assert_eq!(decode_document_size(&[0; 8]), None);
        assert_eq!(decode_document_size(&[0xff; 8]), None);
        assert_eq!(decode_document_size(&be[..7]), None);
        assert_eq!(decode_document_size(&[]), None);
    }

    #[test]
    fn matrices_compose_in_order() {
        // Scale by 2, then move by (1, 0, 0): the point (1, 0, 0) lands at (3, 0, 0).
        let mut scale = IDENTITY;
        for (i, row) in scale.iter_mut().take(3).enumerate() {
            row[i] = 2.0;
        }
        let m = compose(&scale, &translate([1.0, 0.0, 0.0]));
        assert!(approx(
            transform_point(&m, [1.0, 0.0, 0.0]),
            [3.0, 0.0, 0.0]
        ));
        // The other way round: (1, 0, 0) → (2, 0, 0) → (4, 0, 0).
        let m = compose(&translate([1.0, 0.0, 0.0]), &scale);
        assert!(approx(
            transform_point(&m, [1.0, 0.0, 0.0]),
            [4.0, 0.0, 0.0]
        ));
        assert!(approx(
            transform_vector(&m, [0.0, 1.0, 0.0]),
            [0.0, 2.0, 0.0]
        ));
    }

    #[test]
    fn objects_decode_in_both_byte_orders() {
        for big in [false, true] {
            let data = object(
                big,
                "Sphere 1",
                translate([0.0, 3.0, -1.0]),
                translate([0.0, 1.0, 0.0]),
                0x40,
            );
            let o = decode_object("C3dSphere", 7, &data).unwrap();
            assert_eq!(o.name, "Sphere 1");
            assert_eq!(o.kind, Kind::Sphere);
            assert_eq!(
                (o.flags, o.material, o.wire_color),
                (0x40, Some(0x42), 0x555555)
            );
            assert_eq!(o.tracks[2], 0x77, "position track");
            // Origin first, then placement.
            assert!(approx(
                transform_point(&o.local(), [0.0; 3]),
                [0.0, 4.0, -1.0]
            ));
        }
    }

    #[test]
    fn classes_map_to_kinds() {
        assert_eq!(Kind::from_class("C3dCircle"), Kind::Disc);
        assert_eq!(Kind::from_class("C3dBaseCamera"), Kind::Camera);
        assert_eq!(Kind::from_class("C3dPath"), Kind::Path);
        assert_eq!(Kind::from_class("C3dHeightField"), Kind::Terrain);
        assert_eq!(
            Kind::from_class("C3dConeLight"),
            Kind::Light("C3dConeLight".into())
        );
        assert_eq!(
            Kind::from_class("C3dPyrLightType"),
            Kind::Light("C3dPyrLightType".into())
        );
        assert_eq!(
            Kind::from_class("C3dSomething"),
            Kind::Other("C3dSomething".into())
        );
    }

    #[test]
    fn cameras_look_along_their_z_axis_from_their_origin() {
        // Turned 45° about y and set back by its origin, like the random spheres camera.
        let s = std::f64::consts::FRAC_1_SQRT_2;
        let placement = [[s, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, s], [0.0; 3]];
        let mut data = object(
            true,
            "perspective",
            translate([0.0, 3.0, -14.142]),
            placement,
            Camera::CURRENT,
        );
        data.resize(CAMERA_LEN, 0);
        data[CAMERA_BLOCK..CAMERA_BLOCK + 4].copy_from_slice(&1u32.to_be_bytes());
        data[0x2d4..0x2dc].copy_from_slice(&1.047f64.to_be_bytes());
        let c = decode_camera(1, &data).unwrap();
        assert_eq!(c.fov, 1.047);
        let e = c.eye();
        assert!(
            (e[0] - 10.0).abs() < 1e-3 && (e[1] - 3.0).abs() < 1e-9 && (e[2] + 10.0).abs() < 1e-3
        );
        assert!(approx(c.forward(), [-s, 0.0, s]));
        assert!(approx(c.up(), [0.0, 1.0, 0.0]));
    }

    #[test]
    fn the_rendering_camera_is_the_flagged_one_else_the_director() {
        let cam = |name: &str, flags: u32| {
            let mut data = object(false, name, IDENTITY, IDENTITY, flags);
            data.resize(CAMERA_LEN, 0);
            data[CAMERA_BLOCK..CAMERA_BLOCK + 4].copy_from_slice(&1u32.to_le_bytes());
            decode_camera(1, &data).unwrap()
        };
        let mut s = Scene {
            size: None,
            times: None,
            objects: Vec::new(),
            cameras: vec![
                cam("perspective", 0x801_0040),
                cam("top", 0x800_0064),
                // A saved view taken from the Director comes before it here.
                cam("director", 0x802_2064),
                cam("director", 0x802_2024),
                cam("dot0", 0x800_0060),
            ],
            sky: None,
            sun: None,
            materials: Vec::new(),
            textures: Vec::new(),
            pictures: Vec::new(),
        };
        let pick = |s: &Scene| {
            s.cameras
                .iter()
                .position(|c| std::ptr::eq(c, s.camera().unwrap()))
        };
        assert_eq!(pick(&s), Some(3), "the Director");
        s.cameras[0].body.flags |= Camera::CURRENT;
        assert_eq!(pick(&s), Some(0), "the camera object, flagged current");
        s.cameras[0].body.flags &= !Camera::CURRENT;
        s.cameras.remove(3);
        assert_eq!(pick(&s), Some(0), "no Director: the camera object");
        s.cameras.clear();
        assert!(s.camera().is_none());
    }

    #[test]
    fn tori_carry_their_radii() {
        for big in [false, true] {
            let mut data = object(big, "Torus 1", IDENTITY, IDENTITY, 0);
            data.resize(TORUS_LEN, 0);
            let put = |d: &mut Vec<u8>, o: usize, b: &[u8]| d[o..o + b.len()].copy_from_slice(b);
            let (one, tube, ring) = if big {
                (
                    1u32.to_be_bytes(),
                    0.5f64.to_be_bytes(),
                    1.5f64.to_be_bytes(),
                )
            } else {
                (
                    1u32.to_le_bytes(),
                    0.5f64.to_le_bytes(),
                    1.5f64.to_le_bytes(),
                )
            };
            put(&mut data, TORUS_BLOCK, &one);
            put(&mut data, TORUS_BLOCK + 4, &tube);
            put(&mut data, TORUS_BLOCK + 12, &ring);
            let o = decode_object("C3dTorusType", 1, &data).unwrap();
            assert_eq!(o.torus, Some([0.5, 1.5]));
            assert!(
                decode_object("C3dTorusType", 1, &data[..0x290]).is_err(),
                "truncated"
            );
            put(
                &mut data,
                TORUS_BLOCK + 4,
                &if big {
                    (-1f64).to_be_bytes()
                } else {
                    (-1f64).to_le_bytes()
                },
            );
            assert!(
                decode_object("C3dTorusType", 1, &data).is_err(),
                "negative radius"
            );
        }
        let sphere =
            decode_object("C3dSphere", 1, &object(false, "s", IDENTITY, IDENTITY, 0)).unwrap();
        assert_eq!(sphere.torus, None);
    }

    /// A height-field payload with the given grid block body.
    fn height_field(big: bool, size: u32, packing: u32, body: &[u8]) -> Vec<u8> {
        let mut data = object(big, "Terrain", IDENTITY, IDENTITY, 0);
        data.resize(HEIGHT_DATA, 0);
        let u32b = |v: u32| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let f64b = |v: f64| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        data[HEIGHT_BLOCK..HEIGHT_BLOCK + 4].copy_from_slice(&u32b(1));
        data[HEIGHT_CLIP..HEIGHT_CLIP + 8].copy_from_slice(&f64b(0.25));
        data[HEIGHT_CLIP + 8..HEIGHT_CLIP + 16].copy_from_slice(&f64b(1.0001));
        data[HEIGHT_SIZE..HEIGHT_SIZE + 4].copy_from_slice(&u32b(size));
        data[HEIGHT_PACKING..HEIGHT_PACKING + 4].copy_from_slice(&u32b(packing));
        data[HEIGHT_PACKED_LEN..HEIGHT_PACKED_LEN + 4].copy_from_slice(&u32b(body.len() as u32));
        data.extend_from_slice(body);
        data
    }

    /// A one-triangle mesh payload, with a smoothing normal and picture coordinates.
    fn tri_mesh(big: bool, version: u32, index: u32) -> Vec<u8> {
        let mut data = object(big, "Mesh", IDENTITY, IDENTITY, 0);
        data.resize(MESH_DATA, 0);
        let u = |v: u32| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let f = |v: f64| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let uvs = if version == 2 { 2 } else { 0 };
        for (o, v) in [
            (MESH_BLOCK, version),
            (MESH_POINTS, 3),
            (MESH_NORMALS, 1),
            (MESH_FACES, 1),
            (MESH_UVS, uvs),
        ] {
            data[o..o + 4].copy_from_slice(&u(v));
        }
        for v in [0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1.] {
            data.extend(f(v));
        }
        data.resize(data.len() + UV_LEN * uvs as usize, 0);
        for v in [0, 1, index, 0, 0, 0] {
            data.extend(u(v));
        }
        if version == 2 {
            data.resize(data.len() + 12, 0);
        }
        for v in [0., 0., 1.] {
            data.extend(f(v));
        }
        data.resize(data.len() + 16, 0);
        data
    }

    #[test]
    fn meshes_decode_and_refuse_damage() {
        for (big, version) in [(false, 1), (true, 1), (true, 2)] {
            let data = tri_mesh(big, version, 2);
            let o = decode_object("C3dTriMeshType2", 1, &data).unwrap();
            let m = o.mesh.unwrap();
            assert_eq!(m.points, [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]);
            assert_eq!(m.normals, [[0., 0., 1.]]);
            assert_eq!(m.faces[0].points, [0, 1, 2]);
            assert_eq!(m.faces[0].normal, [0., 0., 1.]);
            assert!(decode_object("C3dTriMeshType2", 1, &data[..data.len() - 1]).is_err());
        }
        assert!(decode_object("C3dTriMeshType2", 1, &tri_mesh(true, 1, 3)).is_err());
        // A degenerate face's normal isn't a number; a point must be one.
        let nan = f64::NAN.to_be_bytes();
        let mut flat = tri_mesh(true, 1, 2);
        let normal = flat.len() - 16 - 24;
        flat[normal..normal + 8].copy_from_slice(&nan);
        let m = decode_object("C3dTriMeshType2", 1, &flat).unwrap().mesh;
        assert_eq!(m.unwrap().faces[0].normal, [0.0; 3]);
        let mut broken = tri_mesh(true, 1, 2);
        broken[MESH_DATA..MESH_DATA + 8].copy_from_slice(&nan);
        assert!(decode_object("C3dTriMeshType2", 1, &broken).is_err());
        // Counts far past the data must not be trusted.
        let mut huge = tri_mesh(true, 1, 2);
        huge[MESH_FACES..MESH_FACES + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(decode_object("C3dTriMeshType2", 1, &huge).is_err());
    }

    #[test]
    fn terrain_grids_decode_raw_and_packed() {
        // Raw samples follow the payload's byte order.
        for big in [false, true] {
            let samples: Vec<u8> = [0u16, 100, 65535, 7]
                .iter()
                .flat_map(|v| {
                    if big {
                        v.to_be_bytes()
                    } else {
                        v.to_le_bytes()
                    }
                })
                .collect();
            let o = decode_object("C3dHeightField", 1, &height_field(big, 2, 0, &samples)).unwrap();
            let t = o.terrain.unwrap();
            assert_eq!(
                (t.size, t.heights.as_slice()),
                (2, [0, 100, 65535, 7].as_slice())
            );
            assert_eq!(t.clip, [0.25, 1.0001]);
            assert!(!t.lattice);
            assert_eq!(t.height(0, 1), 1.0);
            assert!(
                !t.kept(t.height(0, 0)) && t.kept(t.height(0, 1)),
                "clipped below 0.25"
            );
        }
        // Runs are big-endian (count, height) pairs even in a little-endian payload.
        let runs = [0, 3, 0, 9, 0, 1, 1, 0];
        let o = decode_object("C3dHeightField", 1, &height_field(false, 2, RLE, &runs)).unwrap();
        assert_eq!(o.terrain.unwrap().heights, [9, 9, 9, 256]);
    }

    #[test]
    fn bad_terrain_grids_are_errors() {
        let err = |d: Vec<u8>| decode_object("C3dHeightField", 1, &d).is_err();
        assert!(
            err(height_field(false, 2, 0, &[0; 6])),
            "raw grid cut short"
        );
        assert!(err(height_field(false, 1, 0, &[0; 2])), "grid too small");
        assert!(err(height_field(false, 5000, 0, &[])), "grid too big");
        assert!(
            err(height_field(false, 2, RLE, &[0, 5, 0, 0])),
            "runs overflow"
        );
        assert!(
            err(height_field(false, 2, RLE, &[0, 3, 0, 0])),
            "runs fall short"
        );
        assert!(
            err(height_field(false, 2, 0x1234, &[0; 8])),
            "unknown packing"
        );
        let mut long = height_field(false, 2, RLE, &[0, 4, 0, 0]);
        long[HEIGHT_PACKED_LEN..HEIGHT_PACKED_LEN + 4].copy_from_slice(&100u32.to_le_bytes());
        assert!(err(long), "packed length past the end");
        assert!(
            err(height_field(false, 2, 0, &[0; 8])[..HEIGHT_DATA - 1].to_vec()),
            "header cut"
        );
    }

    #[test]
    fn lights_decode_with_their_colour_intensity_and_cone_falloff() {
        for big in [false, true] {
            let mut data = object(big, "Spotlight 1", IDENTITY, IDENTITY, 0x40);
            data.resize(CONE_LIGHT_LEN, 0);
            let put = |d: &mut Vec<u8>, o: usize, b: &[u8]| d[o..o + b.len()].copy_from_slice(b);
            let w = |v: u32| {
                if big {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                }
            };
            let f = |v: f32| {
                if big {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                }
            };
            let d = |v: f64| {
                if big {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                }
            };
            put(&mut data, LIGHT_BLOCK, &w(1));
            put(&mut data, LIGHT_BLOCK + 4, &f(1.0));
            put(&mut data, LIGHT_BLOCK + 8, &f(0.5));
            put(&mut data, LIGHT_BLOCK + 12, &f(0.25));
            put(&mut data, LIGHT_BLOCK + 0x10, &d(20.0));
            put(&mut data, LIGHT_LEN, &w(1));
            put(&mut data, LIGHT_LEN + 4, &d(1.55));
            let l = decode_object("C3dConeLight", 1, &data)
                .unwrap()
                .light
                .unwrap();
            assert_eq!(l.color, crate::Rgb([1.0, 0.5, 0.25]));
            assert_eq!((l.intensity, l.cone_falloff), (20.0, Some(1.55)));
            // A sphere light has no cone block.
            let s = decode_object("C3dSphereLight", 1, &data[..LIGHT_LEN]).unwrap();
            assert_eq!(s.light.unwrap().cone_falloff, None);
            assert!(
                decode_object("C3dConeLight", 1, &data[..LIGHT_LEN]).is_err(),
                "cut short"
            );
            put(&mut data, LIGHT_BLOCK + 0x10, &d(f64::NAN));
            assert!(
                decode_object("C3dConeLight", 1, &data).is_err(),
                "not a number"
            );
        }
    }

    #[test]
    fn bad_payloads_are_errors() {
        let data = object(false, "x", IDENTITY, IDENTITY, 0);
        assert!(
            decode_object("C3dCube", 1, &data[..0x200]).is_err(),
            "truncated"
        );
        let mut v2 = data.clone();
        v2[0x108..0x10c].copy_from_slice(&2u32.to_le_bytes());
        assert!(decode_object("C3dCube", 1, &v2).is_err(), "unknown version");
        // A camera needs its camera block.
        assert!(decode_camera(1, &data).is_err());
        // A list claiming more entries than it holds, or an absurd count.
        let mut list = vec![1, 0, 0, 0, 1, 0, 0, 0];
        list.extend(5u32.to_le_bytes());
        assert!(decode_list(&list).is_err());
        list[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_list(&list).is_err());
    }

    #[test]
    fn materials_without_the_base_class_are_none() {
        let mut data = object(false, "x", IDENTITY, IDENTITY, 0);
        data[0x114..0x118].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(decode_object("C3dCube", 1, &data).unwrap().material, None);
    }

    #[test]
    fn a_models_resources_end_with_its_description() {
        let res = |type_name: &str, id, data_entry| Resource {
            type_name: type_name.into(),
            id,
            name: String::new(),
            data_entry,
            aux_entry: data_entry + 1,
            user: Default::default(),
        };
        // Two models whose cylinders share an id.
        let all = [
            res("C3dCylinder", 7, 10),
            res("objpresetdesc", 100, 12),
            res("C3dCylinder", 7, 20),
            res("objpresetdesc", 200, 22),
        ];
        let data = |id| {
            model_resources(&all, id)
                .unwrap()
                .held
                .iter()
                .map(|r| r.data_entry)
                .collect::<Vec<_>>()
        };
        assert_eq!(data(100), [10, 12]);
        assert_eq!(data(200), [20, 22]);
        // What a model lacks is looked for elsewhere.
        let all = [
            res("C3dGroupType", 9, 2),
            res("objpresetdesc", 100, 4),
            res("objpresetdesc", 200, 8),
        ];
        let found = model_resources(&all, 200).unwrap();
        assert!(found.held.iter().all(|r| r.id != 9));
        assert!(found.all.iter().any(|r| r.id == 9));

        let of = |classes: &[&str]| {
            let r: Vec<_> = classes.iter().map(|c| res(c, 1, 1)).collect();
            model_content(&r)
        };
        assert_eq!(of(&["C3dCube", "C3dHeightField"]), Some(false));
        assert_eq!(of(&["C3dHeightField", "C3dGroupType"]), Some(true));
        assert_eq!(of(&["C3dPath", "C3dCylinder"]), None);
        assert_eq!(of(&["C3dGroupType"]), None);
        assert!(model_resources(&all, 300).is_err());
    }
}
