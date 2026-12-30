//! A vybe3d scene flattened for ray tracing: every visible object's triangles in world space in
//! one [`Bvh`], their materials and textures, the infinite planes (the ground among them), the
//! sun and the sky.

use crate::surface::{Surface, Textures};
use std::sync::Arc;

use glam::{Affine3A, Mat3, Mat4, Quat, Vec3};
use vybe_core::material::ObjectMaterial;
use vybe_core::mesh::Mesh;
use vybe_core::mesh::Primitive;
use vybe_core::scene::Source;
use vybe_core::scene::{BRYCE_UNIT, Dimming, Light, LightKind, Scene, SceneSky};
use vybe_formats::material::{Material, Source as ChannelSource, TextureRef};
use vybe_formats::picture::Picture;
use vybe_formats::preview::Preview;
use vybe_formats::sky::{Sky, SkyMode};
use vybe_formats::texture::Texture;
use vybe_materials::{Env, Sample, Tables, TextureEval, noise};

use crate::bvh::{Bvh, Shape, Sphere, Triangle};
use crate::mapping::{
    MappingSpace, PictureFrame, bounds, is_world_mapping, mode as mapping, mode, normal_point,
    place, texture_point,
};
use crate::sky::Background;
use crate::surface::{FLAG_BUMP_FADE, bump_fade};

/// Sky flag: the sky's colour also lights surfaces from above (`docs/formats/sky.md`).
const SKY_LIGHT_FLAG: u32 = 0x100;
/// The weight of the sky's and light's colours beside the dome colour in the sky light.
const SKY_LIGHT_MIX: f32 = 0.2;

/// The ground's colour: the viewport's ground, so the two look alike.
pub use vybe_core::plane::GROUND_COLOR;

/// Half the width, in an infinite plane's own units, that its Object Space textures are laid
/// over: Bryce reads them at (point − plane) / 20 Bryce units at scale 1.
const PLANE_HALF_WIDTH: f32 = 10.0;

/// Ambient light without a sky, as the viewport has it: colour and intensity.
const DEFAULT_AMBIENT: ([f32; 3], f32) = ([0.5, 0.5, 0.55], 1.0);
/// Shadow intensity without a sky, as the viewport has it.
const DEFAULT_SHADOW_INTENSITY: f32 = 0.8;

/// One of a material's procedural textures, ready to evaluate on its object.
struct ObjectTexture {
    reference: TextureRef,
    eval: TextureEval,
    space: MappingSpace,
    mapping: u32,
    /// The object's bounds, which the random mapping measures its points against.
    bounds: (Vec3, Vec3),
    /// Laid out in the world, so the object moves through the pattern.
    world: bool,
}

impl ObjectTexture {
    fn new(reference: TextureRef, texture: &Texture, mapping: u32, bounds: (Vec3, Vec3)) -> Self {
        Self {
            reference,
            space: MappingSpace::new(mapping, bounds),
            mapping,
            bounds,
            eval: TextureEval::new(texture),
            world: is_world_mapping(mapping),
        }
    }

    /// The texture-space point for a surface point, given in object and in world space, with
    /// its object-space normal.
    fn point(&self, tables: &Tables, local: Vec3, world: Vec3, normal: Vec3) -> [f64; 3] {
        let texture = self.eval.texture();
        let place = |m: Vec3| place(self.mapping, texture, m);
        match self.mapping {
            mapping::NORMAL => place(normal_point(normal)),
            mapping::RANDOM => place(random_point(tables, self.bounds, local)),
            _ => {
                let p = if self.world { world } else { local };
                texture_point(p, &self.space, texture)
            }
        }
    }
}

/// How finely the random mapping's noise is read across an object.
const RANDOM_FREQUENCY: f64 = 10.0;

/// Where mapping mode [`mapping::RANDOM`] puts an object-space point: two readings of Fractal
/// noise at the point, the second with its axes traded (after @0x55f440).
fn random_point(tables: &Tables, (min, max): (Vec3, Vec3), local: Vec3) -> Vec3 {
    let half = ((max - min) * 0.5).max(Vec3::splat(1e-6));
    let p = (local - (min + max) * 0.5) / half * Vec3::new(1.0, 1.0, -1.0);
    let [x, y, z] = p.to_array().map(|v| f64::from(v) * RANDOM_FREQUENCY);
    let read = |q: [f64; 3]| noise::kernel(FRACTAL).map_or(0.0, |k| k(tables, q, DIMS_3D) as f32);
    Vec3::new(read([x, y, z]), read([y, x, -z]), 1.0)
}

/// Bryce's Fractal noise, and its setting for noise in all three axes.
const FRACTAL: u8 = 9;
const DIMS_3D: u8 = 2;

/// What shading needs to know about a visible object.
pub(crate) struct RenderObject {
    pub mesh: Arc<Mesh>,
    pub to_object: Mat4,
    pub normal_matrix: Mat3,
    pub material: Material,
    textures: Vec<ObjectTexture>,
    pictures: Vec<(TextureRef, Picture)>,
    /// The basic shape it is, for wrapping pictures around it.
    pub shape: Option<Primitive>,
    /// The object's scale, for world mappings of pictures.
    scale: Vec3,
    /// An infinite plane, which tiles pictures.
    pub(crate) plane: bool,
    /// A visible lamp's ball, which mustn't shade its own light.
    pub(crate) lamp: bool,
    /// Opens the ground where it is (`Object::cuts_ground`).
    pub(crate) cuts_ground: bool,
    /// The object's own bounds (object space), for texture altitude.
    pub local_min: Vec3,
    pub local_max: Vec3,
}

/// Where a shape of the hierarchy came from: its object and, for a triangle, the mesh's vertex
/// indices (`None` is the object's exact sphere).
#[derive(Clone, Copy)]
pub(crate) struct TriangleSource {
    pub object: u32,
    pub vertices: Option<[u32; 3]>,
}

/// The sun and the sky's light, as the lighting routine reads them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lighting {
    /// Unit vector towards the sun, or at night towards the moon
    /// ([`SceneSky::key_light`]); likewise its colour and intensity.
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
    /// The solids of the objects that cut the ground, each on its own for inside tests.
    holes: Vec<Bvh>,
    /// The height of the ground they cut.
    pub(crate) ground_level: f32,
    pub lighting: Lighting,
    /// Lights besides the sun.
    pub(crate) lights: Vec<RenderLight>,
    /// The balls the lights' gels are read on ([`RenderLight::gel`]); rays never meet them.
    gels: Vec<RenderObject>,
    pub background: Background,
    tables: Arc<Tables>,
}

/// A point or spotlight, ready to light points.
#[derive(Debug, Clone)]
pub(crate) struct RenderLight {
    dimming: Dimming,
    pub(crate) casts_shadows: bool,
    position: Vec3,
    color: Vec3,
    intensity: f32,
    /// A spotlight: world to the light's own space, and its falloff towards the edge.
    spot: Option<(Mat4, f32)>,
    /// Which of the scene's gels colours it.
    gel: Option<usize>,
}

/// A spotlight's cone in its own space: apex at y = 1, base of radius 1 at y = −1, so its edge
/// is at atan(1/2) from the axis. Bryce compares the cosine against this (@0x539bc0).
const SPOT_EDGE_COS: f32 = 0.894_427_2;

impl RenderLight {
    fn new(l: &Light) -> Self {
        Self {
            position: l.position(),
            color: Vec3::from_array(l.color),
            intensity: l.intensity,
            dimming: l.dimming,
            casts_shadows: l.casts_shadows,
            spot: match l.kind {
                LightKind::Point => None,
                LightKind::Spot { falloff } => Some((l.matrix.inverse(), falloff)),
            },
            gel: None,
        }
    }

    /// The light reaching world point `p`: unit vector towards the light, colour, intensity
    /// after the spotlight's cone and distance falloff ([`Dimming`], @0x5e2680),
    /// and the distance. `None` where it doesn't shine.
    pub(crate) fn at(&self, p: Vec3) -> Option<(Vec3, Vec3, f32, f32)> {
        self.shine(p)
    }

    fn shine(&self, p: Vec3) -> Option<(Vec3, Vec3, f32, f32)> {
        let mut intensity = self.intensity;
        if let Some((to_local, falloff)) = self.spot {
            let q = to_local.transform_point3(p);
            if q.y > 1.0 {
                return None;
            }
            let cos = -(q - Vec3::Y).normalize_or_zero().y;
            if cos < SPOT_EDGE_COS {
                return None;
            }
            let t = (cos - SPOT_EDGE_COS) / (1.0 - SPOT_EDGE_COS);
            if falloff != 0.0 {
                intensity *= if falloff == 1.0 { t } else { t.powf(falloff) };
            }
        }
        let to = self.position - p;
        let distance = to.length();
        if distance <= 0.0 || intensity == 0.0 {
            return None;
        }
        let left = self.dimming.at(distance / BRYCE_UNIT);
        Some((to / distance, self.color, intensity * left, distance))
    }
}

/// The ball a light's gel is read on: a unit sphere in the light's own space wearing its
/// material. `None` for a light without one.
fn gel_ball(l: &Light, lookup: TextureLookup) -> Option<RenderObject> {
    let gel = l.gel.as_ref()?;
    if !l.matrix.is_finite() || l.matrix.determinant().abs() < 1e-20 {
        return None;
    }
    let (lo, hi) = (Vec3::NEG_ONE, Vec3::ONE);
    let scale = l.matrix.to_scale_rotation_translation().0;
    let textures = object_textures(
        gel,
        (lo, hi),
        false,
        (Some(Primitive::Sphere), scale),
        lookup,
    );
    Some(RenderObject {
        mesh: Primitive::Sphere.mesh(),
        to_object: l.matrix.inverse(),
        normal_matrix: Mat3::from_mat4(l.matrix.inverse().transpose()),
        textures,
        pictures: object_pictures(gel),
        plane: false,
        lamp: false,
        cuts_ground: false,
        shape: Some(Primitive::Sphere),
        scale,
        material: gel.material.clone(),
        local_min: lo,
        local_max: hi,
    })
}

/// Finds the procedural texture `id` an object's material refers to (in its preset's library).
pub type TextureLookup<'a> = &'a dyn Fn(&ObjectMaterial, u32) -> Option<Texture>;

/// What a texture's filters and colour maps are told about a surface with world normal `n`
/// (@0x5b10c0): how steep it is, and how far it faces along x. The altitude comes from each
/// texture's own mapped point.
fn surface_env(n: Vec3) -> Env {
    Env {
        altitude: 0.0,
        slope: f64::from((1.0 - n.y.abs()).clamp(0.0, 1.0)),
        orientation: f64::from((2.0 * n.x).clamp(0.0, 1.0)),
        normal: [n.x, n.y, -n.z].map(f64::from),
    }
}

/// Where an inside test gives up counting.
const MAX_CROSSINGS: u32 = 64;
/// How far under the ground it's tested for being open.
pub(crate) const HOLE_DEPTH: f32 = 1e-3;

impl RenderScene {
    /// The visible objects of `scene` on the ground, under its sky. `texture` finds the
    /// textures materials refer to; `tables` are Bryce's noise tables.
    pub fn new(scene: &Scene, texture: TextureLookup, tables: Arc<Tables>) -> Self {
        let mut triangles = Vec::new();
        let mut sources = Vec::new();
        let mut objects = Vec::new();
        let mut planes = Vec::new();
        let mut holes = Vec::new();
        // Visible lamps are seen as balls of their own.
        let lamps: Vec<_> = scene.lights.iter().filter_map(|l| l.shape()).collect();
        let shown = scene.objects.iter().filter(|o| o.visible);
        for (o, lamp) in shown
            .map(|o| (o, false))
            .chain(lamps.iter().map(|o| (o, true)))
        {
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
                    // The ray only meets its height; its textures may follow its place
                    // and size too.
                    to_object: Mat4::from_scale_rotation_translation(
                        o.scale,
                        Quat::IDENTITY,
                        o.position,
                    )
                    .inverse(),
                    normal_matrix: Mat3::IDENTITY,
                    textures: object_textures(
                        &o.material,
                        (local_min, local_max),
                        true,
                        (Some(Primitive::Square), Vec3::ONE),
                        texture,
                    ),
                    pictures: object_pictures(&o.material),
                    plane: true,
                    lamp,
                    cuts_ground: false,
                    shape: Some(Primitive::Square),
                    scale: Vec3::ONE,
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
            let mut hole: Vec<Shape> = Vec::new();
            // Spheres are exact, not their mesh's facets (a cut one stops being a sphere).
            let ball = matches!(o.source, Source::Primitive(Primitive::Sphere))
                .then(|| Shape::Sphere(Sphere::new(Affine3A::from_mat4(m))));
            if let Some(ball) = ball {
                if o.cuts_ground {
                    hole.push(ball);
                }
                triangles.push(ball);
                sources.push(TriangleSource {
                    object: index,
                    vertices: None,
                });
            }
            let facets = match ball {
                Some(_) => &[][..],
                None => o.mesh.indices.as_chunks::<3>().0,
            };
            for t in facets {
                let &[a, b, c] = t;
                let (Some(pa), Some(pb), Some(pc)) = (
                    world.get(a as usize),
                    world.get(b as usize),
                    world.get(c as usize),
                ) else {
                    continue;
                };
                if o.cuts_ground {
                    hole.push(Triangle::new(*pa, *pb, *pc).into());
                }
                triangles.push(Triangle::new(*pa, *pb, *pc).into());
                sources.push(TriangleSource {
                    object: index,
                    vertices: Some([a, b, c]),
                });
            }
            if !hole.is_empty() {
                holes.push(Bvh::build(hole));
            }
            objects.push(RenderObject {
                mesh: o.mesh.clone(),
                to_object: m.inverse(),
                normal_matrix: Mat3::from_mat4(m.inverse().transpose()),
                textures: object_textures(
                    &o.material,
                    (local_min, local_max),
                    false,
                    (o.primitive(), o.scale),
                    texture,
                ),
                pictures: object_pictures(&o.material),
                plane: false,
                lamp,
                cuts_ground: o.cuts_ground,
                shape: o.primitive(),
                scale: o.scale,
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
        let mut gels = Vec::new();
        let lights = scene
            .lights
            .iter()
            .filter(|l| l.visible)
            .map(|l| {
                let mut lit = RenderLight::new(l);
                if let Some(gel) = gel_ball(l, texture) {
                    lit.gel = Some(gels.len());
                    gels.push(gel);
                }
                lit
            })
            .collect();
        Self {
            bvh: Bvh::build(triangles),
            sources,
            objects,
            // A ground plane of the scene's own replaces the default one.
            ground: scene.shows_default_ground().then_some(ground),
            ground_level: planes
                .iter()
                .find(|(_, _, solid)| *solid)
                .map_or(0.0, |p| p.0),
            planes,
            holes,
            lighting: Lighting::new(scene.sky.as_ref()),
            lights,
            gels,
            background: scene
                .sky
                .as_ref()
                .map(|s| Background::new(s).with_clouds(s, &tables))
                .unwrap_or_default(),
            tables,
        }
    }

    /// Bryce's picture of the moon, from the user's library; without it the moon is a plain
    /// disc.
    pub fn with_moon(mut self, picture: Option<Arc<Preview>>) -> Self {
        if let Some(moon) = self.background.moon.as_mut() {
            moon.picture = picture;
        }
        self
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

    /// Whether the ground is open at `p`, a point on it: inside an object that cuts it.
    pub(crate) fn cut_open(&self, p: Vec3) -> bool {
        // Looking down from just under the surface: a closed solid around the point is crossed
        // once, and so is a terrain hanging below it, while its flat edges (level with the
        // ground, where it's no thickness) are above and don't count.
        let p = p - Vec3::Y * HOLE_DEPTH;
        self.holes.iter().any(|solid| {
            let (mut from, mut crossings) = (p, 0);
            while let Some(hit) = solid.intersect(from, -Vec3::Y, f32::MAX) {
                crossings += 1;
                from.y -= hit.t + HOLE_DEPTH;
                if crossings > MAX_CROSSINGS {
                    break;
                }
            }
            crossings % 2 == 1
        })
    }

    /// [`RenderLight::at`], coloured by the light's gel: the diffuse colour of its material
    /// where the ball around the light faces `p` (@0x59cf60).
    pub(crate) fn lamp(&self, light: &RenderLight, p: Vec3) -> Option<(Vec3, Vec3, f32, f32)> {
        let (dir, mut color, intensity, distance) = light.at(p)?;
        if let Some(ball) = light.gel.and_then(|i| self.gels.get(i)) {
            let from = ball.to_object.transform_point3(p).normalize_or(Vec3::Y);
            let on_ball = ball.to_object.inverse().transform_point3(from);
            let samples = self.sample_textures(ball, on_ball, -dir);
            let lookup = |r: TextureRef| -> Option<Sample> {
                samples.iter().find(|(t, _)| *t == r).map(|(_, s)| *s)
            };
            let (surface, _) = Surface::textured(
                &ball.material,
                &Textures {
                    sample: &lookup,
                    height: ball.height_at(from),
                },
            );
            color *= surface.diffuse;
        }
        Some((dir, color, intensity, distance))
    }

    /// Every texture `object`'s material uses, evaluated at world point `p` with normal `n`.
    /// A texture's altitude is the y of its own mapped point.
    pub(crate) fn sample_textures(
        &self,
        object: &RenderObject,
        p: Vec3,
        n: Vec3,
    ) -> Vec<(TextureRef, Sample)> {
        if object.textures.is_empty() && object.pictures.is_empty() {
            return Vec::new();
        }
        let local = object.to_object.transform_point3(p);
        let env = surface_env(n);
        let pictures = object.pictures.iter().map(|(reference, picture)| {
            let mut sample = picture_sample(picture, object, local, p);
            sample.gradient = keep_in_world(object.normal_matrix, sample.gradient);
            (*reference, sample)
        });
        object
            .textures
            .iter()
            .map(|t| {
                // The normal in the object's own space.
                let own = object.normal_matrix.inverse() * n;
                let at = t.point(&self.tables, local, p, own);
                let env = Env {
                    altitude: at[1],
                    ..env
                };
                let mut sample = t.eval.sample(&self.tables, at, &env);
                let turned = t.space.tangents(local, own);
                if let Some(tangents) = turned {
                    // The slope along u and along v; along the third axis there's nowhere to go.
                    let model = object.to_object.inverse();
                    let [u, v] = tangents.map(|d| {
                        let d = t.eval.texture().unturn(d.to_array().map(f64::from));
                        model
                            .transform_vector3(Vec3::from_array(d.map(|c| c as f32)))
                            .normalize_or_zero()
                    });
                    let g = sample.gradient.map(|c| c as f32);
                    sample.gradient = (u * g[0] + v * g[1]).to_array().map(f64::from);
                } else if t.mapping == mapping::RANDOM {
                    // The slope lies flat in the world, along Bryce's x and z, whatever
                    // the texture's turn (@0x55f440).
                    let [x, y, _] = sample.gradient;
                    sample.gradient = [x, 0.0, -y];
                } else {
                    sample.gradient = t.eval.texture().unturn(sample.gradient);
                    t.space.orient(&mut sample.gradient);
                }
                // Bryce adds the slope straight to the normal in the world, in every mapping
                // mode (@0x561540): undo what shading does to an object-space one, or large
                // objects would have next to no bump.
                sample.gradient = keep_in_world(object.normal_matrix, sample.gradient);
                (t.reference, sample)
            })
            .chain(pictures)
            .collect()
    }
}

impl RenderObject {
    /// The share of its bump the material keeps `distance` Bryce units along a ray.
    pub(crate) fn bump_left(&self, distance: f32) -> f32 {
        if self.material.flags & FLAG_BUMP_FADE == 0 {
            return 1.0;
        }
        let bump = &self.material.bump;
        let column = match bump.source {
            ChannelSource::Column(n) => bump.textures.get(n as usize).copied().flatten(),
            _ => bump.textures.iter().copied().flatten().next(),
        };
        match column {
            Some(r @ TextureRef::Procedural(_)) => self
                .textures
                .iter()
                .find(|t| t.reference == r)
                .map_or(1.0, |t| {
                    bump_fade(t.eval.texture().scale[0], distance, false)
                }),
            Some(r @ TextureRef::Picture(_)) => self
                .pictures
                .iter()
                .find(|(p, _)| *p == r)
                .map_or(1.0, |(_, p)| bump_fade(p.texture.scale[0], distance, true)),
            _ => 1.0,
        }
    }

    /// How far up the object the object-space point `p` is, 0 at the bottom to 1 at the top.
    /// Something flat (an infinite plane) has no height: it's all at 0, where dividing by
    /// next to nothing would turn rounding noise into a random altitude.
    pub(crate) fn height_at(&self, p: Vec3) -> f32 {
        let span = self.local_max.y - self.local_min.y;
        if span <= 1e-6 {
            return 0.0;
        }
        ((p.y - self.local_min.y) / span).clamp(0.0, 1.0)
    }
}

/// What a picture texture gives at object-space point `p`. Its alpha is the value channel.
fn picture_sample(picture: &Picture, object: &RenderObject, local: Vec3, world: Vec3) -> Sample {
    let t = &picture.texture;
    let frame = PictureFrame::new(
        t.mapping,
        t.scale,
        t.offset,
        object.shape,
        (object.local_min, object.local_max),
        object.scale,
        object.plane,
    )
    .mirrored(t.mirrored);
    let (u, v) = frame.uv(local, world);
    let [r, g, b, a] = picture.sample(u, v);
    let [x, y] = picture.slope(u, v);
    // Object and World Space add the slope as it is; the other modes along the directions the
    // picture runs on the surface (@0x5c77f0).
    let gradient = if t.mapping <= 1 {
        [x, y, 0.0]
    } else {
        let model = object.to_object.inverse();
        let [across, up] = frame.tangents(local, world).map(|d| {
            if frame.world {
                d
            } else {
                model.transform_vector3(d).normalize_or_zero()
            }
        });
        (across * x as f32 + up * y as f32)
            .to_array()
            .map(f64::from)
    };
    Sample {
        color: [r, g, b].map(|c| (c * 255.0).round() as u8),
        value: a,
        gradient,
    }
}

/// The picture textures `m` refers to that came with it, each once.
fn object_pictures(m: &ObjectMaterial) -> Vec<(TextureRef, Picture)> {
    let mut out: Vec<(TextureRef, Picture)> = Vec::new();
    for r in m.material.textures() {
        let TextureRef::Picture(id) = r else {
            continue;
        };
        if let Some(p) = m.picture(id)
            && !out.iter().any(|(seen, _)| *seen == r)
        {
            out.push((r, p.clone()));
        }
    }
    out
}

/// The procedural textures `m` refers to that can be found, each once. `mapping` overrides
/// the textures' own mapping modes.
/// The object-space gradient that `normal_matrix` turns into the world-space `gradient`,
/// which is left as it is if the matrix can't be undone.
fn keep_in_world(normal_matrix: Mat3, gradient: [f64; 3]) -> [f64; 3] {
    let inverse = normal_matrix.inverse();
    if !inverse.is_finite() {
        return gradient;
    }
    let g = inverse * Vec3::from_array(gradient.map(|v| v as f32));
    g.to_array().map(f64::from)
}

fn object_textures(
    m: &ObjectMaterial,
    bounds: (Vec3, Vec3),
    plane: bool,
    (shape, scale): (Option<Primitive>, Vec3),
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
            // A plane has no size of its own: only Object Space follows it, at a fixed width;
            // the other modes are laid out in the world.
            let (mapping, bounds) = match t.mapping {
                m if !plane => (m, bounds),
                mode::OBJECT => {
                    let half = Vec3::new(PLANE_HALF_WIDTH, 0.0, PLANE_HALF_WIDTH);
                    (mode::OBJECT, (-half, half))
                }
                _ => (mode::WORLD, bounds),
            };
            let t = m.material.as_read(r, &t);
            let mut texture = ObjectTexture::new(r, &t, mapping, bounds);
            texture.space = texture.space.on(shape, scale);
            out.push(texture);
        }
    }
    out
}

impl Lighting {
    pub fn new(sky: Option<&SceneSky>) -> Self {
        let Some(sky) = sky else {
            let s = SceneSky::new(None, Default::default(), None);
            let (c, i) = DEFAULT_AMBIENT;
            let key = s.key_light();
            return Self {
                sun_dir: key.dir,
                sun_color: key.color,
                sun_intensity: key.intensity,
                ambient: Vec3::from_array(c) * i,
                shadow_intensity: DEFAULT_SHADOW_INTENSITY,
                sky_light: None,
            };
        };
        let s = &sky.sky;
        let key = sky.key_light();
        Self {
            sun_dir: key.dir,
            sun_color: key.color,
            sun_intensity: key.intensity,
            ambient: Vec3::from_array(s.ambient_color.0) * s.ambient_intensity as f32,
            shadow_intensity: (s.shadow_intensity as f32).clamp(0.0, 1.0),
            sky_light: (s.flags & SKY_LIGHT_FLAG != 0).then(|| sky_light(sky)),
        }
    }
}

/// The colour a sky with [`SKY_LIGHT_FLAG`] lights surfaces with from above (@0x58ef90): mostly
/// its Sky Dome colour. Skies that work out their own colours add some of those, and of the
/// light's; Custom skies don't.
fn sky_light(sky: &SceneSky) -> Vec3 {
    let s = &sky.sky;
    let dome = Vec3::from_array(s.dome_color.0);
    if s.mode() == SkyMode::Custom {
        return dome;
    }
    let own = Vec3::from_array(Sky::sun_sky_color(f64::from(sky.sun_dir().y)).0);
    // Bryce adjusts the halo and cloud colours for the sun's height first; at this weight
    // the stored ones are close enough.
    let halo = Vec3::from_array(sky.sun.halo_color.0);
    let cloud = Vec3::from_array(s.cumulus_color.0);
    let mixed = 2.0 * own + halo + cloud + sky.key_light().color;
    (mixed * SKY_LIGHT_MIX + dome) * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_core::mesh::Primitive;
    use vybe_core::scene::Object;

    #[test]
    fn orientation_is_how_far_a_surface_faces_along_x() {
        let at = |x: f32, y: f32, z: f32| surface_env(Vec3::new(x, y, z));
        assert_eq!(at(1.0, 0.0, 0.0).orientation, 1.0);
        assert_eq!(at(-1.0, 0.0, 0.0).orientation, 0.0);
        assert_eq!(at(0.25, 0.0, 0.9).orientation, 0.5);
        // Its z plays no part, and the slope only takes y.
        assert_eq!(at(0.25, 0.0, -0.9).orientation, 0.5);
        assert_eq!(at(0.0, -1.0, 0.0).slope, 0.0);
    }

    fn no_textures(_: &ObjectMaterial, _: u32) -> Option<Texture> {
        None
    }

    #[test]
    fn random_and_normal_mappings_ignore_the_world() {
        let tables = Tables::fallback();
        let texture = Texture {
            scale: [1.0; 3],
            ..Default::default()
        };
        let bounds = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let at = Vec3::new(5.0, 6.0, 7.0);
        let p = Vec3::new(0.3, -0.4, 0.55);
        for mapping in [mapping::RANDOM, mapping::NORMAL] {
            let t = ObjectTexture::new(TextureRef::Procedural(1), &texture, mapping, bounds);
            let here = t.point(&tables, p, at, Vec3::X);
            assert_eq!(here, t.point(&tables, p, -at, Vec3::X));
            assert_eq!(here[2], 1.0);
            assert_ne!(here, t.point(&tables, -p * 0.7, at, Vec3::Y), "{mapping}");
        }
    }

    #[test]
    fn world_space_textures_stay_put_while_the_object_moves() {
        let tables = Tables::fallback();
        let texture = Texture {
            scale: [1.0; 3],
            ..Default::default()
        };
        let make = |mapping: u32| {
            ObjectTexture::new(
                TextureRef::Procedural(1),
                &texture,
                mapping,
                (Vec3::splat(-1.0), Vec3::ONE),
            )
        };
        let (world, object) = (make(1), make(0));
        let at = Vec3::new(10.0, 20.0, 30.0);
        // The same spot in the world, whichever part of the object is there.
        assert_eq!(
            world.point(&tables, Vec3::ZERO, at, Vec3::Y),
            world.point(&tables, Vec3::ONE, at, Vec3::Y)
        );
        // In Bryce's frame, where z runs the other way.
        let q = world.point(&tables, Vec3::ZERO, at, Vec3::Y);
        assert!(q[0] > 0.0 && q[1] > 0.0 && q[2] < 0.0, "{q:?}");
        assert!((q[0] - 0.5).abs() < 1e-6, "{q:?}");
        // Object Space goes with the object.
        assert_eq!(
            object.point(&tables, Vec3::ONE, at, Vec3::Y),
            object.point(&tables, Vec3::ONE, -at, Vec3::Y)
        );
        assert_ne!(
            object.point(&tables, Vec3::ONE, at, Vec3::Y),
            object.point(&tables, Vec3::ZERO, at, Vec3::Y)
        );
    }

    #[test]
    fn a_textures_bump_does_not_shrink_with_the_object() {
        let normal_matrix =
            |scale: Vec3| Mat3::from_mat4(Mat4::from_scale(scale).inverse().transpose());
        for scale in [Vec3::ONE, Vec3::splat(30.0), Vec3::new(2.0, 40.0, -3.0)] {
            let m = normal_matrix(scale);
            let g = keep_in_world(m, [0.5, -0.25, 1.0]).map(|v| v as f32);
            let back = m * Vec3::from_array(g);
            assert!(back.distance(Vec3::new(0.5, -0.25, 1.0)) < 1e-5, "{back}");
        }
        // A flattened object has nothing to undo.
        let g = [1.0, 2.0, 3.0];
        assert_eq!(keep_in_world(Mat3::ZERO, g), g);
    }

    fn light(kind: LightKind, matrix: Mat4) -> Light {
        Light {
            name: "l".into(),
            kind,
            color: [1.0, 0.5, 0.25],
            intensity: 10.0,
            matrix,
            visible: true,
            dimming: Dimming::Linear,
            casts_shadows: true,
            glow: None,
            gel: None,
        }
    }

    #[test]
    fn a_gel_colours_the_light_by_what_its_material_shows_there() {
        let mut material = Material {
            flags: 0x40,
            ..Material::default()
        };
        material.diffuse_color.source = vybe_formats::material::Source::Column(0);
        material.diffuse_color.textures[0] = Some(TextureRef::Picture(4));
        let red = Picture {
            texture: vybe_formats::picture::PictureTexture {
                name: String::new(),
                mapping: 0,
                mirrored: false,
                scale: [1.0; 3],
                offset: [0.0; 3],
                image: 0,
            },
            image: Arc::new(Preview {
                width: 1,
                height: 1,
                rgb: vec![[255, 0, 0]],
                mask: vec![255],
            }),
        };
        let mut l = light(LightKind::Point, Mat4::from_scale(Vec3::splat(3.0)));
        let mut scene = Scene::default();
        let shone = |scene: &Scene| {
            let built = RenderScene::new(scene, &|_, _| None, Arc::new(Tables::fallback()));
            built.lamp(&built.lights[0], Vec3::X * 20.0).unwrap()
        };
        scene.lights = vec![l.clone()];
        let bare = shone(&scene);
        l.gel = Some(Box::new(ObjectMaterial {
            material,
            pictures: vec![(4, red)],
            ..ObjectMaterial::default()
        }));
        scene.lights = vec![l];
        let gelled = shone(&scene);
        assert_eq!(gelled.1, bare.1 * Vec3::X);
        // Only the colour changes: it shines as brightly, from the same place.
        assert_eq!((gelled.0, gelled.2, gelled.3), (bare.0, bare.2, bare.3));
    }

    #[test]
    fn a_visible_lamp_is_seen_but_casts_no_shadow() {
        let mut l = light(LightKind::Point, Mat4::from_scale(Vec3::splat(3.0)));
        l.glow = Some(Box::default());
        let mut scene = Scene::default();
        scene.default_ground = false;
        scene.lights.push(l);
        let tables = || Arc::new(Tables::fallback());
        let rs = RenderScene::new(&scene, &no_textures, tables());
        let from = Vec3::new(0.0, -20.0, 0.0);
        let hit = rs.distance(from, Vec3::Y).expect("the ball is there");
        assert!((hit - 17.0).abs() < 0.1, "{hit}");
        let settings = crate::Settings::default();
        assert_eq!(rs.shadow(from, Vec3::Y, 20.0, &settings).1, 1.0);
        // Switched off, or not a visible lamp: nothing to see.
        scene.lights[0].visible = false;
        let rs = RenderScene::new(&scene, &no_textures, tables());
        assert_eq!(rs.distance(from, Vec3::Y), None);
    }

    #[test]
    fn a_cutting_object_opens_the_ground_and_shows_only_below_it() {
        use vybe_core::plane::PlaneKind;
        use vybe_core::scene::Object;
        let mut scene = Scene::default();
        scene.default_ground = false;
        scene.add(Object::plane(PlaneKind::Ground));
        // A box from 10 under the ground to 10 over it.
        let mut pit = Object::new("pit", Primitive::Cube.mesh(), 10.0);
        pit.position = Vec3::ZERO;
        pit.cuts_ground = true;
        scene.add(pit);
        let rs = RenderScene::new(&scene, &no_textures, Arc::new(Tables::fallback()));
        let above = |x: f32| Vec3::new(x, 50.0, 0.0);
        // Down the hole to its floor; beside it, the ground.
        let down = rs.distance(above(0.0), -Vec3::Y).unwrap();
        assert!((down - 60.0).abs() < 0.01, "{down}");
        assert!((rs.distance(above(30.0), -Vec3::Y).unwrap() - 50.0).abs() < 0.01);
        assert!(rs.cut_open(Vec3::ZERO) && !rs.cut_open(Vec3::new(30.0, 0.0, 0.0)));
        // Nothing of it stands above the ground.
        let across = rs.distance(Vec3::new(-50.0, 5.0, 0.0), Vec3::X);
        assert_eq!(across, None);
    }

    #[test]
    fn a_flat_plane_has_no_height() {
        use vybe_core::plane::PlaneKind;
        let mut g = vybe_core::scene::Object::plane(PlaneKind::Ground);
        g.position.y = 0.01;
        let mut scene = vybe_core::scene::Scene::default();
        scene.add(g);
        let tables = std::sync::Arc::new(vybe_materials::Tables::fallback());
        let rs = RenderScene::new(&scene, &|_, _| None, tables);
        let plane = &rs.objects[rs.planes[0].1 as usize];
        // Rounding leaves hit points a hair above or below the plane.
        for noise in [-1e-5, -1e-7, 0.0, 1e-7, 1e-5] {
            assert_eq!(plane.height_at(Vec3::new(3.0, noise, 4.0)), 0.0, "{noise}");
        }
    }

    #[test]
    fn point_lights_fall_off_with_distance_in_bryce_units() {
        let l = RenderLight::new(&light(
            LightKind::Point,
            Mat4::from_translation(Vec3::Y * 30.0),
        ));
        let (dir, color, intensity, distance) = l.at(Vec3::ZERO).unwrap();
        assert_eq!(
            (dir, color, distance),
            (Vec3::Y, Vec3::new(1.0, 0.5, 0.25), 30.0)
        );
        // 30 units = 3 Bryce units: 10 / (3 + 1).
        assert!((intensity - 2.5).abs() < 1e-5);
        assert!(l.at(Vec3::Y * 30.0).is_none(), "at the light itself");
    }

    #[test]
    fn spotlights_light_only_their_cone() {
        // A cone 10 high (apex at y = 15, base radius 5 at y = 5), pointing down.
        let m = Mat4::from_scale_rotation_translation(
            Vec3::splat(5.0),
            glam::Quat::IDENTITY,
            Vec3::Y * 10.0,
        );
        let hard = RenderLight::new(&light(LightKind::Spot { falloff: 0.0 }, m));
        let soft = RenderLight::new(&light(LightKind::Spot { falloff: 1.0 }, m));
        let below = Vec3::ZERO;
        let (_, _, full, _) = hard.at(below).unwrap();
        assert!(
            (full - 10.0 / 2.0).abs() < 1e-4,
            "on the axis, 10 units away: {full}"
        );
        let (_, _, axis, _) = soft.at(below).unwrap();
        assert!((axis - full).abs() < 1e-4, "the axis is the brightest part");
        // Near the edge the soft light fades, the hard one doesn't.
        let near_edge = Vec3::new(7.0, 0.0, 0.0);
        let (_, _, h, _) = hard.at(near_edge).unwrap();
        let (_, _, s, _) = soft.at(near_edge).unwrap();
        assert!(s < h * 0.5, "{s} vs {h}");
        // Outside the cone, and above its apex: nothing.
        assert!(hard.at(Vec3::new(20.0, 0.0, 0.0)).is_none());
        assert!(hard.at(Vec3::Y * 20.0).is_none());
    }

    #[test]
    fn pictures_that_came_with_a_material_are_sampled() {
        use vybe_formats::picture::{Picture, PictureTexture};
        use vybe_formats::preview::Preview;
        // One pixel: orange, half transparent, so wherever it's sampled it reads the same.
        let picture = Picture {
            texture: PictureTexture {
                name: "p".into(),
                mapping: 2,
                mirrored: false,
                scale: [0.08; 3],
                offset: [0.0; 3],
                image: 1,
            },
            image: Arc::new(Preview {
                width: 1,
                height: 1,
                rgb: vec![[255, 128, 0]],
                mask: vec![51],
            }),
        };
        let mut o = Object::new("s", Primitive::Sphere.mesh(), 10.0);
        o.material.material.diffuse_color.textures[0] = Some(TextureRef::Picture(4));
        // A second reference to a picture the material didn't bring is left alone.
        o.material.material.bump.textures[0] = Some(TextureRef::Picture(5));
        o.material.pictures = vec![(4, picture)];
        let mut scene = Scene::default();
        scene.add(o);
        let mut r = RenderScene::new(&scene, &no_textures, Arc::new(Tables::fallback()));
        for mapping in [0, 1, 2, 9] {
            r.objects[0].pictures[0].1.texture.mapping = mapping;
            let s = r.sample_textures(&r.objects[0], Vec3::new(10.0, 0.0, 0.0), Vec3::X);
            assert_eq!(s.len(), 1, "mapping {mapping}");
            assert_eq!(s[0].0, TextureRef::Picture(4));
            assert_eq!(s[0].1.color, [255, 128, 0]);
            assert!((s[0].1.value - 0.2).abs() < 1e-9);
        }
    }

    #[test]
    fn a_pictures_slope_runs_along_the_picture_on_the_surface() {
        use vybe_formats::picture::{Picture, PictureTexture};
        use vybe_formats::preview::Preview;
        // Two columns: alpha falls by 150 one way and rises by it the other; no slope down.
        let picture = Picture {
            texture: PictureTexture {
                name: String::new(),
                mapping: 0,
                mirrored: false,
                scale: [0.0; 3],
                offset: [0.0; 3],
                image: 1,
            },
            image: Arc::new(Preview {
                width: 2,
                height: 1,
                rgb: vec![[0; 3]; 2],
                mask: vec![200, 50],
            }),
        };
        let mut o = Object::new("s", Primitive::Sphere.mesh(), 10.0);
        o.material.material.bump.textures[0] = Some(TextureRef::Picture(4));
        o.material.pictures = vec![(4, picture)];
        let mut scene = Scene::default();
        scene.add(o);
        let mut r = RenderScene::new(&scene, &no_textures, Arc::new(Tables::fallback()));
        let mut slope = |mapping| {
            r.objects[0].pictures[0].1.texture.mapping = mapping;
            let s = r.sample_textures(&r.objects[0], Vec3::new(10.0, 0.0, 0.0), Vec3::X);
            // As the lighting reads it, through the object's normal matrix.
            let g = Vec3::from_array(s[0].1.gradient.map(|v| v as f32));
            (r.objects[0].normal_matrix * g).to_array()
        };
        let fall = 150.0_f32 / 255.0;
        // Object Space adds it as it is.
        let flat = slope(0);
        assert!((flat[0].abs() - fall).abs() < 1e-5, "{flat:?}");
        assert_eq!([flat[1], flat[2]], [0.0, 0.0]);
        // Parametric turns it to lie on the surface: nothing along the normal here.
        let wrapped = slope(2);
        assert!(wrapped[0].abs() < 1e-3, "{wrapped:?}");
        assert!((wrapped[2].abs() - fall).abs() < 1e-3, "{wrapped:?}");
    }

    #[test]
    fn hidden_lights_dont_shine() {
        let mut scene = Scene::default();
        let mut l = light(LightKind::Point, Mat4::IDENTITY);
        scene.lights.push(l.clone());
        l.visible = false;
        scene.lights.push(l);
        let r = RenderScene::new(&scene, &no_textures, Arc::new(Tables::fallback()));
        assert_eq!(r.lights.len(), 1);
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
        sky.sky.dome_color = vybe_formats::Rgb([1.0, 0.5, 0.0]);
        // A Custom sky lights with its dome colour alone.
        sky.sky.set_mode(SkyMode::Custom);
        let custom = Lighting::new(Some(&sky)).sky_light.unwrap();
        assert_eq!(custom, Vec3::new(1.0, 0.5, 0.0));
        // Others add their own colours to half of it.
        sky.sky.set_mode(SkyMode::Soft);
        let soft = Lighting::new(Some(&sky)).sky_light.unwrap();
        assert!(
            soft.cmpge(custom * 0.5).all() && soft != custom * 0.5,
            "{soft}"
        );
        // Without a sky, the viewport's defaults.
        let d = Lighting::new(None);
        assert_eq!(d.shadow_intensity, DEFAULT_SHADOW_INTENSITY);
    }

    #[test]
    fn object_space_textures_on_a_plane_follow_its_place_and_size() {
        let mut plane = Object::plane(vybe_core::plane::PlaneKind::Cloud);
        plane.position = Vec3::new(10.0, 200.0, -400.0);
        plane.scale = Vec3::new(4.0, 1.0, 4.0);
        plane.material.material.diffuse_color.textures[0] = Some(TextureRef::Procedural(8));
        let mut scene = Scene::default();
        scene.add(plane);
        let texture = Texture {
            components: vec![Default::default()],
            ..Texture::default()
        };
        let render = RenderScene::new(
            &scene,
            &|_, _| Some(texture.clone()),
            Arc::new(Tables::fallback()),
        );
        let object = &render.objects[0];
        let at = |p: Vec3| {
            let local = object.to_object.transform_point3(p);
            object.textures[0].point(&render.tables, local, p, Vec3::Y)
        };
        // At the plane's own position the texture is at its origin; 80 units along x is
        // 20 of the plane's own, which is its whole width.
        let origin = at(Vec3::new(10.0, 200.0, -400.0));
        assert!(origin.iter().all(|c| c.abs() < 1e-6), "{origin:?}");
        let across = at(Vec3::new(90.0, 200.0, -400.0));
        assert!((across[0] - 1.0).abs() < 1e-6, "{across:?}");
    }

    #[test]
    fn a_sphere_primitive_is_exact_and_a_cut_one_keeps_its_mesh() {
        use vybe_core::mesh::Primitive;
        let mut ball = vybe_core::scene::Object::new("ball", Primitive::Sphere.mesh(), 10.0);
        ball.source = Source::Primitive(Primitive::Sphere);
        ball.position.y = 20.0;
        let build = |ball: vybe_core::scene::Object| {
            let mut scene = Scene::default();
            scene.add(ball);
            let tables = std::sync::Arc::new(vybe_materials::Tables::fallback());
            RenderScene::new(&scene, &|_, _| None, tables)
        };
        assert_eq!(build(ball.clone()).sources.len(), 1);
        // What a boolean leaves is no longer a sphere: it's the mesh it was made into.
        ball.source = Source::Embedded;
        let faces = ball.mesh.indices.len() / 3;
        assert_eq!(build(ball).sources.len(), faces);
    }

    #[test]
    fn a_random_mapped_bump_lies_flat_along_x_and_z() {
        use vybe_core::mesh::Primitive;
        // On a sphere: a plane reads this mapping as World Space.
        let mut ball = Object::new("ball", Primitive::Sphere.mesh(), 10.0);
        ball.source = Source::Primitive(Primitive::Sphere);
        ball.material.material.bump.textures[0] = Some(TextureRef::Procedural(8));
        let mut scene = Scene::default();
        scene.add(ball);
        let component = vybe_formats::texture::Component {
            outputs: vybe_formats::texture::OUT_BUMP,
            bump_setting: 4,
            noise: vybe_formats::texture::Noise {
                kernel: 6,
                dims: 1,
                detail: 2,
                ..Default::default()
            },
            scales: [10.0; 3],
            filter: vybe_formats::texture::Filter {
                kind: 7,
                a: 1.0,
                ..Default::default()
            },
            // Not stored: the matrix comes from the scales.
            stored_matrix: [f64::NAN; 9],
            ..Default::default()
        };
        let texture = Texture {
            mapping: mapping::RANDOM,
            outputs: vybe_formats::texture::OUT_BUMP,
            scale: [1.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            components: vec![component],
            ..Texture::default()
        };
        let render = RenderScene::new(
            &scene,
            &|_, _| Some(texture.clone()),
            Arc::new(Tables::fallback()),
        );
        let slopes: Vec<[f64; 3]> = (0..20)
            .map(|i| {
                let p = Vec3::new((i as f32).sin(), 0.5, (i as f32).cos()).normalize() * 10.0;
                render.sample_textures(&render.objects[0], p, p.normalize())[0]
                    .1
                    .gradient
            })
            .collect();
        assert!(slopes.iter().all(|g| g[1] == 0.0), "{slopes:?}");
        assert!(
            slopes.iter().any(|g| g[0] != 0.0 || g[2] != 0.0),
            "{slopes:?}"
        );
    }
}
