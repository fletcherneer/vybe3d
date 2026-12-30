//! Opening Bryce scene documents (`.br3`, decoded by `vybe_formats::scene`) as vybe3d scenes.
//!
//! Shapes, infinite planes, materials (with the textures the scene carries), the sky, the sun and
//! the rendering camera come across. Objects vybe3d can't show yet (terrains, meshes, slabs,
//! lights) are listed in [`Opened::skipped`].

use std::collections::HashMap;
use std::sync::Arc;

use glam::{EulerRot, Mat3, Mat4, Vec2, Vec3};
use vybe_formats::material::TextureRef;
use vybe_formats::picture::Picture;
use vybe_formats::scene::{self as bryce, Kind, Matrix, transform_point};
use vybe_formats::sky::flag;
use vybe_formats::texture::Texture;

use crate::camera::Camera;
use crate::csg::{self, Op};
use crate::material::ObjectMaterial;
use crate::mesh::{Mesh, Primitive};
use crate::plane::PlaneKind;
use crate::scene::{
    DEFAULT_OBJECT_SCALE, Dimming, Light, LightKind, Object, ObjectId, Scene, SceneSky, Source,
};

/// vybe3d units per Bryce unit: Bryce's new objects are unit-sized (a sphere of radius 1), and
/// vybe3d's are [`DEFAULT_OBJECT_SCALE`].
pub const UNIT: f32 = DEFAULT_OBJECT_SCALE;
/// An infinite plane's scale for Bryce's 1: its textures are laid over ten times more Bryce
/// units than a shape's.
const PLANE_SCALE: f32 = 10.0;

/// The shape Bryce's documents have unless set otherwise (640 × 480).
pub const DEFAULT_ASPECT: f32 = 4.0 / 3.0;

/// Bryce's torus radii, in its own space, to the radii of our torus mesh (whose other
/// primitives match Bryce's unit size).
const TORUS_SCALE: f32 = 1.0;

/// A plane higher than this many Bryce units is taken for a cloud layer when its name doesn't
/// say what it is.
const CLOUD_HEIGHT: f32 = 5.0;

/// A Bryce scene, opened.
pub struct Opened {
    pub scene: Scene,
    /// The view Bryce renders through, if the scene has one.
    pub camera: Option<Camera>,
    /// Objects left out, with why.
    pub skipped: Vec<(String, &'static str)>,
    /// The terrains: each one's object in `scene` and its id in the file.
    linked: Vec<(ObjectId, (u32, Option<u32>))>,
}

impl Opened {
    /// Makes the terrains and textured materials refer to the scene file instead of carrying
    /// its data, when `file` says it's in the library: projects never copy CD data. A scene
    /// from anywhere else is the user's own, and they stay embedded, as imported models do.
    pub fn link(&mut self, file: &Source) {
        if let (Source::Library(rel), Some(sky)) = (file, &mut self.scene.sky) {
            sky.origin = Some(rel.clone());
        }
        let Source::Library(rel) = file else {
            return;
        };
        for &(object, (id, cutter)) in &self.linked {
            if let Some(o) = self.scene.get_mut(object) {
                let cutter = cutter.map(|c| format!("/{c}")).unwrap_or_default();
                o.source = Source::Library(format!("{rel}#{id}{cutter}"));
            }
        }
        let materials = self
            .scene
            .objects
            .iter_mut()
            .map(|o| &mut o.material)
            .chain(
                self.scene
                    .lights
                    .iter_mut()
                    .filter_map(|l| l.gel.as_deref_mut()),
            );
        for m in materials {
            if !m.textures.is_empty() || !m.pictures.is_empty() {
                m.origin = Some(rel.clone());
            }
        }
    }
}

/// The file extension of object libraries.
const LIBRARY_EXTENSION: &str = "obp";

/// Splits `…/x.obp@7` into the library file and the model's id.
fn model_reference(path: &std::path::Path) -> Option<(std::path::PathBuf, u32)> {
    let (file, id) = path.to_str()?.rsplit_once('@')?;
    let file = std::path::PathBuf::from(file);
    let is_library = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(LIBRARY_EXTENSION));
    is_library.then_some((file, id.parse().ok()?))
}

/// Whether `path` names something whose objects projects can refer to: a scene, or one model
/// of an object library (`x.obp@<model id>`).
pub fn holds_objects(path: &std::path::Path) -> bool {
    is_scene(path) || model_reference(path).is_some()
}

/// Splits a reference made by [`Opened::link`] into the scene file and the terrain's
/// id. `None` for any other path.
pub fn geometry_reference(rel: &str) -> Option<(&str, u32, Option<u32>)> {
    let (file, id) = rel.rsplit_once('#')?;
    // `#12/34` is the surface cutter 34 gave object 12.
    let (id, cutter) = match id.split_once('/') {
        Some((id, cutter)) => (id, Some(cutter.parse().ok()?)),
        None => (id, None),
    };
    holds_objects(std::path::Path::new(file)).then_some((file, id.parse().ok()?, cutter))
}

/// The geometry of the terrain, mesh or cut shape with `id` in the file at `path` (`None`), and
/// of the surface each of its cutters (by id) gave it. All at once, since cutting is slow and
/// makes them together.
pub fn read_geometry(
    path: &std::path::Path,
    id: u32,
) -> crate::Result<Vec<(Option<u32>, Arc<Mesh>)>> {
    let scene = decode_file(path)?;
    let all = parts(&scene);
    let (base, faces) = match all.iter().find(|p| p.object.id == id) {
        Some(p) => p.cut_apart(&|c| wears_its_own(&scene, p.object, c)),
        // A negative object that opens the ground is only listed as its group's cutter.
        None => {
            let cutter = all
                .iter()
                .flat_map(|p| &p.cuts)
                .find(|(_, c)| c.object.id == id);
            (cutter.and_then(|(_, p)| p.solid()), Vec::new())
        }
    };
    Ok(base
        .into_iter()
        .map(|o| (None, o.mesh))
        .chain(faces.into_iter().map(|(c, o)| (Some(c.id), o.mesh)))
        .collect())
}

/// Whether the surface `cutter` leaves on `base` looks different from `base`'s own.
fn wears_its_own(b: &bryce::Scene, base: &bryce::Object, cutter: &bryce::Object) -> bool {
    material(b, cutter).is_some_and(|m| Some(m) != material(b, base))
}

/// Bryce's cube spans ±0.5 in its own space, where its other primitives (and vybe3d's cube)
/// span ±1.
const CUBE_SIZE: f32 = 0.5;

fn dimming(flags2: u32) -> Dimming {
    use vybe_formats::sky::{LIGHT_NO_DIMMING, LIGHT_SQUARED_DIMMING};
    if flags2 & LIGHT_NO_DIMMING != 0 {
        Dimming::None
    } else if flags2 & LIGHT_SQUARED_DIMMING != 0 {
        Dimming::Squared
    } else {
        Dimming::Linear
    }
}

/// Object attribute bits (the flags word at 0x110) that make booleans within a group.
const POSITIVE: u32 = 0x08;
const NEGATIVE: u32 = 0x10;
const INTERSECT: u32 = 0x20;
/// The same word's bit for an object that isn't drawn (its children still are).
const HIDDEN: u32 = 0x01;

/// Whether a light's material colours its light by direction: it has textures, one of them
/// procedural in its diffuse channel.
fn is_gel(m: &vybe_formats::material::Material) -> bool {
    m.flags & GEL_TEXTURED != 0
        && m.diffuse_color
            .textures
            .iter()
            .any(|t| matches!(t, Some(TextureRef::Procedural(_))))
}

/// The material flag that turns its textures on.
const GEL_TEXTURED: u32 = 0x40;

/// The light class that's drawn as a solid, `square light` in Bryce.
const SQUARE_LIGHT: &str = "C3dCubeLight";

/// An object with its place in the world, and what its group's negative and intersecting
/// members cut from it.
#[derive(Clone)]
struct Part<'a> {
    object: &'a bryce::Object,
    world: Matrix,
    cuts: Vec<(Op, Part<'a>)>,
    /// The other positive members of its group that could swallow it, with their places.
    merged: Vec<(&'a bryce::Object, Matrix)>,
    /// A positive member of a group, so part of its solid.
    positive_member: bool,
}

/// Whether all of `obj` is inside `container`, a sphere, cube or cylinder. Only those are
/// tested: cutting one mesh by another to find the rest takes gigabytes on terrains.
fn encloses(container: &bryce::Object, place: &Matrix, obj: &Object) -> bool {
    let Some(outer) = shape(container, place) else {
        return false;
    };
    let crate::scene::Source::Primitive(primitive) = outer.source else {
        return false;
    };
    let inside: fn(Vec3) -> bool = match primitive {
        Primitive::Sphere => |p| p.length() < INSIDE,
        Primitive::Cube => |p| p.abs().max_element() < INSIDE,
        Primitive::Cylinder => |p| p.x.hypot(p.z) < INSIDE && p.y.abs() < INSIDE,
        _ => return false,
    };
    let into = outer.matrix().inverse() * obj.matrix();
    let points = &obj.mesh.positions;
    !points.is_empty() && points.iter().all(|p| inside(into.transform_point3(*p)))
}

/// How far out, of a shape's −1..1, a point still counts as inside it: two shapes in the same
/// place don't swallow each other.
const INSIDE: f32 = 0.999;

/// Every object to show or light the scene with. Negative and intersecting objects aren't
/// listed: they're recorded on the positive parts of their group.
fn parts(b: &bryce::Scene) -> Vec<Part<'_>> {
    fn role(o: &bryce::Object) -> Option<Op> {
        if o.flags2 & NEGATIVE != 0 {
            Some(Op::Subtract)
        } else if o.flags2 & INTERSECT != 0 {
            Some(Op::Intersect)
        } else {
            None
        }
    }
    fn walk<'a>(o: &'a bryce::Object, parent: &Matrix) -> Vec<Part<'a>> {
        let world = bryce::compose(&o.local(), parent);
        let mut out = vec![Part {
            object: o,
            world,
            cuts: Vec::new(),
            merged: Vec::new(),
            positive_member: false,
        }];
        out.extend(group(&o.children, &bryce::compose(&o.placement, parent)));
        out
    }
    fn group<'a>(members: &'a [bryce::Object], parent: &Matrix) -> Vec<Part<'a>> {
        let (mut shown, mut cutters) = (Vec::new(), Vec::new());
        for o in members {
            match role(o) {
                Some(op) => cutters.extend(walk(o, parent).into_iter().map(|p| (op, p))),
                None => {
                    let cut = o.flags2 & POSITIVE != 0;
                    shown.extend(walk(o, parent).into_iter().map(|p| (cut, p)));
                }
            }
        }
        // Flat containers have nothing to cut with.
        cutters.retain(|(_, p)| !matches!(p.object.kind, Kind::Group));
        let containers: Vec<_> = shown
            .iter()
            .filter(|(cut, p)| {
                *cut && matches!(p.object.kind, Kind::Sphere | Kind::Cube | Kind::Cylinder)
            })
            .map(|(_, p)| (p.object, p.world))
            .collect();
        shown
            .into_iter()
            .map(|(cut, mut p)| {
                if cut {
                    p.positive_member = p.object.flags2 & POSITIVE != 0;
                    p.cuts.extend(cutters.iter().cloned());
                    let others = containers.iter().filter(|(o, _)| o.id != p.object.id);
                    p.merged.extend(others.copied());
                }
                p
            })
            .collect()
    }
    // Only members of a group cut each other: loose negative and intersect objects are just
    // not drawn.
    let mut all: Vec<Part> = b
        .objects
        .iter()
        .filter(|o| role(o).is_none())
        .flat_map(|o| walk(o, &bryce::IDENTITY))
        .collect();
    // Only a see-through member shows what's inside it, so only those are worth merging with.
    for part in &mut all {
        part.merged
            .retain(|(o, _)| material(b, o).is_some_and(|m| m.material.transparency.value > 0.0));
    }
    all
}

impl<'a> Part<'a> {
    /// The object as vybe3d shows it: its shape, place and cuts (not its material). `None` if
    /// it isn't a solid or surface, or nothing is left of it. A cut shape keeps no
    /// [`crate::scene::Source`] of its own; it's linked by id.
    fn solid(&self) -> Option<Object> {
        self.cut_apart(&|_| false).0
    }

    /// [`Part::solid`], with the surfaces of the cutters `apart` picks as objects of their own
    /// (each placed like its cutter), so they can wear the cutter's material.
    fn cut_apart(
        &self,
        apart: &dyn Fn(&bryce::Object) -> bool,
    ) -> (Option<Object>, Vec<(&'a bryce::Object, Object)>) {
        let Some(mut obj) = shape(self.object, &self.world) else {
            return (None, Vec::new());
        };
        // Positive members merge: one wholly inside another has no surface left.
        if self.merged.iter().any(|(o, m)| encloses(o, m, &obj)) {
            return (None, Vec::new());
        }
        if self.cuts.is_empty() {
            return (self.merge_away(obj), Vec::new());
        }
        obj.cut_from = obj.primitive();
        let to_base = obj.matrix().inverse();
        let cutters: Vec<_> = self
            .cuts
            .iter()
            .filter_map(|(op, c)| Some((*op, c.object, c.solid()?)))
            .collect();
        let cuts: Vec<_> = cutters
            .iter()
            .map(|(op, _, c)| (*op, c.mesh.clone(), to_base * c.matrix()))
            .collect();
        obj.source = crate::scene::Source::Embedded;
        // Imported meshes are often open skins (TheLight's lightning), which get no cut faces.
        if matches!(self.object.kind, Kind::Mesh) && !csg::is_closed(&obj.mesh) {
            let trimmed = csg::trim(&obj.mesh, &cuts).map(|mesh| {
                obj.mesh = mesh;
                obj
            });
            return (trimmed, Vec::new());
        }
        let wanted: Vec<bool> = cutters.iter().map(|(_, o, _)| apart(o)).collect();
        let result = csg::cut_apart(&obj.mesh, &cuts, &wanted);
        let faces: Vec<_> = result
            .faces
            .into_iter()
            .map(|(i, mesh)| {
                let (_, source, cutter) = &cutters[i];
                let mut face = cutter.clone();
                face.mesh = mesh;
                face.source = crate::scene::Source::Embedded;
                (*source, face)
            })
            .collect();
        let base = result.base.and_then(|mesh| {
            obj.mesh = mesh;
            self.merge_away(obj)
        });
        let faces = faces
            .into_iter()
            .filter_map(|(source, face)| Some((source, self.merge_away(face)?)))
            .collect();
        (base, faces)
    }

    /// `obj` without the parts inside the see-through positive members it merges with. Terrains
    /// and imported meshes are left whole, as cutting them takes too long.
    fn merge_away(&self, mut obj: Object) -> Option<Object> {
        if matches!(self.object.kind, Kind::Terrain | Kind::Mesh) {
            return Some(obj);
        }
        let to_base = obj.matrix().inverse();
        let (lo, hi) = obj.bounds();
        let cuts: Vec<_> = self
            .merged
            .iter()
            .filter_map(|(o, m)| shape(o, m))
            .filter(|c| {
                let (a, b) = c.bounds();
                lo.cmplt(b).all() && a.cmplt(hi).all()
            })
            .map(|c| (Op::Subtract, c.mesh.clone(), to_base * c.matrix()))
            .collect();
        if !cuts.is_empty() {
            obj.cut_from = obj.primitive();
            obj.mesh = csg::trim(&obj.mesh, &cuts)?;
            obj.source = crate::scene::Source::Embedded;
        }
        Some(obj)
    }
}

/// The uncut shape of a primitive, terrain or imported mesh, placed by `m`.
fn shape(o: &bryce::Object, m: &Matrix) -> Option<Object> {
    let primitive = match &o.kind {
        Kind::Cube => Primitive::Cube,
        Kind::Light(c) if c == SQUARE_LIGHT => Primitive::Cube,
        Kind::Sphere => Primitive::Sphere,
        Kind::Cone => Primitive::Cone,
        Kind::Cylinder => Primitive::Cylinder,
        Kind::Torus => Primitive::Torus,
        Kind::Pyramid => Primitive::Pyramid,
        Kind::Disc => Primitive::Disc,
        Kind::Square => Primitive::Square,
        Kind::Terrain => {
            let t = o.terrain.as_ref()?;
            let mut obj = Object::new(o.name.clone(), terrain_mesh(t), 1.0);
            obj.source = crate::scene::Source::Embedded;
            place(&mut obj, &bryce::compose(&terrain_frame(t), m));
            return Some(obj);
        }
        Kind::Mesh => {
            let t = o.mesh.as_ref().filter(|t| !t.faces.is_empty())?;
            let mut obj = Object::new(o.name.clone(), triangle_mesh(t), 1.0);
            obj.source = crate::scene::Source::Embedded;
            place(&mut obj, m);
            return Some(obj);
        }
        _ => return None,
    };
    let mut obj = match o.torus {
        // A reshaped torus has geometry of its own (kept in the project when saved).
        Some([tube, ring]) => {
            let mesh = crate::mesh::torus(ring as f32 * TORUS_SCALE, tube as f32 * TORUS_SCALE);
            let mut t = Object::new(o.name.clone(), mesh, 1.0);
            t.source = crate::scene::Source::Embedded;
            t
        }
        None => {
            let mut p = Object::new(o.name.clone(), primitive.mesh(), 1.0);
            p.source = crate::scene::Source::Primitive(primitive);
            p
        }
    };
    place(&mut obj, m);
    if primitive == Primitive::Cube {
        obj.scale *= CUBE_SIZE;
    }
    Some(obj)
}

/// The file extension of Bryce scenes.
pub const EXTENSION: &str = "br3";

/// Whether `path` names a Bryce scene, by its extension.
pub fn is_scene(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// Reads and opens a Bryce scene file.
pub fn read_file(path: &std::path::Path) -> crate::Result<Opened> {
    Ok(open(&decode_file(path)?))
}

fn decode_file(path: &std::path::Path) -> crate::Result<bryce::Scene> {
    use crate::Context;
    let what = || format!("can't open {}", path.display());
    let model = model_reference(path);
    let data = std::fs::read(model.as_ref().map_or(path, |(f, _)| f)).with_context(what)?;
    let file = vybe_ccmf::CcmfFile::parse(data)
        .map_err(vybe_formats::Error::from)
        .with_context(what)?;
    match model {
        Some((_, id)) => bryce::read_model(&file, id),
        None => bryce::read(&file),
    }
    .with_context(what)
}

/// Converts a decoded Bryce scene.
pub fn open(b: &bryce::Scene) -> Opened {
    let sky = b.sky.clone().map(|s| {
        let mut sky = SceneSky::new(None, s, b.sun.clone());
        sky.clouds = sky.sky.cloud_textures.map(|id| b.texture(id).cloned());
        sky
    });
    let mut scene = Scene::default();
    scene.sky = sky;
    scene.default_ground = false;
    let mut out = convert(b, parts(b), scene);
    out.camera = b.camera().map(|c| camera(c, aspect(b.size)));
    if let (Some(sky), Some(camera)) = (&mut out.scene.sky, &out.camera) {
        unlink_sun(sky, camera);
    }
    out
}

/// Some skies give the sun's direction relative to the camera (x right, y up, z ahead), so it
/// keeps its place in the picture. vybe3d can't follow the camera yet: the direction is turned
/// into the world's once, for the scene's own camera.
fn unlink_sun(sky: &mut SceneSky, camera: &Camera) {
    if !sky.sky.has(flag::SUN_LINKED_TO_VIEW) {
        return;
    }
    let [x, y, z] = sky.sun.direction.map(|v| v as f32);
    let (forward, right, up) = camera.basis();
    let world = right * x + up * y + forward * z;
    // Stored in Bryce's frame, like any sun.
    sky.sun.direction = [world.x, world.y, -world.z].map(f64::from);
    sky.sky.set(flag::SUN_LINKED_TO_VIEW, false);
}

/// Adds the parts of `b` to `scene`.
fn convert(b: &bryce::Scene, parts: Vec<Part>, mut scene: Scene) -> Opened {
    let mut skipped = Vec::new();
    let mut linked = Vec::new();
    for part in parts {
        let (o, m) = (part.object, part.world);
        match &o.kind {
            Kind::Plane | Kind::Slab => {
                // A slab is a thick plane (y −1..1 in its own space): seen from above, the
                // plane at its top. They're water on the CD unless named otherwise.
                let (height, kind) = if o.kind == Kind::Slab {
                    let top = transform_point(&m, [0.0, 1.0, 0.0])[1] as f32;
                    let kind = match plane_kind(&o.name, top) {
                        PlaneKind::Ground if !is_ground_name(&o.name) => PlaneKind::Water,
                        k => k,
                    };
                    (top, kind)
                } else {
                    let y = m[3][1] as f32;
                    (y, plane_kind(&o.name, y))
                };
                let mut p = Object::plane(kind);
                p.name = o.name.clone();
                p.position.y = height * UNIT;
                if let Some(mat) = material(b, o) {
                    // Object Space textures follow the plane's own place and size.
                    if o.kind == Kind::Plane && in_object_space(&mat) {
                        let size = |axis: usize| {
                            let [x, y, z] = [m[axis][0], m[axis][1], m[axis][2]];
                            (x * x + y * y + z * z).sqrt() as f32 * PLANE_SCALE
                        };
                        p.position.x = m[3][0] as f32 * UNIT;
                        p.position.z = -m[3][2] as f32 * UNIT;
                        p.scale = Vec3::new(size(0), 1.0, size(2));
                    }
                    p.material = mat;
                }
                scene.add(p);
                // Negative objects can't be cut out of a plane with no end: they come along,
                // and open the ground where they are.
                if kind == PlaneKind::Ground {
                    for (op, cutter) in &part.cuts {
                        let (Op::Subtract, Some(mut hole)) = (op, cutter.solid()) else {
                            continue;
                        };
                        let source = cutter.object;
                        hole.cuts_ground = true;
                        // Not drawn in the live view, so not to be picked by accident there.
                        hole.locked = true;
                        if let Some(mat) = material(b, source) {
                            hole.material = mat;
                        }
                        let id = scene.add(hole);
                        if matches!(source.kind, Kind::Terrain | Kind::Mesh) {
                            linked.push((id, (source.id, None)));
                        }
                    }
                }
                continue;
            }
            // Containers and helpers: their members are already in the walk.
            Kind::Group | Kind::Camera | Kind::Path => continue,
            Kind::Mesh if o.mesh.as_ref().is_none_or(|t| t.faces.is_empty()) => {
                skipped.push((o.name.clone(), "empty meshes aren't shown"));
                continue;
            }
            Kind::Terrain
            | Kind::Mesh
            | Kind::Cube
            | Kind::Sphere
            | Kind::Cone
            | Kind::Cylinder
            | Kind::Torus
            | Kind::Pyramid
            | Kind::Disc
            | Kind::Square => {}
            Kind::Light(class) if class != SQUARE_LIGHT => {
                let kind = match (class.as_str(), &o.light) {
                    ("C3dSphereLight", Some(_)) => LightKind::Point,
                    ("C3dConeLight", Some(l)) => LightKind::Spot {
                        falloff: l.cone_falloff.unwrap_or(0.0) as f32,
                    },
                    _ => {
                        skipped.push((o.name.clone(), "lights of this shape aren't supported yet"));
                        continue;
                    }
                };
                let l = o.light.as_ref().expect("matched above");
                // Bryce tints the light by its object's diffuse colour (when it has no gel).
                // A radial light with a textured material shines the texture instead (a gel).
                let gel = (kind == LightKind::Point)
                    .then(|| material(b, o))
                    .flatten()
                    .filter(|m| is_gel(&m.material))
                    .map(Box::new);
                let tint = b
                    .material(o.material.unwrap_or(0))
                    .filter(|_| gel.is_none())
                    .map_or([1.0; 3], |m| m.diffuse_color.color.0);
                scene.lights.push(Light {
                    name: o.name.clone(),
                    kind,
                    color: std::array::from_fn(|i| l.color.0[i] * tint[i]),
                    gel,
                    intensity: l.intensity as f32,
                    matrix: world_matrix(&m),
                    visible: o.flags2 & vybe_formats::sky::LIGHT_ON != 0,
                    dimming: dimming(o.flags2),
                    casts_shadows: o.flags2 & vybe_formats::sky::LIGHT_NO_SHADOWS == 0,
                    glow: (o.flags2 & vybe_formats::sky::LIGHT_VISIBLE != 0)
                        .then(|| b.material(o.material.unwrap_or(0)))
                        .flatten()
                        .map(|m| Box::new(m.clone())),
                });
                continue;
            }
            // A square light in a group is part of the group's solid, and drawn as a cube in
            // its own material; on its own it isn't seen. The CD's give no light (colour and
            // intensity 0); one that would isn't lit from yet.
            Kind::Light(_) => {
                if o.light.as_ref().is_some_and(|l| l.intensity > 0.0) {
                    skipped.push((o.name.clone(), "square lights give no light yet"));
                }
                if !part.positive_member {
                    continue;
                }
            }
            Kind::Other(_) => {
                skipped.push((o.name.clone(), "unknown kind of object"));
                continue;
            }
        };
        let (base, faces) = part.cut_apart(&|c| wears_its_own(b, o, c));
        // Shapes with geometry of their own are read back from the file by id.
        // (A reshaped torus is embedded too, but is kept in the project as it is.)
        let merged = !part.merged.is_empty()
            && base
                .as_ref()
                .is_some_and(|b| b.source == crate::scene::Source::Embedded);
        let own = merged || !part.cuts.is_empty() || matches!(o.kind, Kind::Terrain | Kind::Mesh);
        let base = base.map(|obj| (o, obj, own.then_some((o.id, None))));
        let faces = faces
            .into_iter()
            .map(|(cutter, obj)| (cutter, obj, Some((o.id, Some(cutter.id)))));
        for (wears, mut obj, link) in base.into_iter().chain(faces) {
            obj.visible = o.flags2 & HIDDEN == 0;
            if let Some(mat) = material(b, wears) {
                obj.material = mat;
            }
            let id = scene.add(obj);
            if let Some(link) = link {
                linked.push((id, link));
            }
        }
    }
    Opened {
        scene,
        camera: None,
        skipped,
        linked,
    }
}

/// An imported mesh in vybe3d's frame: z changes sign, so the winding turns round. Corners
/// sharing a point and a smoothing normal share a vertex; without smoothing normals every face
/// is flat.
fn triangle_mesh(t: &bryce::TriMesh) -> Arc<Mesh> {
    let flip = |v: [f32; 3]| Vec3::from_array(v) * FLIP;
    let (mut positions, mut normals, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    let mut shared: HashMap<(u32, u32), u32> = HashMap::new();
    for f in &t.faces {
        for k in [0, 2, 1] {
            let point = f.points[k];
            let mut add = |normal: [f32; 3]| {
                positions.push(flip(t.points[point as usize]));
                normals.push(flip(normal).normalize_or(Vec3::Y));
                positions.len() as u32 - 1
            };
            indices.push(if t.normals.is_empty() {
                add(f.normal)
            } else {
                let n = f.normals[k];
                *shared
                    .entry((point, n))
                    .or_insert_with(|| add(t.normals[n as usize]))
            });
        }
    }
    Mesh::new(positions, Some(normals), None, indices)
}

/// One model of an object library as objects standing on the ground at the middle of the world,
/// ready to add as a group. `file` is how a project refers to the library file.
pub fn read_model(path: &std::path::Path, id: u32, file: &Source) -> crate::Result<Vec<Object>> {
    let mut reference = path.as_os_str().to_owned();
    reference.push(format!("@{id}"));
    let model = decode_file(std::path::Path::new(&reference))?;
    let mut opened = convert(&model, parts(&model), Scene::default());
    if let Source::Library(rel) = file {
        opened.link(&Source::Library(format!("{rel}@{id}")));
    }
    let mut parts = opened.scene.objects;
    let bounds = parts
        .iter()
        .map(Object::bounds)
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
    if let Some((lo, hi)) = bounds {
        let base = Vec3::new((lo.x + hi.x) * 0.5, lo.y, (lo.z + hi.z) * 0.5);
        parts.iter_mut().for_each(|o| o.position -= base);
    }
    Ok(parts)
}

/// A terrain's mesh: the grid at its own resolution, as Bryce renders it (flat triangles, fixed
/// split), less the parts outside its clipping bracket. Lattices are mirrored below their base.
/// Rows go in reverse, last first, because vybe3d's z runs the other way ([`FLIP`]); that keeps
/// the object's transform unmirrored, though each cell's split diagonal runs the other way
/// across Bryce's grid.
fn terrain_mesh(t: &bryce::HeightField) -> Arc<Mesh> {
    let n = t.size;
    let grid: Vec<f32> = (0..n * n).map(|i| t.height(i % n, n - 1 - i / n)).collect();
    let top = crate::import::terrain_mesh_where(&grid, n, |h| t.kept(h));
    if t.lattice {
        crate::terrain::mirrored(&top)
    } else {
        top
    }
}

/// Maps a terrain mesh (x and z over −1..1, height −1..1; a lattice's underside down to −3) onto
/// the terrain's grid units, the space its origin matrix expects: x and z from −n/2 in whole
/// steps, heights centred on 0 (u16 − 32767.5). Written for a mesh in vybe3d's frame, which
/// [`place`] flips on both sides: with the rows reversed, z needs no flip of its own.
fn terrain_frame(t: &bryce::HeightField) -> Matrix {
    let half = (t.size as f64 - 1.0) / 2.0;
    let rise = f64::from(u16::MAX) / 2.0;
    // A lattice spans twice the height, centred on its base: the mesh's −3..1 to −1..1.
    let (sy, ty) = if t.lattice {
        (rise / 2.0, rise / 2.0)
    } else {
        (rise, 0.0)
    };
    [
        [half, 0.0, 0.0],
        [0.0, sy, 0.0],
        [0.0, 0.0, half],
        [-0.5, ty, -0.5],
    ]
}

/// Which kind of infinite plane a Bryce plane is: by its name, else by its height (in Bryce
/// units). Bryce has one plane class; its library picks the material that makes it ground,
/// water or cloud.
fn plane_kind(name: &str, height: f32) -> PlaneKind {
    let n = name.to_lowercase();
    if n.contains("water") || n.contains("sea") || n.contains("ocean") || n.contains("lake") {
        PlaneKind::Water
    } else if n.contains("cloud") || n.contains("fog") || n.contains("sky") || height > CLOUD_HEIGHT
    {
        PlaneKind::Cloud
    } else {
        PlaneKind::Ground
    }
}

/// Whether a name says the object is ground.
fn is_ground_name(name: &str) -> bool {
    let n = name.to_lowercase();
    ["ground", "land", "floor", "earth", "sand", "desert"]
        .iter()
        .any(|w| n.contains(w))
}

/// The textures and pictures of a scene file, which its materials refer to by resource id.
#[derive(Debug, Clone, Default)]
pub struct SceneTextures {
    textures: Vec<(u32, Texture)>,
    pictures: Vec<(u32, Picture)>,
}

impl SceneTextures {
    pub fn new(textures: Vec<(u32, Texture)>, pictures: Vec<(u32, Picture)>) -> Self {
        Self { textures, pictures }
    }

    /// Gives a library scene's sky its cloud textures.
    pub fn attach_clouds(&self, sky: &mut SceneSky) {
        for (slot, id) in sky.clouds.iter_mut().zip(sky.sky.cloud_textures) {
            if slot.is_none() && id != 0 {
                *slot = self
                    .textures
                    .iter()
                    .find(|(i, _)| *i == id)
                    .map(|(_, t)| t.clone());
            }
        }
    }

    /// Gives `m` the ones its channels use. One that isn't in the file is left out.
    pub fn attach(&self, m: &mut ObjectMaterial) {
        let used: Vec<TextureRef> = m.material.textures().collect();
        for t in used {
            match t {
                TextureRef::Procedural(id) if m.texture(id).is_none() => {
                    if let Some(t) = self.textures.iter().find(|(i, _)| *i == id) {
                        m.textures.push(t.clone());
                    }
                }
                TextureRef::Picture(id) if m.picture(id).is_none() => {
                    if let Some(p) = self.pictures.iter().find(|(i, _)| *i == id) {
                        m.pictures.push(p.clone());
                    }
                }
                _ => {}
            }
        }
    }
}

/// The textures of the scene file at `path`.
pub fn read_textures(path: &std::path::Path) -> crate::Result<SceneTextures> {
    let scene = decode_file(path)?;
    Ok(SceneTextures::new(scene.textures, scene.pictures))
}

/// The object's material and the textures it uses, from the scene.
/// Whether any of `m`'s textures is laid out in its object's own space (Bryce mapping 0).
fn in_object_space(m: &ObjectMaterial) -> bool {
    m.textures.iter().any(|(_, t)| t.mapping == 0)
}

fn material(b: &bryce::Scene, o: &bryce::Object) -> Option<ObjectMaterial> {
    let mut out = ObjectMaterial {
        material: b.material(o.material?)?.clone(),
        ..ObjectMaterial::default()
    };
    for t in out.material.textures().collect::<Vec<_>>() {
        match t {
            TextureRef::Procedural(id) if out.texture(id).is_none() => {
                if let Some(t) = b.texture(id) {
                    out.textures.push((id, t.clone()));
                }
            }
            TextureRef::Picture(id) if out.picture(id).is_none() => {
                if let Some((_, p)) = b.pictures.iter().find(|(i, _)| *i == id) {
                    out.pictures.push((id, p.clone()));
                }
            }
            _ => {}
        }
    }
    Some(out.sanitized())
}

/// Bryce's object-to-world matrix as vybe3d's position, rotation, scale and skew.
fn place(obj: &mut Object, m: &Matrix) {
    // Bryce's rows are the images of the axes: glam's columns. Both ends of the map change
    // frame (F·M·F), so shapes keep their handedness.
    let col = |r: usize| Vec3::new(m[r][0] as f32, m[r][1] as f32, m[r][2] as f32);
    let flip = Mat3::from_diagonal(FLIP);
    let linear = flip * Mat3::from_cols(col(0), col(1), col(2)) * flip;
    let (rotation, scale, skew) = decompose(linear);
    obj.position = point(m[3]) * UNIT;
    let (y, x, z) = rotation.to_euler(EulerRot::YXZ);
    obj.rotation = Vec3::new(x, y, z).map(f32::to_degrees);
    obj.scale = scale * UNIT;
    obj.skew = skew;
}

/// Bryce's frame is left-handed (x right, y up, z away from the viewer) and vybe3d's
/// right-handed, so z changes sign between them.
const FLIP: Vec3 = Vec3::new(1.0, 1.0, -1.0);

/// A Bryce point or direction in vybe3d's frame (in Bryce units).
fn point(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32) * FLIP
}

/// Bryce's object-to-world matrix as a vybe3d one: z flipped on both sides, in vybe3d units.
fn world_matrix(m: &Matrix) -> Mat4 {
    let col = |r: usize| Vec3::new(m[r][0] as f32, m[r][1] as f32, m[r][2] as f32);
    let flip = Mat3::from_diagonal(FLIP);
    let linear = flip * Mat3::from_cols(col(0), col(1), col(2)) * flip * UNIT;
    Mat4::from_cols(
        linear.x_axis.extend(0.0),
        linear.y_axis.extend(0.0),
        linear.z_axis.extend(0.0),
        (point(m[3]) * UNIT).extend(1.0),
    )
}

/// Splits a linear map into rotation × scale × skew, with the skew identity whenever the map is
/// a rotation and a scale along the object's axes. A mirroring map gets a negative x scale.
pub fn decompose(m: Mat3) -> (glam::Quat, Vec3, Mat3) {
    // Mirror on x first if need be, so the rest is a proper rotation; the mirror goes back into
    // the scale at the end.
    let flip = Mat3::from_diagonal(Vec3::new(m.determinant().signum(), 1.0, 1.0));
    let mf = m * flip;
    // Polar decomposition mf = R·P, by averaging R with its inverse transpose.
    let mut r = mf;
    for _ in 0..30 {
        if r.determinant().abs() < 1e-12 {
            break;
        }
        let next = (r + r.inverse().transpose()) * 0.5;
        let done = (next - r).to_cols_array().iter().all(|d| d.abs() < 1e-7);
        r = next;
        if done {
            break;
        }
    }
    if !r.is_finite() || (r.determinant() - 1.0).abs() > 1e-3 {
        // Flattened to nothing: no rotation, the whole map as skew.
        return (glam::Quat::IDENTITY, Vec3::ONE, m);
    }
    let pf = r.transpose() * mf * flip;
    let scale = Vec3::new(pf.x_axis.x, pf.y_axis.y, pf.z_axis.z);
    let safe = scale.map(|s| if s.abs() > 1e-9 { s } else { 1.0 });
    let skew = Mat3::from_diagonal(safe.recip()) * pf;
    (glam::Quat::from_mat3(&r).normalize(), scale, skew)
}

/// The picture's width over its height, from the document size.
fn aspect(size: Option<[u32; 2]>) -> f32 {
    size.map_or(DEFAULT_ASPECT, |[w, h]| w as f32 / h as f32)
}

/// Bryce's camera as an orbit camera looking the same way from the same place.
pub fn camera(c: &bryce::Camera, aspect: f32) -> Camera {
    /// The angle Bryce's picture spans from side to side, per unit of its camera's field of
    /// view (docs/formats/scene.md: measured).
    const WIDTH_PER_FOV: f32 = 0.8;
    let eye = point(c.eye()) * UNIT;
    let forward = point(c.forward()).normalize_or(Vec3::NEG_Z);
    // Orbit cameras sit at target + (sin yaw cos pitch, sin pitch, cos yaw cos pitch) · distance.
    let back = -forward;
    let pitch = back.y.clamp(-1.0, 1.0).asin();
    let yaw = back.x.atan2(back.z);
    // Aim at the ground ahead when looking down, else at a middle distance.
    let distance = if forward.y < -0.05 {
        eye.y / -forward.y
    } else {
        Camera::default().distance
    }
    .clamp(Camera::MIN_FRAME_DISTANCE, Camera::MAX_FRAME_DISTANCE);
    // Bryce's picture spans `WIDTH_PER_FOV` of its field of view across, whatever its shape;
    // vybe3d's field of view is vertical.
    // Zoom scales how much the picture spans: above 1 shows more, below 1 magnifies.
    let zoom = Some(c.zoom[0] as f32)
        .filter(|z| z.is_finite() && *z > 0.0)
        .unwrap_or(1.0);
    let half_width = (c.fov as f32 * 0.5 * WIDTH_PER_FOV).tan() * zoom;
    let vertical = 2.0 * (half_width / aspect).atan();
    // Pan moves the picture by that fraction of its width to the right and of its height down.
    let shift = Vec2::new(-2.0 * c.pan[0] as f32, 2.0 * c.pan[1] as f32);
    // The bank shows in the camera's up axis: how far that leans from upright, seen along the
    // view. Looking straight up or down there's no upright to lean from.
    let right = forward.cross(Vec3::Y).normalize_or_zero();
    let up = point(c.up());
    let roll = up.dot(right).atan2(up.dot(right.cross(forward)));
    Camera {
        roll: if right != Vec3::ZERO && roll.is_finite() {
            roll
        } else {
            0.0
        },
        shift: if shift.is_finite() { shift } else { Vec2::ZERO },
        yaw,
        pitch: pitch.clamp(Camera::MIN_PITCH, Camera::MAX_PITCH),
        distance,
        target: eye + forward * distance,
        fov_deg: vertical
            .to_degrees()
            .clamp(Camera::MIN_FOV, Camera::MAX_FOV),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3Swizzles;

    fn close(a: Mat3, b: Mat3) -> bool {
        (a - b).to_cols_array().iter().all(|d| d.abs() < 1e-4)
    }

    fn recompose((r, s, k): (glam::Quat, Vec3, Mat3)) -> Mat3 {
        Mat3::from_quat(r) * Mat3::from_diagonal(s) * k
    }

    #[test]
    fn rotation_and_scale_decompose_without_skew() {
        let m = Mat3::from_quat(glam::Quat::from_euler(EulerRot::YXZ, 0.7, -0.3, 0.2))
            * Mat3::from_diagonal(Vec3::new(2.0, 0.5, 3.0));
        let d = decompose(m);
        assert!(close(d.2, Mat3::IDENTITY), "{:?}", d.2);
        assert!((d.1 - Vec3::new(2.0, 0.5, 3.0)).abs().max_element() < 1e-4);
        assert!(close(recompose(d), m));
    }

    #[test]
    fn shear_and_mirrors_survive() {
        let shear = Mat3::from_cols(Vec3::X, Vec3::new(0.6, 1.0, 0.0), Vec3::Z);
        let m = Mat3::from_rotation_y(1.1) * shear * Mat3::from_diagonal(Vec3::new(1.0, 2.0, 1.0));
        let d = decompose(m);
        assert!(!close(d.2, Mat3::IDENTITY));
        assert!(close(recompose(d), m));
        let mirrored = Mat3::from_diagonal(Vec3::new(-1.0, 1.0, 1.0)) * Mat3::from_rotation_x(0.4);
        let d = decompose(mirrored);
        assert!(d.1.x < 0.0, "mirrored on x: {:?}", d.1);
        assert!(close(recompose(d), mirrored));
    }

    #[test]
    fn flattened_maps_dont_break() {
        let flat = Mat3::from_diagonal(Vec3::new(1.0, 0.0, 1.0));
        let d = decompose(flat);
        assert!(close(recompose(d), flat));
        assert!(d.0.is_finite() && d.1.is_finite() && d.2.is_finite());
    }

    #[test]
    fn placement_changes_frame_without_mirroring_shapes() {
        // Turned 30° about y, scaled 2, at (1, 2, 3) in Bryce's frame.
        let (s, c) = 30f64.to_radians().sin_cos();
        let m: Matrix = [
            [2.0 * c, 0.0, -2.0 * s],
            [0.0, 2.0, 0.0],
            [2.0 * s, 0.0, 2.0 * c],
            [1.0, 2.0, 3.0],
        ];
        let mut o = Object::new("x", Primitive::Cube.mesh(), 1.0);
        place(&mut o, &m);
        assert!((o.position - Vec3::new(10.0, 20.0, -30.0)).length() < 1e-4);
        assert!((o.scale - Vec3::splat(20.0)).length() < 1e-4, "{}", o.scale);
        assert!(close(o.skew, Mat3::IDENTITY));
        // A Bryce point on the object lands at the flipped point.
        let local = [0.5, 0.0, 0.0];
        let bryce = vybe_formats::scene::transform_point(&m, local);
        let ours = o.matrix().transform_point3(Vec3::new(0.5, 0.0, 0.0) * FLIP);
        assert!(
            (ours - point(bryce) * UNIT).length() < 1e-3,
            "{ours} vs {:?}",
            bryce
        );
        assert!(o.matrix().determinant() > 0.0, "not mirrored");
    }

    #[test]
    fn terrain_samples_land_where_bryce_puts_them() {
        // A 4 × 4 grid, all at the base except one raised sample at row 1, column 2. Bryce's
        // origin matrix scales grid units to a unit box (1/n across, 1/65535 up).
        let n = 4;
        let mut heights = vec![0u16; n * n];
        heights[n + 2] = 65535;
        let t = bryce::HeightField {
            size: n,
            heights,
            clip: [-0.0001, 1.0001],
            lattice: false,
        };
        let mut origin = bryce::IDENTITY;
        origin[0][0] = 1.0 / n as f64;
        origin[1][1] = 1.0 / 65535.0;
        origin[2][2] = 1.0 / n as f64;
        let m = bryce::compose(&origin, &bryce::IDENTITY);
        let mesh = terrain_mesh(&t);
        let mut o = Object::new("t", mesh.clone(), 1.0);
        place(&mut o, &bryce::compose(&terrain_frame(&t), &m));
        // The highest vertex, in the world.
        let top = mesh
            .positions
            .iter()
            .map(|p| o.matrix().transform_point3(*p))
            .max_by(|a, b| a.y.total_cmp(&b.y))
            .unwrap();
        // Bryce: grid (x 2 − n/2, z 1 − n/2) = (0, −1), height 32767.5, through the origin
        // matrix: (0, 0.5, −0.25). In vybe3d's frame z flips, in vybe3d units ×10.
        let want = point(transform_point(&m, [0.0, 32767.5, -1.0])) * UNIT;
        assert!((top - want).length() < 1e-3, "{top} vs {want}");
        assert!((want - Vec3::new(0.0, 5.0, 2.5)).length() < 1e-4);
        assert!(o.matrix().determinant() > 0.0, "not mirrored");
    }

    #[test]
    fn planes_with_object_space_textures_keep_their_place_and_size() {
        let mut plane = bryce_camera([0.0; 3], Vec3::Z, 1.0).body;
        plane.kind = Kind::Plane;
        plane.material = Some(7);
        plane.placement = [
            [0.4, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 0.4],
            [1.0, 20.0, 40.5],
        ];
        let placed = |mapping: u32| {
            let mut material = vybe_formats::material::Material::default();
            material.diffuse_color.textures[0] = Some(TextureRef::Procedural(8));
            let texture = vybe_formats::texture::Texture {
                mapping,
                ..Default::default()
            };
            let b = bryce::Scene {
                objects: vec![plane.clone()],
                cameras: Vec::new(),
                sky: None,
                sun: None,
                size: None,
                times: None,
                materials: vec![(7, material)],
                textures: vec![(8, texture)],
                pictures: Vec::new(),
            };
            let o = &open(&b).scene.objects[0];
            (o.position, o.scale)
        };
        let (at, size) = placed(0);
        assert_eq!(at, Vec3::new(10.0, 200.0, -405.0));
        assert!((size - Vec3::new(4.0, 1.0, 4.0)).length() < 1e-5, "{size}");
        // World-mapped planes don't care where they are, and stay put.
        assert_eq!(placed(1), (Vec3::new(0.0, 200.0, 0.0), Vec3::ONE));
    }

    #[test]
    fn slabs_become_planes_at_their_top() {
        let mut slab = bryce_camera([0.0; 3], Vec3::Z, 1.0).body;
        slab.kind = Kind::Slab;
        slab.name = "OCEAN".into();
        slab.placement = [
            [0.4, 0.0, 0.0],
            [0.0, 0.25, 0.0],
            [0.0, 0.0, 0.4],
            [0.0, 0.5, 0.0],
        ];
        let mut ground = slab.clone();
        ground.name = "Sand slab".into();
        let b = bryce::Scene {
            objects: vec![slab, ground],
            cameras: Vec::new(),
            sky: None,
            sun: None,
            size: None,
            times: None,
            materials: Vec::new(),
            textures: Vec::new(),
            pictures: Vec::new(),
        };
        let o = open(&b);
        assert!(o.skipped.is_empty());
        let planes: Vec<_> = o
            .scene
            .objects
            .iter()
            .map(|p| (p.plane_kind(), p.position.y))
            .collect();
        assert_eq!(
            planes,
            [
                (Some(PlaneKind::Water), 7.5),
                (Some(PlaneKind::Ground), 7.5)
            ]
        );
    }

    #[test]
    fn a_wider_picture_has_a_narrower_vertical_view() {
        let b = bryce_camera([0.0; 3], Vec3::Z, 1.571);
        let square = camera(&b, aspect(Some([200, 200])));
        let wide = camera(&b, aspect(Some([400, 183])));
        assert!(wide.fov_deg < square.fov_deg);
        // The width of the view stays the same.
        let across = |c: &Camera, a: f32| (c.fov_deg.to_radians() * 0.5).tan() * a;
        assert!((across(&square, 1.0) - across(&wide, 400.0 / 183.0)).abs() < 1e-5);
        assert_eq!(aspect(None), DEFAULT_ASPECT);
    }

    #[test]
    fn a_long_lens_is_kept_as_it_is() {
        // Techno City's: the default 60°, zoomed to 0.355.
        let mut b = bryce_camera([0.0; 3], Vec3::Z, std::f64::consts::FRAC_PI_3);
        b.zoom = [0.355; 2];
        let c = camera(&b, 640.0 / 192.0);
        assert!(
            c.fov_deg > Camera::MIN_FOV && c.fov_deg < 15.0,
            "{}",
            c.fov_deg
        );
    }

    #[test]
    fn a_materials_pictures_come_with_it() {
        use vybe_formats::material::TextureRef;
        use vybe_formats::picture::{Picture, PictureTexture};
        let mut cube = bryce_camera([0.0; 3], Vec3::Z, 1.0).body;
        cube.kind = Kind::Cube;
        cube.material = Some(7);
        let mut material = vybe_formats::material::Material::default();
        material.diffuse_color.textures[0] = Some(TextureRef::Picture(8));
        // A picture that didn't decode isn't in the file's list: the object still opens.
        material.bump.textures[0] = Some(TextureRef::Picture(9));
        let picture = Picture {
            texture: PictureTexture {
                name: "p".into(),
                mapping: 2,
                mirrored: false,
                scale: [1.0; 3],
                offset: [0.0; 3],
                image: 1,
            },
            image: Arc::new(vybe_formats::preview::Preview {
                width: 1,
                height: 1,
                rgb: vec![[1, 2, 3]],
                mask: vec![255],
            }),
        };
        let b = bryce::Scene {
            objects: vec![cube],
            cameras: Vec::new(),
            sky: None,
            sun: None,
            size: None,
            times: None,
            materials: vec![(7, material)],
            textures: Vec::new(),
            pictures: vec![(8, picture.clone())],
        };
        let o = open(&b);
        assert_eq!(o.scene.objects[0].material.pictures, vec![(8, picture)]);
    }

    #[test]
    fn camera_zoom_scales_the_view() {
        let mut b = bryce_camera([0.0; 3], Vec3::Z, 1.0);
        let tan = |c: &Camera| (c.fov_deg.to_radians() * 0.5).tan();
        let plain = tan(&camera(&b, DEFAULT_ASPECT));
        b.zoom = [2.0, 2.0];
        assert!((tan(&camera(&b, DEFAULT_ASPECT)) - 2.0 * plain).abs() < 1e-5);
        for bad in [0.0, -1.0, f64::NAN] {
            b.zoom = [bad, bad];
            assert!(
                (tan(&camera(&b, DEFAULT_ASPECT)) - plain).abs() < 1e-5,
                "{bad}"
            );
        }
    }

    #[test]
    fn a_banked_camera_keeps_its_roll() {
        let mut b = bryce_camera([0.0, 10.0, -20.0], Vec3::Z, 1.0);
        assert!(camera(&b, 4.0 / 3.0).roll.abs() < 1e-6);
        // Bryce's bank of −0.02: the camera's own space is turned before it is placed.
        let (s, c) = 0.02f64.sin_cos();
        b.body.origin = [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];
        let roll = camera(&b, 4.0 / 3.0).roll;
        assert!((roll + 0.02).abs() < 1e-4, "{roll}");
    }

    #[test]
    fn camera_pan_becomes_a_lens_shift() {
        let mut b = bryce_camera([0.0; 3], Vec3::Z, 1.0);
        assert_eq!(camera(&b, DEFAULT_ASPECT).shift, Vec2::ZERO);
        b.pan = [0.25, 0.1];
        let c = camera(&b, DEFAULT_ASPECT);
        assert_eq!(c.shift, Vec2::new(-0.5, 0.2));
        // What was in the middle of the picture now sits a quarter of its width to the right
        // and a tenth of its height down.
        let ahead = c.basis().0;
        assert!((c.ray(0.5, -0.2, DEFAULT_ASPECT).1 - ahead).length() < 1e-5);
    }

    #[test]
    fn lights_come_across_tinted_by_their_material() {
        let mut light = bryce_camera([0.0; 3], Vec3::Z, 1.0).body;
        light.name = "Spotlight 1".into();
        light.kind = Kind::Light("C3dConeLight".into());
        light.placement[3] = [1.0, 4.0, 2.0];
        light.material = Some(7);
        light.light = Some(bryce::LightBlock {
            color: vybe_formats::Rgb([1.0, 1.0, 0.5]),
            intensity: 20.0,
            cone_falloff: Some(1.5),
        });
        let mut square = light.clone();
        square.name = "Square Light".into();
        square.kind = Kind::Light("C3dCubeLight".into());
        let mut material = vybe_formats::material::Material::default();
        material.diffuse_color.color = vybe_formats::Rgb([0.5, 1.0, 1.0]);
        let b = bryce::Scene {
            objects: vec![light, square],
            cameras: Vec::new(),
            sky: None,
            sun: None,
            size: None,
            times: None,
            materials: vec![(7, material)],
            textures: Vec::new(),
            pictures: Vec::new(),
        };
        let o = open(&b);
        assert_eq!(o.scene.lights.len(), 1);
        let l = &o.scene.lights[0];
        assert_eq!(l.kind, LightKind::Spot { falloff: 1.5 });
        assert_eq!((l.dimming, l.casts_shadows), (Dimming::Linear, true));
        assert_eq!((l.color, l.intensity), ([0.5, 1.0, 0.5], 20.0));
        assert!((l.position() - Vec3::new(10.0, 40.0, -20.0)).length() < 1e-4);
        assert_eq!(o.skipped.len(), 1, "the square light");
    }

    #[test]
    fn a_lights_flags_say_how_it_dims() {
        use vybe_formats::sky::{LIGHT_NO_DIMMING, LIGHT_ON, LIGHT_SQUARED_DIMMING};
        assert_eq!(dimming(LIGHT_ON), Dimming::Linear);
        assert_eq!(dimming(LIGHT_ON | LIGHT_SQUARED_DIMMING), Dimming::Squared);
        assert_eq!(
            dimming(LIGHT_SQUARED_DIMMING | LIGHT_NO_DIMMING),
            Dimming::None
        );
    }

    #[test]
    fn planes_are_named_or_placed() {
        assert_eq!(plane_kind("Water Plane 1", 1.0), PlaneKind::Water);
        assert_eq!(plane_kind("OCEAN", 0.0), PlaneKind::Water);
        assert_eq!(plane_kind("Cloud plane", 1.0), PlaneKind::Cloud);
        assert_eq!(plane_kind("Plane 1", 0.0), PlaneKind::Ground);
        assert_eq!(plane_kind("Plane 2", 20.0), PlaneKind::Cloud);
    }

    fn bryce_camera(eye: [f64; 3], forward: Vec3, fov: f64) -> bryce::Camera {
        // A camera matrix whose z row is `forward`, placed at `eye`.
        let f = forward.normalize();
        let right = Vec3::Y.cross(f).normalize();
        let up = f.cross(right);
        let row = |v: Vec3| [v.x as f64, v.y as f64, v.z as f64];
        let body = bryce::Object {
            id: 1,
            name: "perspective".into(),
            kind: Kind::Camera,
            flags: 0,
            flags2: 0,
            material: None,
            origin: bryce::IDENTITY,
            placement: [row(right), row(up), row(f), eye],
            wire_color: 0,
            tracks: [0; 7],
            torus: None,
            terrain: None,
            mesh: None,
            light: None,
            path: None,
            children: Vec::new(),
        };
        bryce::Camera {
            body,
            fov,
            orientation: [0.0; 3],
            bank: 0.0,
            pan: [0.0; 2],
            zoom: [1.0; 2],
        }
    }

    #[test]
    fn cameras_keep_their_eye_and_direction() {
        let f = Vec3::new(-1.0, -0.2, 1.0).normalize();
        let c = camera(&bryce_camera([10.0, 3.0, -10.0], f, 1.047), DEFAULT_ASPECT);
        // In vybe3d's frame z changes sign.
        assert!(
            (c.position() - Vec3::new(100.0, 30.0, 100.0)).length() < 0.01,
            "{}",
            c.position()
        );
        assert!(((c.target - c.position()).normalize() - f * FLIP).length() < 1e-4);
        // Bryce's default 60° is 48° across, so about 37° vertically in a 4:3 picture.
        assert!((c.fov_deg - 36.9).abs() < 0.2, "{}", c.fov_deg);
    }

    #[test]
    fn files_that_arent_scenes_are_errors() {
        assert!(is_scene(std::path::Path::new("a/B.BR3")));
        assert!(!is_scene(std::path::Path::new("a/b.vybe")));
        let dir = std::env::temp_dir().join(format!("vybe-br3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("junk.br3");
        std::fs::write(&p, b"not a scene").unwrap();
        let e = read_file(&p).err().expect("junk is an error");
        assert!(e.chain().contains("junk.br3"), "{}", e.chain());
        assert!(read_file(&dir.join("missing.br3")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn geometry_references_name_a_scene_and_an_id() {
        assert_eq!(
            geometry_reference("cd/a #1/x.BR3#42"),
            Some(("cd/a #1/x.BR3", 42, None))
        );
        assert_eq!(
            geometry_reference("cd/x.obp@7#42/9"),
            Some(("cd/x.obp@7", 42, Some(9)))
        );
        for other in [
            "cd/x.br3",
            "cd/x.obj#4",
            "cd/x.br3#",
            "cd/x.br3#-1",
            "cd/x.br3#4/",
            "cd/x.br3#4/x",
            "cd/x#1.tif",
            "cd/x.obp#4",
            "cd/x.obp@#4",
            "cd/x.obj@1#4",
        ] {
            assert_eq!(geometry_reference(other), None, "{other}");
        }
    }

    #[test]
    fn only_library_scenes_link_their_terrains() {
        let mut o = Opened {
            scene: Scene::default(),
            camera: None,
            skipped: Vec::new(),
            linked: Vec::new(),
        };
        let mut t = Object::new("t", Primitive::Cube.mesh(), 1.0);
        t.source = Source::Embedded;
        o.linked.push((o.scene.add(t), (7, None)));
        o.link(&Source::Embedded);
        assert_eq!(o.scene.objects[0].source, Source::Embedded);
        o.link(&Source::Library("cd/s.br3".into()));
        assert_eq!(
            o.scene.objects[0].source,
            Source::Library("cd/s.br3#7".into())
        );
    }

    #[test]
    fn imported_meshes_are_mirrored_and_keep_facing_outwards() {
        let mut t = bryce::TriMesh {
            points: vec![[0., 0., 1.], [1., 0., 1.], [0., 1., 1.], [1., 1., 1.]],
            normals: Vec::new(),
            faces: [[0, 1, 2], [2, 1, 3]]
                .map(|points| bryce::Face {
                    points,
                    normals: [0; 3],
                    normal: [0., 0., 1.],
                })
                .to_vec(),
        };
        // Faceted: every corner its own vertex.
        let m = triangle_mesh(&t);
        assert_eq!((m.positions.len(), m.indices.len()), (6, 6));
        for tri in m.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|k| m.positions[tri[k] as usize]);
            assert_eq!(a.z, -1.0);
            assert!((b - a).cross(c - a).dot(m.normals[tri[0] as usize]) > 0.0);
            assert_eq!(m.normals[tri[0] as usize], Vec3::NEG_Z);
        }
        // Smoothed: corners with the same point and normal are one vertex.
        t.normals = vec![[0., 0., 1.]];
        assert_eq!(triangle_mesh(&t).positions.len(), 4);
    }

    #[test]
    fn an_empty_scene_opens() {
        let b = bryce::Scene {
            objects: Vec::new(),
            cameras: Vec::new(),
            sky: None,
            sun: None,
            size: None,
            times: None,
            materials: Vec::new(),
            textures: Vec::new(),
            pictures: Vec::new(),
        };
        let o = open(&b);
        assert!(o.scene.objects.is_empty() && o.camera.is_none() && o.skipped.is_empty());
    }

    fn member(kind: Kind, flags2: u32, scale: [f64; 3], at: [f64; 3]) -> bryce::Object {
        let mut o = bryce_camera([0.0; 3], Vec3::Z, 1.0).body;
        o.kind = kind;
        o.flags2 = flags2;
        o.placement = [
            [scale[0], 0.0, 0.0],
            [0.0, scale[1], 0.0],
            [0.0, 0.0, scale[2]],
            at,
        ];
        o
    }

    fn document(objects: Vec<bryce::Object>) -> bryce::Scene {
        bryce::Scene {
            objects,
            cameras: Vec::new(),
            size: None,
            times: None,
            sky: None,
            sun: None,
            materials: Vec::new(),
            textures: Vec::new(),
            pictures: Vec::new(),
        }
    }

    fn volume(o: &Object) -> f32 {
        let m = o.matrix();
        o.mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let [a, b, c] =
                    [0, 1, 2].map(|i| m.transform_point3(o.mesh.positions[t[i] as usize]));
                a.dot(b.cross(c)) / 6.0
            })
            .sum()
    }

    #[test]
    fn bryces_cube_is_half_the_size_of_its_other_primitives() {
        let cube = member(Kind::Cube, 0, [2.0; 3], [0.0; 3]);
        let ball = member(Kind::Sphere, 0, [2.0; 3], [0.0; 3]);
        let o = open(&document(vec![cube, ball]));
        let [cube, ball] = [0, 1].map(|i| o.scene.objects[i].bounds());
        assert!((cube.1.x - UNIT).abs() < 1e-3, "{}", cube.1);
        assert!((ball.1.x - 2.0 * UNIT).abs() < 0.05, "{}", ball.1);
    }

    #[test]
    fn a_hidden_object_is_kept_but_not_shown_and_its_children_are() {
        let mut parent = member(Kind::Sphere, HIDDEN, [1.0; 3], [0.0; 3]);
        parent.children = vec![member(Kind::Cube, 0, [1.0; 3], [3.0, 0.0, 0.0])];
        let o = open(&document(vec![parent]));
        let shown: Vec<bool> = o.scene.objects.iter().map(|o| o.visible).collect();
        assert_eq!(shown, [false, true]);
    }

    #[test]
    fn negative_and_intersecting_members_cut_the_positive_ones() {
        let solid = member(Kind::Cube, POSITIVE, [2.0; 3], [0.0; 3]);
        let hole = member(Kind::Cube, NEGATIVE, [1.0, 4.0, 1.0], [0.0; 3]);
        let half = member(Kind::Cube, INTERSECT, [2.0; 3], [1.0, 0.0, 0.0]);
        let neutral = member(Kind::Cube, 0, [2.0; 3], [0.0; 3]);
        let mut group = member(Kind::Group, 0, [1.0; 3], [0.0; 3]);
        let whole = 8.0 * UNIT.powi(3);

        group.children = vec![solid.clone(), hole.clone(), neutral.clone()];
        let o = open(&document(vec![group.clone()]));
        assert_eq!(o.scene.objects.len(), 2, "the cutter isn't shown");
        let cut = &o.scene.objects[0];
        assert_eq!(cut.source, Source::Embedded);
        assert!((volume(cut) - whole * 0.75).abs() < 1.0, "{}", volume(cut));
        assert!((volume(&o.scene.objects[1]) - whole).abs() < 1.0, "neutral");
        assert_eq!(o.linked.len(), 1, "a cut shape is linked to the file");

        group.children = vec![solid.clone(), half];
        let o = open(&document(vec![group.clone()]));
        assert!((volume(&o.scene.objects[0]) - whole * 0.5).abs() < 1.0);

        // A negative group takes away everything positive in it.
        let mut holes = member(Kind::Group, NEGATIVE, [1.0; 3], [0.0; 3]);
        holes.children = vec![member(Kind::Cube, POSITIVE, [1.0, 4.0, 1.0], [0.0; 3])];
        group.children = vec![solid, holes];
        let o = open(&document(vec![group.clone()]));
        assert!((volume(&o.scene.objects[0]) - whole * 0.75).abs() < 1.0);

        // With nothing positive to cut, there's nothing to show.
        group.children = vec![hole.clone()];
        assert!(open(&document(vec![group])).scene.objects.is_empty());

        // Outside a group nothing cuts: a loose negative object is only left undrawn.
        let solid = member(Kind::Cube, POSITIVE, [2.0; 3], [0.0; 3]);
        let o = open(&document(vec![solid, hole]));
        assert_eq!(o.scene.objects.len(), 1);
        assert!((volume(&o.scene.objects[0]) - whole).abs() < 1.0);
    }

    #[test]
    fn a_cut_face_wears_its_cutters_material() {
        let mut solid = member(Kind::Cube, POSITIVE, [2.0; 3], [0.0; 3]);
        let mut hole = member(Kind::Cube, NEGATIVE, [1.0, 4.0, 1.0], [0.0; 3]);
        (solid.id, solid.material) = (10, Some(1));
        (hole.id, hole.material) = (11, Some(2));
        let mut group = member(Kind::Group, 0, [1.0; 3], [0.0; 3]);
        group.children = vec![solid, hole];
        let mut b = document(vec![group]);
        let red = vybe_formats::material::Material {
            name: "red".into(),
            ..Default::default()
        };
        b.materials = vec![(1, Default::default()), (2, red)];
        let o = open(&b);
        let names: Vec<_> = (o.scene.objects.iter())
            .map(|o| o.material.material.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                vybe_formats::material::Material::default().name.as_str(),
                "red"
            ]
        );
        assert_eq!(
            o.linked.iter().map(|l| l.1).collect::<Vec<_>>(),
            [(10, None), (10, Some(11))]
        );

        // The same material on both: one object.
        b.materials[1].1 = Default::default();
        assert_eq!(open(&b).scene.objects.len(), 1);
    }

    #[test]
    fn library_model_references() {
        let p = std::path::Path::new;
        assert!(holds_objects(p("cd/Misc.OBP@12")));
        for other in ["cd/Misc.obp", "cd/Misc.obp@", "cd/Misc.obp@x", "cd/x.br3@1"] {
            assert!(!holds_objects(p(other)), "{other}");
        }
        assert!(read_model(p("/no/such.obp"), 1, &Source::Embedded).is_err());
    }

    #[test]
    fn a_sun_linked_to_the_view_is_placed_by_the_camera() {
        let mut sky = SceneSky::new(None, Default::default(), None);
        sky.sun.direction = [0.0, 0.0, 1.0];
        let camera = Camera {
            yaw: std::f32::consts::FRAC_PI_2,
            pitch: 0.0,
            ..Camera::default()
        };
        let before = sky.clone();
        unlink_sun(&mut sky, &camera);
        assert_eq!(sky, before, "not linked: left alone");
        sky.sky.set(flag::SUN_LINKED_TO_VIEW, true);
        unlink_sun(&mut sky, &camera);
        // Straight ahead of the camera.
        assert!((sky.sun_dir() - camera.basis().0).length() < 1e-5);
        assert!(!sky.sky.has(flag::SUN_LINKED_TO_VIEW));
    }

    #[test]
    fn library_scenes_refer_to_their_clouds_and_others_carry_them() {
        let texture = Texture {
            components: vec![Default::default()],
            ..Texture::default()
        };
        let mut sky = SceneSky::new(None, Default::default(), None);
        sky.sky.cloud_textures = [9, 0];
        SceneTextures::new(vec![(9, texture.clone())], Vec::new()).attach_clouds(&mut sky);
        assert_eq!(sky.clouds, [Some(texture), None]);

        let mut o = Opened {
            scene: Scene::default(),
            camera: None,
            skipped: Vec::new(),
            linked: Vec::new(),
        };
        o.scene.sky = Some(sky);
        o.link(&Source::Library("cd/s.br3".into()));
        assert_eq!(o.scene.sky.unwrap().origin.as_deref(), Some("cd/s.br3"));
    }

    #[test]
    fn linked_objects_ignore_their_parents_origin() {
        let mut parent = member(Kind::Cube, 0, [1.0; 3], [1.0, 0.0, 0.0]);
        parent.origin[3] = [0.0, 5.0, 0.0];
        parent.children = vec![member(Kind::Cube, 0, [1.0; 3], [0.0, 2.0, 0.0])];
        let mut at: Vec<_> = open(&document(vec![parent]))
            .scene
            .objects
            .iter()
            .map(|o| (o.position / 10.0).to_array())
            .collect();
        at.sort_by(|a, b| a[1].total_cmp(&b[1]));
        assert_eq!(at, [[1.0, 2.0, 0.0], [1.0, 5.0, 0.0]]);
    }

    #[test]
    fn positive_members_merge_inside_see_through_ones() {
        let shapes = |transparency: f32| {
            let mut glass = member(Kind::Sphere, POSITIVE, [2.0; 3], [0.0; 3]);
            (glass.id, glass.material) = (1, Some(9));
            let mut inner = member(Kind::Cube, POSITIVE, [0.5; 3], [0.0; 3]);
            inner.id = 2;
            let mut group = member(Kind::Group, 0, [1.0; 3], [0.0; 3]);
            group.children = vec![glass, inner];
            let mut doc = document(vec![group]);
            let mut mat = vybe_formats::material::Material::default();
            mat.transparency.value = transparency;
            doc.materials = vec![(9, mat)];
            open(&doc).scene.objects.len()
        };
        // Seen through glass the cube inside is gone; inside something solid it's left be.
        assert_eq!(shapes(1.0), 1);
        assert_eq!(shapes(0.0), 2);
    }

    #[test]
    fn a_member_partly_inside_see_through_glass_loses_that_part() {
        // A thin pane through a glass ball, its corners sticking out.
        let pane = |transparency: f32| {
            let mut glass = member(Kind::Sphere, POSITIVE, [1.0; 3], [0.0; 3]);
            (glass.id, glass.material) = (1, Some(9));
            let mut pane = member(Kind::Cube, POSITIVE, [2.0, 0.1, 2.0], [0.0; 3]);
            pane.id = 2;
            let mut group = member(Kind::Group, 0, [1.0; 3], [0.0; 3]);
            group.children = vec![glass, pane];
            let mut doc = document(vec![group]);
            let mut mat = vybe_formats::material::Material::default();
            mat.transparency.value = transparency;
            doc.materials = vec![(9, mat)];
            open(&doc).scene.objects.remove(1)
        };
        let (whole, cut) = (pane(0.0), pane(1.0));
        assert!(matches!(whole.source, Source::Primitive(_)));
        assert_eq!(cut.source, Source::Embedded);
        // Its textures still wrap it as the cube it was.
        assert_eq!(cut.primitive(), Some(Primitive::Cube));
        // Nothing of it is left at the middle, and the corners stay.
        let nearest = |o: &Object| {
            let m = o.matrix();
            o.mesh
                .positions
                .iter()
                .map(|p| m.transform_point3(*p).xz().length())
                .fold(f32::MAX, f32::min)
        };
        assert!(nearest(&cut) > 0.9 * UNIT, "{}", nearest(&cut));
        assert_eq!(cut.bounds(), whole.bounds());
    }

    #[test]
    fn a_radial_light_with_a_textured_material_has_a_gel() {
        let lit = |flags: u32| {
            let mut lamp = member(Kind::Light("C3dSphereLight".into()), 0, [1.0; 3], [0.0; 3]);
            lamp.material = Some(9);
            lamp.light = Some(bryce::LightBlock {
                color: vybe_formats::Rgb([1.0, 1.0, 1.0]),
                intensity: 2.0,
                cone_falloff: None,
            });
            let mut doc = document(vec![lamp]);
            let mut mat = vybe_formats::material::Material {
                flags,
                ..Default::default()
            };
            mat.diffuse_color.color = vybe_formats::Rgb([0.0, 1.0, 0.0]);
            mat.diffuse_color.textures[0] = Some(TextureRef::Procedural(3));
            doc.materials = vec![(9, mat)];
            doc.textures = vec![(3, Default::default())];
            open(&doc).scene.lights.remove(0)
        };
        // With its textures on, the texture colours the light, not the material's colour.
        let gelled = lit(GEL_TEXTURED);
        assert_eq!(gelled.color, [1.0; 3]);
        assert!(gelled.gel.is_some_and(|g| g.texture(3).is_some()));
        let plain = lit(0);
        assert_eq!(plain.color, [0.0, 1.0, 0.0]);
        assert!(plain.gel.is_none());
    }

    #[test]
    fn a_square_light_is_only_seen_as_part_of_a_group() {
        let light = member(
            Kind::Light(SQUARE_LIGHT.into()),
            POSITIVE,
            [2.0; 3],
            [0.0; 3],
        );
        let alone = open(&document(vec![light.clone()]));
        assert!(alone.scene.objects.is_empty() && alone.scene.lights.is_empty());
        assert!(alone.skipped.is_empty(), "{:?}", alone.skipped);
        let mut group = member(Kind::Group, 0, [1.0; 3], [0.0; 3]);
        group.children = vec![light];
        let grouped = open(&document(vec![group]));
        assert_eq!(grouped.scene.objects.len(), 1);
        assert!((grouped.scene.objects[0].bounds().1.x - UNIT).abs() < 1e-3);
    }
}
