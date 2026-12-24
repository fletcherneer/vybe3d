//! A vybe3d scene flattened for ray tracing: every visible object's triangles in world space in
//! one [`Bvh`], their materials and textures, the infinite planes (the ground among them), the
//! sun and the sky.

use std::sync::Arc;

use glam::{Mat3, Mat4, Vec3};
use vybe_core::material::ObjectMaterial;
use vybe_core::mesh::Mesh;
use vybe_core::scene::{Scene, SceneSky};
use vybe_formats::material::{Material, TextureRef};
use vybe_formats::texture::Texture;
use vybe_materials::{Env, Sample, Tables, TextureEval};

use crate::bvh::{Bvh, Triangle};
use crate::mapping::{MappingSpace, bounds, texture_point};
use crate::sky::Background;

/// Sky flag: the sky's colour also lights surfaces from above (`docs/formats/sky.md`).
const SKY_LIGHT_FLAG: u32 = 0x100;

/// The ground's colour: the viewport's ground, so the two look alike.
pub use vybe_core::plane::GROUND_COLOR;

/// Bryce's World Space mapping mode: what textures on infinite planes use, whatever theirs is
/// (a plane has no size of its own to map them over).
const WORLD_MAPPING: u32 = 1;

/// Ambient light without a sky, as the viewport has it: colour and intensity.
const DEFAULT_AMBIENT: ([f32; 3], f32) = ([0.5, 0.5, 0.55], 1.0);
/// Shadow intensity without a sky, as the viewport has it.
const DEFAULT_SHADOW_INTENSITY: f32 = 0.8;

/// One of a material's procedural textures, ready to evaluate on its object.
struct ObjectTexture {
    reference: TextureRef,
    eval: TextureEval,
    space: MappingSpace,
}

/// What shading needs to know about a visible object.
pub(crate) struct RenderObject {
    pub mesh: Arc<Mesh>,
    pub to_object: Mat4,
    pub normal_matrix: Mat3,
    pub material: Material,
    textures: Vec<ObjectTexture>,
    /// The object's own bounds (object space), for texture altitude.
    pub local_min: Vec3,
    pub local_max: Vec3,
}

/// Where a triangle came from: its object and the mesh's vertex indices.
#[derive(Clone, Copy)]
pub(crate) struct TriangleSource {
    pub object: u32,
    pub vertices: [u32; 3],
}

/// The sun and the sky's light, as the lighting routine reads them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lighting {
    /// Unit vector towards the sun.
    pub sun_dir: Vec3,
    pub sun_color: Vec3,
    pub sun_intensity: f32,
    /// The sky's ambient colour × ambient intensity.
    pub ambient: Vec3,
    /// 0 = no shadows, 1 = complete shadows.
    pub shadow_intensity: f32,
    /// The sky colour that lights surfaces from above (sky flag 0x100), if it does.
    pub sky_light: Option<Vec3>,
}

pub struct RenderScene {
    pub(crate) bvh: Bvh,
    pub(crate) sources: Vec<TriangleSource>,
    pub(crate) objects: Vec<RenderObject>,
    /// The default ground (y = 0) and its material, unless the scene has a ground plane of its
    /// own (or it was taken away).
    pub(crate) ground: Option<Material>,
    /// The scene's infinite planes: height, index into `objects`, and whether things rest on
    /// it (a ground plane; water and clouds are passed through). Hit exactly, not as triangles.
    pub(crate) planes: Vec<(f32, u32, bool)>,
    pub lighting: Lighting,
    pub background: Background,
    tables: Arc<Tables>,
}

/// Finds the procedural texture `id` an object's material refers to (in its preset's library).
pub type TextureLookup<'a> = &'a dyn Fn(&ObjectMaterial, u32) -> Option<Texture>;

impl RenderScene {
    /// The visible objects of `scene` on the ground, under its sky. `texture` finds the
    /// textures materials refer to; `tables` are Bryce's noise tables.
    pub fn new(scene: &Scene, texture: TextureLookup, tables: Arc<Tables>) -> Self {
        let mut triangles = Vec::new();
        let mut sources = Vec::new();
        let mut objects = Vec::new();
        let mut planes = Vec::new();
        for o in scene.objects.iter().filter(|o| o.visible) {
            let m = o.matrix();
            if !m.is_finite() || m.determinant().abs() < 1e-20 {
                continue;
            }
            let index = objects.len() as u32;
            let (local_min, local_max) = bounds(&o.mesh.positions);
            if o.is_infinite() {
                let solid = o.plane_kind() == Some(vybe_core::plane::PlaneKind::Ground);
                planes.push((o.position.y, index, solid));
                objects.push(RenderObject {
                    mesh: o.mesh.clone(),
                    to_object: m.inverse(),
                    normal_matrix: Mat3::IDENTITY,
                    textures: object_textures(
                        &o.material,
                        (local_min, local_max),
                        Vec3::ONE,
                        Some(WORLD_MAPPING),
                        texture,
                    ),
                    material: o.material.material.clone(),
                    local_min,
                    local_max,
                });
                continue;
            }
            let world: Vec<Vec3> = o
                .mesh
                .positions
                .iter()
                .map(|p| m.transform_point3(*p))
                .collect();
            for t in o.mesh.indices.as_chunks::<3>().0 {
                let &[a, b, c] = t;
                let (Some(pa), Some(pb), Some(pc)) = (
                    world.get(a as usize),
                    world.get(b as usize),
                    world.get(c as usize),
                ) else {
                    continue;
                };
                triangles.push(Triangle::new(*pa, *pb, *pc));
                sources.push(TriangleSource {
                    object: index,
                    vertices: [a, b, c],
                });
            }
            objects.push(RenderObject {
                mesh: o.mesh.clone(),
                to_object: m.inverse(),
                normal_matrix: Mat3::from_mat4(m.inverse().transpose()),
                textures: object_textures(
                    &o.material,
                    (local_min, local_max),
                    o.scale,
                    None,
                    texture,
                ),
                material: o.material.material.clone(),
                local_min,
                local_max,
            });
        }
        let ground = Material {
            diffuse_color: vybe_formats::material::ColorChannel {
                color: vybe_formats::Rgb(GROUND_COLOR),
                ..Default::default()
            },
            ..Default::default()
        };
        Self {
            bvh: Bvh::build(triangles),
            sources,
            objects,
            // A ground plane of the scene's own replaces the default one.
            ground: (!scene.has_ground_plane()).then_some(ground),
            planes,
            lighting: Lighting::new(scene.sky.as_ref()),
            background: scene.sky.as_ref().map(Background::new).unwrap_or_default(),
            tables,
        }
    }

    /// Removes the ground plane.
    pub fn without_ground(self) -> Self {
        self.with_ground(None)
    }

    /// Replaces the ground plane's material (`None`: no ground).
    pub fn with_ground(mut self, ground: Option<Material>) -> Self {
        self.ground = ground;
        self
    }

    /// Every texture `object`'s material uses, evaluated at world point `p` with normal `n`.
    pub(crate) fn sample_textures(
        &self,
        object: &RenderObject,
        p: Vec3,
        n: Vec3,
    ) -> Vec<(TextureRef, Sample)> {
        if object.textures.is_empty() {
            return Vec::new();
        }
        let local = object.to_object.transform_point3(p);
        let span = (object.local_max - object.local_min).max(Vec3::splat(1e-6));
        let env = Env {
            altitude: f64::from(((local.y - object.local_min.y) / span.y).clamp(0.0, 1.0)),
            slope: f64::from((1.0 - n.y.abs()).clamp(0.0, 1.0)),
            orientation: f64::from(n.z.atan2(n.x) / std::f32::consts::TAU + 0.5),
        };
        object
            .textures
            .iter()
            .map(|t| {
                let q = texture_point(local, &t.space, t.eval.texture().scale);
                (t.reference, t.eval.sample(&self.tables, q, &env))
            })
            .collect()
    }
}

/// The procedural textures `m` refers to that can be found, each once. `mapping` overrides
/// the textures' own mapping modes.
fn object_textures(
    m: &ObjectMaterial,
    bounds: (Vec3, Vec3),
    scale: Vec3,
    mapping: Option<u32>,
    lookup: TextureLookup,
) -> Vec<ObjectTexture> {
    let mut out: Vec<ObjectTexture> = Vec::new();
    for r in m.material.textures() {
        let TextureRef::Procedural(id) = r else {
            continue;
        };
        if out.iter().any(|t| t.reference == r) {
            continue;
        }
        if let Some(t) = lookup(m, id) {
            out.push(ObjectTexture {
                reference: r,
                space: MappingSpace::new(mapping.unwrap_or(t.mapping), bounds, scale),
                eval: TextureEval::new(&t),
            });
        }
    }
    out
}

impl Lighting {
    pub fn new(sky: Option<&SceneSky>) -> Self {
        let Some(sky) = sky else {
            let s = SceneSky::new(None, Default::default(), None);
            let (c, i) = DEFAULT_AMBIENT;
            return Self {
                sun_dir: s.sun_dir(),
                sun_color: Vec3::from_array(s.sun.light_color.0),
                sun_intensity: s.sun.intensity as f32,
                ambient: Vec3::from_array(c) * i,
                shadow_intensity: DEFAULT_SHADOW_INTENSITY,
                sky_light: None,
            };
        };
        let s = &sky.sky;
        let sun_dir = sky.sun_dir();
        Self {
            sun_dir,
            sun_color: Vec3::from_array(sky.sun.light_color.0),
            sun_intensity: sky.sun.intensity as f32,
            ambient: Vec3::from_array(s.ambient_color.0) * s.ambient_intensity as f32,
            shadow_intensity: (s.shadow_intensity as f32).clamp(0.0, 1.0),
            sky_light: (s.flags & SKY_LIGHT_FLAG != 0)
                .then(|| Vec3::from_array(crate::sky::palette(s, sun_dir.y).0.0)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_core::mesh::Primitive;
    use vybe_core::scene::Object;

    fn no_textures(_: &ObjectMaterial, _: u32) -> Option<Texture> {
        None
    }

    #[test]
    fn visible_objects_become_triangles() {
        let mut scene = Scene::default();
        let mut hidden = Object::new("b", Primitive::Cube.mesh(), 10.0);
        hidden.visible = false;
        scene.add(Object::new("a", Primitive::Cube.mesh(), 10.0));
        scene.add(hidden);
        let r = RenderScene::new(&scene, &no_textures, Arc::new(Tables::fallback()));
        assert_eq!(r.objects.len(), 1);
        assert_eq!(r.sources.len(), Primitive::Cube.mesh().indices.len() / 3);
        assert!(r.ground.is_some());
        assert!(r.without_ground().ground.is_none());
    }

    #[test]
    fn a_flattened_object_is_skipped() {
        let mut scene = Scene::default();
        let mut o = Object::new("a", Primitive::Cube.mesh(), 10.0);
        o.scale = Vec3::new(1.0, 0.0, 1.0);
        scene.add(o);
        let r = RenderScene::new(&scene, &no_textures, Arc::new(Tables::fallback()));
        assert!(r.objects.is_empty());
        assert!(r.bvh.is_empty());
    }

    #[test]
    fn lighting_comes_from_the_sky() {
        let mut sky = SceneSky::new(None, Default::default(), None);
        sky.sky.ambient_color = vybe_formats::Rgb([1.0, 0.5, 0.0]);
        sky.sky.ambient_intensity = 0.5;
        sky.sky.shadow_intensity = 2.0;
        let l = Lighting::new(Some(&sky));
        assert_eq!(l.ambient, Vec3::new(0.5, 0.25, 0.0));
        assert_eq!(l.shadow_intensity, 1.0, "clamped");
        assert!(l.sky_light.is_none());
        sky.sky.flags |= SKY_LIGHT_FLAG;
        assert!(Lighting::new(Some(&sky)).sky_light.is_some());
        // Without a sky, the viewport's defaults.
        let d = Lighting::new(None);
        assert_eq!(d.shadow_intensity, DEFAULT_SHADOW_INTENSITY);
    }
}
