//! Tracing a ray: what it hits, Bryce's lighting there, then its reflection and the light
//! coming through (`docs/formats/shading.md`).

use glam::Vec3;
use vybe_core::mesh::Primitive;
use vybe_core::scene::BRYCE_UNIT;
use vybe_formats::material::{Material, TextureRef};
use vybe_materials::Sample;

use crate::bvh::Hit;
use crate::scene::{HOLE_DEPTH, RenderObject, RenderScene};
use crate::surface::{FLAG_ADDITIVE, FLAG_FUZZY, FLAG_NO_REFRACTION, Surface, Textures};
use crate::volume::{FLAG_BEAMS, MARCHED};

/// What to compute, like Bryce's render options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub shadows: bool,
    pub reflections: bool,
    pub transparency: bool,
    pub refraction: bool,
    pub textures: bool,
    /// Reflection and transmission bounces after the first hit, at most.
    pub max_depth: u32,
    /// Samples per pixel along each side (n × n per pixel).
    pub samples: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shadows: true,
            reflections: true,
            transparency: true,
            refraction: true,
            textures: true,
            max_depth: 8,
            samples: 2,
        }
    }
}

/// How far a fuzzy object's transparency moves the chord at which it turns solid.
const FUZZY_SPREAD: f32 = 1.8;
/// Volume colour fades in with distance rather than tinting from the surface on.
const FLAG_TINT_BY_DISTANCE: u32 = 0x4000;
/// Materials whose insides don't dim a ray (blend transparency, glow and the volume modes).
const FLAGS_UNDIMMED: u32 = 0x2 | 0x4 | 0x700;
/// Materials shadow rays cross without picking up the inside's colour.
const FLAGS_CLEAR_TO_SHADOWS: u32 = 0x2080;
/// How fast density dims: the floor is e^(−k·(index − 1)).
const DENSITY_DIMMING: f32 = 2.0;
/// The share of the way down to that floor covered per Bryce unit travelled.
const DIMMING_PER_UNIT: f32 = 0.02;
/// With [`FLAG_TINT_BY_DISTANCE`], the share of the tint reached per unit of distance squared.
const TINT_PER_UNIT_SQUARED: f32 = 0.03;

/// What a ray travelling inside an object keeps of what it brings back (@0x5e3f40).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Medium {
    /// Refraction index, for bending at the next surface.
    index: f32,
    /// The material's volume colour.
    tint: Vec3,
    /// The least the material's density dims a ray to.
    floor: f32,
    tint_by_distance: bool,
    /// How far the ray had already come, which haze and fog count from. Only a ray sent on
    /// through a fuzzy surface brings it along.
    travelled: f32,
}

impl Medium {
    pub const AIR: Self = Self {
        index: 1.0,
        tint: Vec3::ONE,
        floor: 1.0,
        tint_by_distance: false,
        travelled: 0.0,
    };

    /// The inside of an object of material `m`, bending rays by `index`.
    fn inside(m: &Material, index: f32) -> Self {
        let dense = m.flags & FLAGS_UNDIMMED == 0 && m.refraction > 1.0;
        Self {
            index,
            tint: if m.flags & FLAG_NO_REFRACTION != 0 {
                Vec3::ONE
            } else {
                Vec3::from_array(m.volume_color.0)
            },
            floor: if dense {
                (-DENSITY_DIMMING * (m.refraction - 1.0)).exp()
            } else {
                1.0
            },
            tint_by_distance: m.flags & FLAG_TINT_BY_DISTANCE != 0,
            travelled: 0.0,
        }
    }

    /// The dimming and the colour over `distance` (our units; `f32::MAX` if the ray gets away).
    fn over(&self, distance: f32) -> (f32, Vec3) {
        let d = distance / BRYCE_UNIT;
        let dim = (1.0 - (1.0 - self.floor) * DIMMING_PER_UNIT * d).max(self.floor);
        let tint = if self.tint_by_distance {
            Vec3::ONE.lerp(self.tint, (d * d * TINT_PER_UNIT_SQUARED).min(1.0))
        } else {
            self.tint
        };
        (dim, tint)
    }
}

/// A child ray is traced only while its weight averages more than this.
const MIN_WEIGHT: f32 = 0.001;
/// Surfaces a shadow ray passes through, at most.
const MAX_SHADOW_LAYERS: u32 = 16;
/// Turns a surface's (bumped) normal to the viewer's side before lighting. The side is
/// judged by the normal without its bump: at a grazing angle a bump can tip the normal away,
/// and turning that one over would leave the ground facing down and unlit.
pub(crate) fn face_viewer(normal: Vec3, unbumped: Vec3, view: Vec3) -> Vec3 {
    if unbumped.dot(view) < 0.0 {
        -normal
    } else {
        normal
    }
}

/// Whether a cube face, by its object-space normal, is one Bryce's normal points into: its
/// cube gives every face the positive axis, bumps that and only then turns it to the viewer
/// (traced), so the bump of the other three faces comes out mirrored. Bryce's z runs the
/// other way from ours.
fn on_negative_face(normal: Vec3) -> bool {
    let n = normal * Vec3::new(1.0, 1.0, -1.0);
    let a = n.abs();
    let along = if a.x >= a.y && a.x >= a.z {
        n.x
    } else if a.y >= a.z {
        n.y
    } else {
        n.z
    };
    along < 0.0
}

/// How far a new ray starts off the surface, per unit of distance from the origin (and at
/// least this much).
const OFFSET: f32 = 1e-4;

/// Where a ray stopped and what's there.
struct SurfaceHit<'a> {
    t: f32,
    point: Vec3,
    /// The surface's own normal (the triangle's, or the ground's), unflipped.
    geometric: Vec3,
    /// The interpolated normal, unflipped.
    shading: Vec3,
    material: &'a Material,
    object: Option<&'a RenderObject>,
}

impl<'a> SurfaceHit<'a> {
    /// The object hit, if it has an inside (planes and the ground don't).
    fn solid(&self) -> Option<&'a RenderObject> {
        self.object.filter(|o| !o.plane)
    }
}

fn offset(p: Vec3) -> f32 {
    OFFSET * p.abs().max_element().max(1.0)
}

/// How far to step off the hit point for a ray that carries on to the other side. A plane needs
/// more: within [`plane_hit`]'s margin below a ground plane, the ray would meet it again.
fn clearance(h: &SurfaceHit) -> f32 {
    let eps = offset(h.point);
    if h.object.is_some_and(|o| o.plane) {
        3.0 * eps
    } else {
        eps
    }
}

/// Where the ray meets the level plane at `height`, if nearer than `limit`.
///
/// A `solid` plane is ground things rest on: a ray leaving an object where it touches the
/// ground can start a hair below it, and still meets it if heading down. Other planes (water,
/// clouds) are passed through, so a ray that has just crossed one doesn't meet it again.
fn plane_hit(origin: Vec3, dir: Vec3, height: f32, limit: f32, solid: bool) -> Option<f32> {
    if dir.y.abs() <= 1e-9 {
        return None;
    }
    let mut y = origin.y - height;
    if solid && y < 0.0 && y > -2.0 * offset(origin) {
        y = 0.0;
    }
    let t = -y / dir.y;
    let on = solid && y == 0.0 && dir.y < 0.0;
    ((t > 0.0 || on) && t < limit).then_some(t)
}

impl RenderScene {
    /// The nearest surface along the ray.
    fn hit(&self, origin: Vec3, dir: Vec3) -> Option<SurfaceHit<'_>> {
        self.hit_within(origin, dir, f32::MAX)
    }

    /// The nearest triangle, leaving out what of the ground-cutting objects stands above it.
    fn triangle_hit(&self, origin: Vec3, dir: Vec3, limit: f32) -> Option<Hit> {
        let mut from = 0.0;
        for _ in 0..MAX_SHADOW_LAYERS {
            let start = origin + dir * from;
            let mut hit = self.bvh.intersect(start, dir, limit - from)?;
            hit.t += from;
            let object = self.sources[hit.triangle as usize].object;
            let point = origin + dir * hit.t;
            if !self.objects[object as usize].cuts_ground
                || point.y < self.ground_level - HOLE_DEPTH
            {
                return Some(hit);
            }
            from = hit.t + offset(point);
        }
        None
    }

    /// The nearest surface along the ray closer than `limit`.
    fn hit_within(&self, origin: Vec3, dir: Vec3, limit: f32) -> Option<SurfaceHit<'_>> {
        let mut limit = limit;
        let mut best: Option<SurfaceHit> = None;
        if let Some(Hit { t, triangle, u, v }) = self.triangle_hit(origin, dir, limit) {
            let src = self.sources[triangle as usize];
            let obj = &self.objects[src.object as usize];
            let point = origin + dir * t;
            let world = |p: Vec3| (obj.normal_matrix * p).normalize_or(Vec3::Y);
            let (geometric, shading) = match src.vertices {
                // An exact sphere: its normal points out from the centre, on the surface and
                // for shading alike.
                None => {
                    let n = world(obj.to_object.transform_point3(point));
                    (n, n)
                }
                Some(vertices) => {
                    let [a, b, c] = vertices.map(|i| i as usize);
                    let m = &obj.mesh;
                    let normal = |i: usize| m.normals.get(i).copied().unwrap_or(Vec3::Y);
                    let local = normal(a) * (1.0 - u - v) + normal(b) * u + normal(c) * v;
                    let pos = |i: usize| m.positions.get(i).copied().unwrap_or(Vec3::ZERO);
                    let face = world((pos(b) - pos(a)).cross(pos(c) - pos(a)));
                    (face, world(local))
                }
            };
            best = Some(SurfaceHit {
                t,
                point,
                geometric,
                shading,
                material: &obj.material,
                object: Some(obj),
            });
            // A face lying on the ground (or another plane) shares its place: the plane has to
            // be clearly nearer, or rounding picks between them pixel by pixel.
            limit = t - offset(point);
        }
        if let Some(ground) = &self.ground
            && let Some(t) = plane_hit(origin, dir, 0.0, limit, true)
            && !self.cut_open(origin + dir * t)
        {
            best = Some(SurfaceHit {
                t,
                point: origin + dir * t,
                geometric: Vec3::Y,
                shading: Vec3::Y,
                material: ground,
                object: None,
            });
            limit = t;
        }
        for &(height, index, solid) in &self.planes {
            if let Some(t) = plane_hit(origin, dir, height, limit, solid)
                && !(solid && self.cut_open(origin + dir * t))
            {
                let obj = &self.objects[index as usize];
                best = Some(SurfaceHit {
                    t,
                    point: origin + dir * t,
                    geometric: Vec3::Y,
                    shading: Vec3::Y,
                    material: &obj.material,
                    object: Some(obj),
                });
                limit = t;
            }
        }
        best
    }

    /// Where a ray from `from` next meets `object` again, past whatever else is in the way.
    fn far_side(&self, object: &RenderObject, from: Vec3, dir: Vec3) -> Option<Vec3> {
        let mut origin = from;
        for _ in 0..MAX_SHADOW_LAYERS {
            let h = self.hit(origin + dir * offset(origin), dir)?;
            if h.object.is_some_and(|o| std::ptr::eq(o, object)) {
                return Some(h.point);
            }
            origin = h.point;
        }
        None
    }

    /// The surface record at a hit, and its (unflipped) shading normal after bump.
    fn surface(&self, h: &SurfaceHit, settings: &Settings) -> (Surface, Vec3) {
        let Some(obj) = h.object.filter(|_| settings.textures) else {
            return (Surface::from_material(h.material), h.shading);
        };
        let samples = self.sample_textures(obj, h.point, h.shading);
        if samples.is_empty() {
            return (Surface::from_material(h.material), h.shading);
        }
        let lookup = |r: TextureRef| -> Option<Sample> {
            samples.iter().find(|(t, _)| *t == r).map(|(_, s)| *s)
        };
        let local = obj.to_object.transform_point3(h.point);
        let (s, bump) = Surface::textured(
            h.material,
            &Textures {
                sample: &lookup,
                height: obj.height_at(local),
            },
        );
        let n = if bump == Vec3::ZERO {
            h.shading
        } else {
            let mut left = obj.bump_left(h.t / BRYCE_UNIT);
            if obj.shape == Some(Primitive::Cube)
                && on_negative_face(obj.normal_matrix.inverse() * h.shading)
            {
                left = -left;
            }
            (h.shading - (obj.normal_matrix * bump) * left).normalize_or(h.shading)
        };
        (s, n)
    }

    /// The light from `dir` reaching `origin`: what it hits, lit, plus what that reflects and
    /// lets through. `weight` is how much this ray still counts in the pixel; `medium` the
    /// refraction index the ray travels in.
    pub fn trace(
        &self,
        origin: Vec3,
        dir: Vec3,
        settings: &Settings,
        depth: u32,
        weight: Vec3,
        mut medium: Medium,
    ) -> Vec3 {
        // Taken off, so that rays which turn here start from nothing.
        let travelled = std::mem::take(&mut medium.travelled);
        let eye = origin - dir * travelled;
        let Some(h) = self.hit(origin, dir) else {
            let (dim, tint) = medium.over(f32::MAX);
            return dim * tint * self.background.color(origin, dir);
        };
        let view = -dir;
        if let Some(object) = h.object.filter(|_| is_volume(h.material)) {
            let beyond = h.point + dir * offset(h.point);
            let entering = h.geometric.dot(dir) < 0.0;
            let behind = if depth < settings.max_depth {
                self.trace(beyond, dir, settings, depth + 1, weight, medium)
            } else {
                self.background.color(beyond, dir)
            };
            // The far side of a volume is nothing to see.
            if !entering {
                return behind;
            }
            let length = self.hit(beyond, dir).map_or(0.0, |exit| exit.t);
            let matter = self.matter(object, h.point, dir, length, settings, true);
            let c = matter.over(behind, object.material.flags & FLAG_ADDITIVE != 0);
            return self.background.atmosphere(c, eye, dir, travelled + h.t);
        }
        let (mut s, normal) = self.surface(&h, settings);
        let n = face_viewer(normal, h.shading, view);
        let outward = if h.geometric.dot(view) < 0.0 {
            -h.geometric
        } else {
            h.geometric
        };
        let eps = offset(h.point);
        // Blend transparency (@0x5e3f40): the surface is lit and reflects as if it were solid,
        // then is mixed with what's straight behind it. From inside it isn't there at all.
        let blend = (h.material.flags & FLAG_FUZZY != 0 && settings.transparency).then(|| {
            let t = std::mem::take(&mut s.transparency).clamp(0.0, 1.0);
            let entering = h.geometric.dot(dir) < 0.0;
            let inside = if entering {
                Medium::inside(h.material, medium.index)
            } else {
                Medium::AIR
            };
            let from = h.point - outward * clearance(&h);
            // Straight on, so it's hazed as if the surface weren't there (@0x5e3f40).
            let inside = Medium {
                travelled: travelled + h.t,
                ..inside
            };
            let behind = if depth < settings.max_depth {
                self.trace(from, dir, settings, depth + 1, weight, inside)
            } else {
                self.background.color(from, dir)
            };
            // How much of the surface itself shows. A solid object is fuzzy: it thins
            // out where the ray only clips it.
            let opacity = if entering {
                let through = h
                    .solid()
                    .and_then(|o| Some((o, self.far_side(o, h.point, dir)?)));
                through.map_or(1.0 - t, |(o, exit)| {
                    fuzzy_opacity(o, h.point, exit, h.material.transparency.value, t)
                })
            } else {
                0.0
            };
            (opacity, behind, entering)
        });
        if let Some((_, behind, false)) = blend {
            return behind;
        }
        // An additive surface starts from what's straight behind it (@0x5e3f40).
        let mut c = if h.material.flags & FLAG_ADDITIVE != 0 && depth < settings.max_depth {
            self.trace(
                h.point - outward * clearance(&h),
                dir,
                settings,
                depth + 1,
                weight,
                medium,
            )
        } else {
            Vec3::ZERO
        };
        // As Bryce does, the shadow test starts off the surface on the light's side: lit
        // through itself, a plane isn't in its own way and a solid's far wall is.
        let front = h.point + outward * eps;
        let behind = h.point - outward * clearance(&h);
        c += self.light(&s, [front, behind], outward, n, view, settings);
        // A bump can tip the normal past the viewer: what's mirrored or bent then goes by
        // the surface's own normal (@0x5e3f40).
        let base = face_viewer(h.shading, h.shading, view);
        let facing = if n.dot(view) < 0.0 { base } else { n };
        let u = facing.dot(view).abs();
        if depth < settings.max_depth {
            if settings.reflections {
                let (tint, amount) = s.reflection_at(u);
                let w = tint * amount;
                if (w * weight).element_sum() / 3.0 > MIN_WEIGHT {
                    let r = mirrored(dir, facing, base);
                    let from = h.point + outward * eps;
                    c += w * self.trace(from, r, settings, depth + 1, w * weight, medium);
                }
            }
            if settings.transparency {
                let (tint, amount) = s.transmission_at(u);
                let w = tint * amount;
                // Without refraction the surface also fades into what's straight behind it.
                let fade = if h.material.flags & FLAG_NO_REFRACTION != 0 {
                    s.transparency.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                if (w * weight).element_sum() / 3.0 > MIN_WEIGHT || fade > 0.0 {
                    let entering = h.geometric.dot(dir) < 0.0;
                    let index = if s.refraction > 0.0 {
                        s.refraction
                    } else {
                        1.0
                    };
                    let next = if entering {
                        Medium::inside(h.material, index)
                    } else {
                        Medium::AIR
                    };
                    let ratio = medium.index / next.index;
                    let through = if settings.refraction && ratio != 1.0 {
                        bent(dir, facing, base, ratio)
                    } else {
                        dir
                    };
                    // Which side the ray ends up on.
                    let side = if through.dot(outward) > 0.0 {
                        1.0
                    } else {
                        -1.0
                    };
                    let step = if side < 0.0 { clearance(&h) } else { eps };
                    let from = h.point + outward * (step * side);
                    let medium = if side < 0.0 { next } else { medium };
                    let carried = (w + Vec3::splat(fade)).min(Vec3::ONE) * weight;
                    let behind = self.trace(from, through, settings, depth + 1, carried, medium);
                    c += w * behind;
                    c = c.lerp(behind, fade);
                }
            }
        }
        let (dim, tint) = medium.over(h.t);
        c *= dim * tint;
        let c = self.background.atmosphere(c, eye, dir, travelled + h.t);
        // The surface takes its haze before it's mixed in: what's behind has its own, and
        // where the object is thin it shows exactly as it is (@0x5e3f40).
        match blend {
            Some((opacity, behind, _)) => behind.lerp(c, opacity),
            None => c,
        }
    }

    /// Bryce's lighting at a point (@0x5e2680): the sun and the other lights, then ambient and
    /// sky light. `n` faces the viewer, `v` points to it. The shadow test starts at `p`, the
    /// hit point lifted off the surface towards the viewer (`outward`), or at `behind` for a
    /// light on the other side.
    pub(crate) fn light(
        &self,
        s: &Surface,
        [p, behind]: [Vec3; 2],
        outward: Vec3,
        n: Vec3,
        v: Vec3,
        settings: &Settings,
    ) -> Vec3 {
        let l = &self.lighting;
        let mut c = Vec3::ZERO;
        if s.diffusion > 0.0 || s.specularity > 0.0 {
            for (dir, color, intensity, distance, shadows) in self.lights_at(p) {
                let settings = Settings {
                    shadows: settings.shadows && shadows,
                    ..*settings
                };
                let from = if outward.dot(dir) < 0.0 { behind } else { p };
                c += self.light_from(s, from, n, v, &settings, dir, color, intensity, distance);
            }
        }
        c += l.ambient * s.ambient * s.ambience;
        if let Some(sky) = l.sky_light
            && n.y > 0.0
        {
            c += sky * (0.5 * n.y * (s.diffusion + s.ambience)) * s.diffuse;
        }
        c
    }

    /// The sun, then the lamps that shine on `p`: direction, colour, intensity, distance and
    /// whether it casts shadows.
    pub(crate) fn lights_at(&self, p: Vec3) -> impl Iterator<Item = (Vec3, Vec3, f32, f32, bool)> {
        let l = &self.lighting;
        let sun = (l.sun_dir, l.sun_color, l.sun_intensity, f32::MAX, true);
        std::iter::once(sun).chain(self.lights.iter().filter_map(move |light| {
            let (dir, color, intensity, distance) = self.lamp(light, p)?;
            Some((dir, color, intensity, distance, light.casts_shadows))
        }))
    }

    /// What one light adds: unit vector `dir` towards it, its colour and intensity at the point,
    /// and how far away it is (for the shadow test).
    #[allow(clippy::too_many_arguments)]
    fn light_from(
        &self,
        s: &Surface,
        p: Vec3,
        n: Vec3,
        v: Vec3,
        settings: &Settings,
        dir: Vec3,
        color: Vec3,
        intensity: f32,
        distance: f32,
    ) -> Vec3 {
        let l = &self.lighting;
        let mut c = Vec3::ZERO;
        {
            let mut cos = n.dot(dir);
            let mut intensity = intensity;
            let mut color = color;
            let back = cos < 0.0;
            let lit = if back {
                // From behind, light only counts through a transparent surface.
                cos = -cos;
                intensity *= s.transparency;
                s.transparency > 0.0
            } else {
                true
            };
            if lit && settings.shadows && l.shadow_intensity > 0.0 {
                let (shade, amount) = self.shadow(p, dir, distance, settings);
                let keep = 1.0 - l.shadow_intensity;
                intensity *= amount + keep * (1.0 - amount);
                color *= shade + keep * (Vec3::ONE - shade);
            }
            if lit && intensity.abs() >= 1e-4 && color.abs().max_element() > 1e-4 {
                let diffuse = if s.diffusion > 0.0 {
                    s.diffuse * (cos * s.diffusion)
                } else {
                    Vec3::ZERO
                };
                let mut specular = Vec3::ZERO;
                if s.specularity > 0.0 {
                    let r = if back { -dir } else { 2.0 * cos * n - dir };
                    let rv = r.dot(v);
                    if rv > 0.0 {
                        let shine =
                            Vec3::from_array(s.halo.to_array().map(|h| rv.powf(255.0 * (1.0 - h))));
                        let metal = Vec3::ONE - (Vec3::ONE - s.diffuse) * s.metallicity;
                        specular = s.specular * metal * s.specularity * shine * color;
                    }
                }
                c += (diffuse + specular) * color * intensity;
            }
        }
        c
    }

    /// How far the first surface along the ray is.
    pub(crate) fn distance(&self, origin: Vec3, dir: Vec3) -> Option<f32> {
        self.hit(origin, dir).map(|h| h.t)
    }

    /// What a camera ray sees: [`trace`](Self::trace), plus any volume the camera is inside.
    pub(crate) fn primary(&self, origin: Vec3, dir: Vec3, settings: &Settings) -> Vec3 {
        let seen = self.trace(origin, dir, settings, 0, Vec3::ONE, Medium::AIR);
        self.around(origin, dir, settings, seen)
    }

    /// What reaches `p` from a light along `dir`, `distance` away: its colour and amount after
    /// passing through whatever is in the way (zero behind anything opaque).
    pub(crate) fn shadow(
        &self,
        p: Vec3,
        dir: Vec3,
        distance: f32,
        settings: &Settings,
    ) -> (Vec3, f32) {
        let mut origin = p;
        let mut color = Vec3::ONE;
        let mut amount = 1.0;
        // The glowing solids this ray has gone into from outside.
        let mut entered: Vec<*const RenderObject> = Vec::new();
        for _ in 0..MAX_SHADOW_LAYERS {
            let left = distance - (origin - p).length();
            let Some(h) = self.hit_within(origin, dir, left) else {
                // A ray that gets away to the sun still has the clouds to cross.
                if distance == f32::MAX {
                    amount *= self.background.cloud_sunlight(p, dir);
                }
                return (color, amount);
            };
            if h.object.is_some_and(|o| o.lamp) {
                origin = h.point + dir * offset(h.point);
                continue;
            }
            if let Some(object) = h.object.filter(|_| is_volume(h.material)) {
                let beyond = h.point + dir * offset(h.point);
                // Light volumes cast no shadows.
                if h.geometric.dot(dir) < 0.0 && h.material.flags & FLAG_BEAMS == 0 {
                    let length = self.hit(beyond, dir).map_or(0.0, |exit| exit.t);
                    let matter = self.matter(object, h.point, dir, length, settings, false);
                    amount *= 1.0 - matter.alpha;
                    if amount <= 0.0 {
                        return (Vec3::ZERO, 0.0);
                    }
                }
                origin = beyond;
                continue;
            }
            // Glow that only adds light casts no shadow, except inside itself: the far side
            // of such an object stays out of the sun (@0x5e3f40).
            if h.material.flags & FLAG_ADDITIVE != 0 {
                let id = h.solid().map(std::ptr::from_ref);
                let from_inside =
                    h.geometric.dot(dir) > 0.0 && id.is_some_and(|id| !entered.contains(&id));
                if !from_inside {
                    entered.extend(id);
                    origin = h.point + dir * offset(h.point);
                    continue;
                }
            }
            let (s, n) = self.surface(&h, settings);
            // Straight up or down off the surface, however shallow the ray.
            let across = if h.geometric.dot(dir) < 0.0 {
                -h.geometric
            } else {
                h.geometric
            };
            // Blend transparency takes light by how much of it shows, without tinting it,
            // and once per solid object: on the way out.
            if h.material.flags & FLAG_FUZZY != 0 && settings.transparency {
                let solid = h.solid();
                if solid.is_none() || h.geometric.dot(dir) > 0.0 {
                    let t = s.transparency.clamp(0.0, 1.0);
                    let own = h.material.transparency.value;
                    let through = solid.and_then(|o| Some((o, self.far_side(o, h.point, -dir)?)));
                    let opacity = through.map_or(1.0 - t, |(o, entry)| {
                        fuzzy_opacity(o, entry, h.point, own, t)
                    });
                    amount *= 1.0 - (1.0 - own) * opacity;
                    if amount <= 0.0 {
                        return (Vec3::ZERO, 0.0);
                    }
                }
                origin = h.point + across * clearance(&h);
                continue;
            }
            if !settings.transparency || s.transparency <= 0.0 {
                return (Vec3::ZERO, 0.0);
            }
            amount *= s.shadow_transparency(n.dot(dir).abs());
            color *= s.transparent;
            // Leaving an object: the ray has crossed its inside.
            if h.geometric.dot(dir) > 0.0 && h.material.flags & FLAGS_CLEAR_TO_SHADOWS == 0 {
                let (dim, tint) = Medium::inside(h.material, 1.0).over(h.t);
                amount *= dim;
                color *= tint;
            }
            if amount <= 0.0 {
                return (Vec3::ZERO, 0.0);
            }
            origin = h.point + across * clearance(&h);
        }
        (color, amount)
    }
}

/// How much of a blend-transparent solid shows along a ray that goes into it at `entry` and
/// out at `exit` (@0x5e79e0). `own` is the material's transparency, `t` the surface's there.
fn fuzzy_opacity(object: &RenderObject, entry: Vec3, exit: Vec3, own: f32, t: f32) -> f32 {
    // Measured as if the object's bounds were 2 across each way.
    let extent = object.local_max - object.local_min;
    let scale = Vec3::from_array(
        extent
            .to_array()
            .map(|e| if e > 0.0 { 2.0 / e } else { 1.0 }),
    );
    let chord = object.to_object.transform_point3(exit) - object.to_object.transform_point3(entry);
    opacity_over((chord * scale).length(), own, t)
}

/// [`fuzzy_opacity`] for a ray that covers `chord` of an object 2 across.
fn opacity_over(chord: f32, own: f32, t: f32) -> f32 {
    // The chord at which the object turns solid: longer the more transparent it is.
    let solid_from = (2.0 - (0.5 - own) * FUZZY_SPREAD).clamp(1.0, 3.0);
    let thickness = (chord / solid_from).powi(2).min(2.0);
    (thickness - (1.0 + own) * (t - own)).clamp(0.0, 1.0)
}

fn is_volume(m: &Material) -> bool {
    m.flags & MARCHED != 0
}

/// Where `d` is mirrored to off the bumped normal `n` of a surface whose own normal (towards
/// the viewer) is `base`. A bump that would send it under the surface is left out.
fn mirrored(d: Vec3, n: Vec3, base: Vec3) -> Vec3 {
    let off = |n: Vec3| d - 2.0 * n.dot(d) * n;
    let r = off(n);
    if r.dot(base) < 0.0 { off(base) } else { r }
}

/// The same for the ray bent into (or out of) the surface: a bump that would bring it back
/// out on the viewer's side is left out.
fn bent(d: Vec3, n: Vec3, base: Vec3, ratio: f32) -> Vec3 {
    let through = refract(d, n, ratio);
    if through.dot(base) > 0.0 {
        refract(d, base, ratio)
    } else {
        through
    }
}

/// `d` bent through a surface with normal `n` (facing back along `d`) at index ratio
/// `ratio` = n₁/n₂; the mirror direction when the light can't get out (total internal
/// reflection).
/// The ray `d` bent at a surface with normal `n`. Past the critical angle Bryce doesn't
/// reflect it but sends it straight on (@0x5e6f40).
fn refract(d: Vec3, n: Vec3, ratio: f32) -> Vec3 {
    let cos_i = -n.dot(d);
    let k = 1.0 - ratio * ratio * (1.0 - cos_i * cos_i);
    if k < 0.0 {
        return d;
    }
    (d * ratio + n * (ratio * cos_i - k.sqrt())).normalize()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_bump_tipped_past_the_view_still_faces_up() {
        let view = Vec3::new(1.0, 0.05, 0.0).normalize();
        let tipped = Vec3::new(-0.3, 1.0, 0.0).normalize();
        assert_eq!(face_viewer(tipped, Vec3::Y, view), tipped);
        // Seen from below, the whole surface turns over.
        assert_eq!(face_viewer(tipped, Vec3::Y, -view - Vec3::Y), -tipped);
    }

    #[test]
    fn a_cubes_faces_towards_negative_axes_are_the_ones_bryce_points_inwards() {
        // Bryce's axes are ours with z flipped.
        for n in [Vec3::X, Vec3::Y, Vec3::NEG_Z] {
            assert!(!on_negative_face(n), "{n}");
            assert!(on_negative_face(-n), "{n}");
        }
    }

    #[test]
    fn a_fuzzy_objects_opacity_follows_how_much_of_it_the_ray_crosses() {
        // Through the middle it's solid; where the ray only clips it, it thins out.
        assert_eq!(opacity_over(2.0, 0.0, 0.0), 1.0);
        assert!((opacity_over(0.55, 0.0, 0.0) - 0.25).abs() < 1e-5);
        assert_eq!(opacity_over(0.0, 0.0, 0.0), 0.0);
        // More transparency of its own makes the soft edge wider.
        assert!(opacity_over(1.5, 0.8, 0.8) < opacity_over(1.5, 0.0, 0.0));
        // A textured surface clearer than the material takes away from that.
        assert_eq!(opacity_over(2.0, 0.0, 1.0), opacity_over(2.0, 0.0, 0.0));
        assert_eq!(opacity_over(1.1, 0.0, 0.75), 0.25);
    }

    #[test]
    fn solid_blend_objects_are_soft_at_the_edge_and_glows_cast_no_shadow() {
        use vybe_core::mesh::Primitive;
        use vybe_core::scene::{Object, Source};
        let ball = |flags: u32| {
            let mut o = Object::new("sphere", Primitive::Sphere.mesh(), 10.0);
            o.source = Source::Primitive(Primitive::Sphere);
            o.position = Vec3::new(0.0, 50.0, 0.0);
            let m = &mut o.material.material;
            m.flags = flags;
            m.diffusion.value = 0.0;
            m.ambience.value = 1.0;
            m.specularity.value = 0.0;
            m.reflection.value = 0.0;
            m.transparency.value = 0.0;
            m.ambient_color.color = vybe_formats::Rgb([0.0; 3]);
            with(vec![o])
        };
        let bounds = |rs: &RenderScene| {
            let o = &rs.objects[0];
            (o.local_max - o.local_min).x * 0.5
        };
        let see = |rs: &RenderScene, x: f32| {
            let from = Vec3::new(x, 50.0, 200.0);
            let settings = Settings::default();
            let seen = rs.trace(from, -Vec3::Z, &settings, 0, Vec3::ONE, Medium::AIR);
            (seen - rs.background.color(from, -Vec3::Z)).length()
        };
        let light = |rs: &RenderScene| {
            let below = Vec3::new(0.0, 10.0, 0.0);
            rs.shadow(below, Vec3::Y, f32::MAX, &Settings::default()).1
        };
        // A black ball: solid to its rim without the flag, fading there with it.
        let (hard, soft) = (ball(0), ball(FLAG_FUZZY));
        let radius = 10.0 * bounds(&hard);
        assert!((see(&soft, 0.0) - see(&hard, 0.0)).abs() < 1e-3);
        assert!(see(&soft, radius * 0.97) < see(&hard, radius * 0.97) * 0.5);
        assert!(light(&soft) < 0.01 && light(&hard) < 0.01);
        assert_eq!(light(&ball(FLAG_ADDITIVE)), 1.0);
        // From inside, the glowing ball still keeps the light out.
        let inside = Vec3::new(0.0, 50.0, 0.0);
        let glow = ball(FLAG_ADDITIVE);
        let settings = Settings::default();
        assert_eq!(glow.shadow(inside, Vec3::Y, f32::MAX, &settings).1, 0.0);
    }

    #[test]
    fn a_fuzzy_surface_is_mixed_with_whats_behind_it() {
        use vybe_core::plane::PlaneKind;
        use vybe_core::scene::Object;
        let dir = Vec3::new(0.6, -0.8, 0.0);
        let seen = |flags: u32, transparency: f32| {
            let mut glass = Object::plane(PlaneKind::Ground);
            let m = &mut glass.material.material;
            m.flags = flags;
            m.diffusion.value = 0.0;
            m.ambience.value = 1.0;
            m.specularity.value = 0.0;
            m.reflection.value = 0.0;
            m.transparency.value = transparency;
            m.refraction = 1.5;
            m.transparent_color.color = vybe_formats::Rgb([0.0; 3]);
            let rs = with(vec![glass]);
            let settings = Settings::default();
            let from = Vec3::new(30.0, 40.0, 20.0);
            let below = rs.background.color(Vec3::new(60.0, 0.0, 20.0), dir);
            let look = |from, dir| rs.trace(from, dir, &settings, 0, Vec3::ONE, Medium::AIR);
            let under = look(Vec3::new(0.0, -20.0, 0.0), Vec3::Y);
            let sky = rs.background.color(Vec3::ZERO, Vec3::Y);
            (look(from, dir), below, under, sky)
        };
        let (solid, ..) = seen(0, 0.0);
        let (c, below, under, sky) = seen(FLAG_FUZZY, 0.75);
        // Neither the black tint nor the refraction index plays a part.
        assert!(
            (c - solid.lerp(below, 0.75)).length() < 0.02,
            "{c} {solid} {below}"
        );
        // Seen from underneath, the surface isn't there.
        assert!((under - sky).length() < 0.02, "{under} {sky}");
    }

    #[test]
    fn a_wholly_clear_fuzzy_surface_leaves_no_trace_even_in_haze() {
        use vybe_core::plane::PlaneKind;
        use vybe_core::scene::Object;
        let dir = Vec3::new(0.0, -0.1, -1.0).normalize();
        let seen = |shell: bool| {
            let mut floor = Object::plane(PlaneKind::Ground);
            floor.material.material.ambience.value = 0.0;
            let mut objects = vec![floor];
            if shell {
                let mut clear = Object::plane(PlaneKind::Water);
                clear.position.y = 40.0;
                let m = &mut clear.material.material;
                m.flags = FLAG_FUZZY;
                m.transparency.value = 1.0;
                objects.push(clear);
            }
            let mut rs = with(objects);
            rs.background.haze_amount = 0.5;
            rs.background.sky_height = 1000.0;
            let from = Vec3::new(0.0, 80.0, 0.0);
            rs.trace(from, dir, &Settings::default(), 0, Vec3::ONE, Medium::AIR)
        };
        let (with_it, without) = (seen(true), seen(false));
        assert!((with_it - without).length() < 1e-3, "{with_it} {without}");
    }

    #[test]
    fn what_is_inside_an_object_takes_on_its_volume_colour() {
        use vybe_core::plane::PlaneKind;
        use vybe_core::scene::Object;
        let dir = Vec3::new(0.6, -0.8, 0.0);
        let seen = |flags: u32| {
            let mut water = Object::plane(PlaneKind::Ground);
            let m = &mut water.material.material;
            m.flags = flags;
            m.diffusion.value = 0.0;
            m.ambience.value = 0.0;
            m.specularity.value = 0.0;
            m.reflection.value = 0.0;
            m.transparency.value = 1.0;
            m.refraction = 1.0;
            m.transparent_color.color = vybe_formats::Rgb([1.0; 3]);
            m.volume_color = vybe_formats::Rgb([0.0, 0.0, 1.0]);
            let rs = with(vec![water]);
            let settings = Settings::default();
            let from = Vec3::new(30.0, 40.0, 20.0);
            let through = rs.trace(from, dir, &settings, 0, Vec3::ONE, Medium::AIR);
            // Light on its way up out of the water.
            let (color, amount) = rs.shadow(Vec3::new(0.0, -20.0, 0.0), Vec3::Y, 50.0, &settings);
            (through, color * amount)
        };
        let (through, light) = seen(0);
        assert!(
            through.x < 0.01 && through.y < 0.01 && through.z > 0.1,
            "{through}"
        );
        assert_eq!(light, Vec3::Z);
        // No refraction means no tint either.
        let (through, light) = seen(FLAG_NO_REFRACTION);
        assert!(through.x > 0.1, "{through}");
        assert_eq!(light, Vec3::ONE);
        // Some materials only leave their shadows clear.
        let (through, light) = seen(0x80);
        assert!(through.x < 0.01 && light == Vec3::ONE, "{through} {light}");
    }

    #[test]
    fn without_refraction_a_clear_surface_fades_into_whats_behind() {
        use vybe_core::plane::PlaneKind;
        use vybe_core::scene::Object;
        let dir = Vec3::new(0.6, -0.8, 0.0);
        let seen = |flags: u32| {
            let mut glass = Object::plane(PlaneKind::Ground);
            let m = &mut glass.material.material;
            m.flags = flags;
            m.diffusion.value = 0.0;
            m.ambience.value = 1.0;
            m.specularity.value = 0.0;
            m.reflection.value = 0.0;
            m.transparency.value = 1.0;
            m.refraction = 1.0;
            m.transparent_color.color = vybe_formats::Rgb([0.0; 3]);
            let rs = with(vec![glass]);
            let from = Vec3::new(30.0, 40.0, 20.0);
            let below = rs.background.color(Vec3::new(60.0, 0.0, 20.0), dir);
            let settings = Settings::default();
            let c = rs.trace(from, dir, &settings, 0, Vec3::ONE, Medium::AIR);
            (c, below)
        };
        // Wholly clear: the surface's own light goes, and even a black tint hides nothing.
        let (c, below) = seen(FLAG_NO_REFRACTION);
        assert!((c - below).length() < 0.02, "{c} {below}");
        let (c, below) = seen(0);
        assert!((c - below).length() > 0.1, "{c} {below}");
    }

    #[test]
    fn dense_insides_dim_a_ray_and_some_tints_set_in_with_distance() {
        let mut m = Material {
            refraction: 1.5,
            volume_color: vybe_formats::Rgb([0.0, 0.5, 1.0]),
            ..Default::default()
        };
        let floor = (-1.0f32).exp();
        let near = |m: &Material, units: f32| Medium::inside(m, 1.5).over(units * BRYCE_UNIT);
        assert!((near(&m, 10.0).0 - (1.0 - (1.0 - floor) * 0.2)).abs() < 1e-5);
        assert_eq!(near(&m, 1000.0).0, floor);
        assert_eq!(Medium::inside(&m, 1.5).over(f32::MAX).0, floor);
        // A glowing or blended surface isn't dense.
        m.flags = FLAG_FUZZY;
        assert_eq!(near(&m, 10.0).0, 1.0);
        m.flags = FLAG_TINT_BY_DISTANCE;
        assert_eq!(near(&m, 0.0).1, Vec3::ONE);
        assert_eq!(near(&m, 100.0).1, Vec3::new(0.0, 0.5, 1.0));
        assert_eq!(Medium::AIR.over(f32::MAX), (1.0, Vec3::ONE));
    }

    #[test]
    fn a_see_through_ground_plane_is_crossed_only_once() {
        use vybe_core::plane::PlaneKind;
        use vybe_core::scene::Object;
        let mut glass = Object::plane(PlaneKind::Ground);
        let m = &mut glass.material.material;
        m.diffusion.value = 0.0;
        m.ambience.value = 0.0;
        m.specularity.value = 0.0;
        m.reflection.value = 0.0;
        m.transparency.value = 0.5;
        m.refraction = 1.0;
        m.transparent_color.color = vybe_formats::Rgb([1.0; 3]);
        let rs = with(vec![glass]);
        let settings = Settings::default();
        let dir = Vec3::new(0.6, -0.8, 0.0);
        let from = Vec3::new(30.0, 40.0, 20.0);
        // Half of what's below shows through: meeting the plane again would halve it again.
        let seen = rs.trace(from, dir, &settings, 0, Vec3::ONE, Medium::AIR);
        let below = rs.background.color(Vec3::new(60.0, 0.0, 20.0), dir);
        assert!((seen - below * 0.5).length() < 0.02, "{seen} {below}");
        // Likewise for the light from a lamp under the ground.
        let (_, amount) = rs.shadow(Vec3::new(0.0, 20.0, 0.0), -Vec3::Y, 50.0, &settings);
        assert!((amount - 0.5).abs() < 1e-5, "{amount}");
    }

    #[test]
    fn a_ray_starting_just_under_the_ground_still_meets_it() {
        use std::sync::Arc;
        let scene = RenderScene::new(
            &vybe_core::scene::Scene::default(),
            &|_, _| None,
            Arc::new(vybe_materials::Tables::fallback()),
        );
        let h = scene.hit(Vec3::new(5.0, -1e-5, 0.0), -Vec3::Y).unwrap();
        assert_eq!(h.t, 0.0);
        // Well below it, looking down, there's nothing.
        assert!(scene.hit(Vec3::new(5.0, -1.0, 0.0), -Vec3::Y).is_none());
        // From above, the usual distance.
        assert_eq!(
            scene.hit(Vec3::new(0.0, 2.0, 0.0), -Vec3::Y).unwrap().t,
            2.0
        );
    }

    #[test]
    fn a_face_resting_on_the_ground_is_met_rather_than_the_ground() {
        use vybe_core::mesh::Primitive;
        use vybe_core::scene::{Object, Source};
        let mut cube = Object::new("glass", Primitive::Cube.mesh(), 10.0);
        cube.source = Source::Primitive(Primitive::Cube);
        cube.position.y = 10.0;
        let scene = with(vec![cube]);
        // From inside, down to the face that shares the ground's place: every ray must leave
        // through it, or the picture speckles.
        let from = Vec3::new(1.3, 7.7, -2.1);
        for i in 0..50 {
            for j in 0..50 {
                let to = Vec3::new(i as f32 * 0.37 - 9.1, 0.0, j as f32 * 0.37 - 9.1);
                let h = scene.hit(from, (to - from).normalize()).unwrap();
                assert!(h.object.is_some(), "ground through the face at {to}");
            }
        }
        // Beside the cube there's still ground.
        let h = scene.hit(Vec3::new(30.0, 5.0, 0.0), -Vec3::Y).unwrap();
        assert!(h.object.is_none());
    }

    #[test]
    fn planes_are_met_exactly_and_water_is_passed_through() {
        let at = |y: f32| Vec3::new(3.0, y, -7.0);
        assert_eq!(
            plane_hit(at(10.0), -Vec3::Y, 4.0, f32::MAX, false),
            Some(6.0)
        );
        assert_eq!(plane_hit(at(0.0), Vec3::Y, 4.0, f32::MAX, false), Some(4.0));
        // Beyond the nearest hit so far, parallel, or heading away: no.
        assert_eq!(plane_hit(at(10.0), -Vec3::Y, 4.0, 5.0, false), None);
        assert_eq!(plane_hit(at(10.0), Vec3::X, 4.0, f32::MAX, false), None);
        assert_eq!(plane_hit(at(10.0), Vec3::Y, 4.0, f32::MAX, false), None);
        // A ray that has just gone down through water doesn't meet it again...
        let under = at(4.0 - 1e-4);
        assert_eq!(plane_hit(under, -Vec3::Y, 4.0, f32::MAX, false), None);
        // ...but one leaving an object that rests on a ground plane does, heading down.
        assert_eq!(plane_hit(under, -Vec3::Y, 4.0, f32::MAX, true), Some(0.0));
        assert_eq!(plane_hit(under, Vec3::Y, 4.0, f32::MAX, true), None);
    }

    fn with(objects: Vec<vybe_core::scene::Object>) -> RenderScene {
        let mut s = vybe_core::scene::Scene::default();
        for o in objects {
            s.add(o);
        }
        RenderScene::new(
            &s,
            &|_, _| None,
            Arc::new(vybe_materials::Tables::fallback()),
        )
    }

    #[test]
    fn a_ground_plane_replaces_the_default_ground() {
        use vybe_core::plane::PlaneKind;
        use vybe_core::scene::Object;
        let mut g = Object::plane(PlaneKind::Ground);
        g.position.y = 5.0;
        let rs = with(vec![g.clone()]);
        assert!(rs.ground.is_none());
        let h = rs.hit(Vec3::new(1.0, 10.0, 2.0), -Vec3::Y).unwrap();
        assert!((h.t - 5.0).abs() < 1e-5, "{}", h.t);
        assert!(h.object.is_some(), "the plane, with its material");
        // Below it there's nothing more: the default ground is gone.
        assert!(rs.hit(Vec3::new(1.0, 4.0, 2.0), -Vec3::Y).is_none());
        // Hidden, it neither hides the default ground nor gets hit.
        g.visible = false;
        let rs = with(vec![g]);
        assert!(rs.ground.is_some() && rs.planes.is_empty());
        // Water doesn't replace the ground: both are there.
        let rs = with(vec![Object::plane(PlaneKind::Water)]);
        assert!(rs.ground.is_some() && rs.planes.len() == 1);
    }

    #[test]
    fn a_cloud_plane_lets_some_sun_through() {
        use vybe_core::plane::PlaneKind;
        use vybe_core::scene::Object;
        let s = Settings::default();
        let open = with(vec![]);
        let sun = open.lighting.sun_dir;
        let p = Vec3::new(0.0, 1e-3, 0.0);
        assert_eq!(open.shadow(p, sun, f32::MAX, &s).1, 1.0);
        let cloudy = with(vec![Object::plane(PlaneKind::Cloud)]);
        let (_, through) = cloudy.shadow(p, sun, f32::MAX, &s);
        assert!(through > 0.0 && through < 1.0, "{through}");
        // An opaque plane overhead blocks it all.
        let mut lid = Object::plane(PlaneKind::Cloud);
        lid.material.material.transparency.value = 0.0;
        assert_eq!(with(vec![lid]).shadow(p, sun, f32::MAX, &s).1, 0.0);
    }

    #[test]
    fn shadows_stop_at_the_light() {
        use vybe_core::plane::PlaneKind;
        use vybe_core::scene::Object;
        let s = Settings::default();
        let mut lid = Object::plane(PlaneKind::Cloud);
        lid.position.y = 50.0;
        lid.material.material.transparency.value = 0.0;
        let rs = with(vec![lid]);
        let p = Vec3::new(0.0, 1e-3, 0.0);
        // An opaque plane at 50 shadows a light at 80, but not one at 20 below it.
        assert_eq!(rs.shadow(p, Vec3::Y, 80.0, &s).1, 0.0);
        assert_eq!(rs.shadow(p, Vec3::Y, 20.0, &s).1, 1.0);
    }

    #[test]
    fn refraction_follows_snell() {
        let n = Vec3::Y;
        let d = Vec3::new(1.0, -1.0, 0.0).normalize();
        // Same index: straight on.
        assert!((refract(d, n, 1.0) - d).length() < 1e-6);
        // Into glass the ray bends towards the normal: sin θt = sin θi / 1.5.
        let t = refract(d, n, 1.0 / 1.5);
        let sin_t = t.x;
        assert!((sin_t - (0.5f32.sqrt() / 1.5)).abs() < 1e-5, "{t}");
        // Out of glass past the critical angle: straight on, as Bryce does.
        let g = Vec3::new(0.9, -0.1, 0.0).normalize();
        assert_eq!(refract(g, n, 1.5), g);
    }

    #[test]
    fn a_plane_does_not_shadow_the_light_coming_through_it() {
        // A half-clear sheet seen from below with the light above it.
        let mut sheet = vybe_core::scene::Object::plane(vybe_core::plane::PlaneKind::Cloud);
        sheet.position.y = 50.0;
        sheet.material.material.transparency.value = 0.5;
        let mut scene = vybe_core::scene::Scene::default();
        scene.add(sheet);
        let tables = std::sync::Arc::new(vybe_materials::Tables::fallback());
        let rs = RenderScene::new(&scene, &|_, _| None, tables);
        let seen = |shadows: bool| {
            let settings = Settings {
                shadows,
                ..Settings::default()
            };
            rs.primary(Vec3::Y * 10.0, Vec3::Y, &settings)
        };
        assert!(rs.lighting.sun_dir.y > 0.0);
        let (with, without) = (seen(true), seen(false));
        assert!((with - without).length() < 1e-5, "{with} {without}");
    }

    #[test]
    fn a_solid_lit_through_itself_is_shadowed_by_its_far_wall_only() {
        use vybe_core::mesh::Primitive;
        // A half-clear ball, seen with the sun straight behind it.
        let mut ball = vybe_core::scene::Object::new("ball", Primitive::Sphere.mesh(), 10.0);
        ball.source = vybe_core::scene::Source::Primitive(Primitive::Sphere);
        ball.position.y = 200.0;
        let m = &mut ball.material.material;
        m.transparency.value = 0.5;
        m.transparent_color.color = vybe_formats::Rgb([1.0; 3]);
        m.refraction = 1.0;
        m.ambience.value = 0.0;
        m.specularity.value = 0.0;
        let centre = ball.position;
        let tables = std::sync::Arc::new(vybe_materials::Tables::fallback());
        let seen = |diffusion: f32, shadows: bool| {
            let mut ball = ball.clone();
            ball.material.material.diffusion.value = diffusion;
            let mut scene = vybe_core::scene::Scene::default();
            scene.add(ball);
            let rs = RenderScene::new(&scene, &|_, _| None, tables.clone());
            let sun = rs.lighting.sun_dir;
            let settings = Settings {
                shadows,
                ..Settings::default()
            };
            (
                rs.primary(centre - sun * 100.0, sun, &settings),
                rs.lighting.shadow_intensity,
            )
        };
        let (behind, k) = seen(0.0, true);
        let (with, without) = (seen(1.0, true).0 - behind, seen(1.0, false).0 - behind);
        // The near wall's light crosses the far wall once: half, plus what a shadow lets
        // by anyway. The far wall, seen from inside, has nothing between it and the sun.
        let near = 0.5 + (1.0 - k) * 0.5;
        let expected = without * (near + 0.5) / 1.5;
        assert!(k > 0.0 && without.max_element() > 0.01, "{k} {without}");
        assert!(
            (with - expected).length() < 0.01 * without.length(),
            "{with} {expected}"
        );
    }

    #[test]
    fn a_bump_never_sends_the_mirrored_ray_under_the_surface() {
        let base = Vec3::Y;
        let d = Vec3::new(1.0, -0.2, 0.0).normalize();
        let flat = Vec3::new(d.x, -d.y, 0.0);
        // A gentle bump tips the mirror; a steep one would send it below, so it's ignored.
        let gentle = Vec3::new(-0.1, 1.0, 0.0).normalize();
        assert!(mirrored(d, gentle, base).distance(flat) > 0.1);
        assert!(mirrored(d, gentle, base).y > 0.0);
        let steep = Vec3::new(0.6, 0.8, 0.0);
        assert!((d - 2.0 * steep.dot(d) * steep).y < 0.0);
        assert!((mirrored(d, steep, base) - flat).length() < 1e-6);
    }

    #[test]
    fn a_bump_never_bends_the_ray_back_to_the_viewers_side() {
        let base = Vec3::Y;
        // A grazing ray into glass, bumped so far that it would leave again.
        let d = Vec3::new(1.0, -0.1, 0.0).normalize();
        let steep = Vec3::new(-0.6, -0.8, 0.0);
        assert!(refract(d, steep, 1.0 / 1.5).y > 0.0);
        assert_eq!(bent(d, steep, base, 1.0 / 1.5), refract(d, base, 1.0 / 1.5));
        // Without a bump nothing changes.
        assert_eq!(bent(d, base, base, 1.0 / 1.5), refract(d, base, 1.0 / 1.5));
    }
}
