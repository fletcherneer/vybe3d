//! Tracing a ray: what it hits, Bryce's lighting there, then its reflection and the light
//! coming through (`docs/formats/shading.md`).

use glam::Vec3;
use vybe_core::scene::BRYCE_UNIT;
use vybe_formats::material::{Material, TextureRef};
use vybe_materials::Sample;

use crate::bvh::Hit;
use crate::scene::{HOLE_DEPTH, RenderObject, RenderScene};
use crate::surface::{
    FLAG_ADDITIVE, FLAG_BLEND_TRANSPARENCY, FLAG_FUZZY, FLAG_NO_REFRACTION, FUZZY_COVER,
    FUZZY_FALLOFF, Surface, Textures,
};
use crate::volume::{FLAG_BEAMS, FLAG_VOLUME};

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
}

impl Medium {
    pub const AIR: Self = Self {
        index: 1.0,
        tint: Vec3::ONE,
        floor: 1.0,
        tint_by_distance: false,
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
fn face_viewer(normal: Vec3, unbumped: Vec3, view: Vec3) -> Vec3 {
    if unbumped.dot(view) < 0.0 {
        -normal
    } else {
        normal
    }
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
            let [a, b, c] = src.vertices.map(|i| i as usize);
            let m = &obj.mesh;
            let normal = |i: usize| m.normals.get(i).copied().unwrap_or(Vec3::Y);
            let local = normal(a) * (1.0 - u - v) + normal(b) * u + normal(c) * v;
            let point = origin + dir * t;
            let world = |p: Vec3| (obj.normal_matrix * p).normalize_or(Vec3::Y);
            let pos = |i: usize| m.positions.get(i).copied().unwrap_or(Vec3::ZERO);
            let geometric = world((pos(b) - pos(a)).cross(pos(c) - pos(a)));
            best = Some(SurfaceHit {
                t,
                point,
                geometric,
                shading: world(local),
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
            let left = obj.bump_left(h.t / BRYCE_UNIT);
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
        medium: Medium,
    ) -> Vec3 {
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
            let matter = self.matter(object, h.point, dir, length, settings);
            let c = matter.over(behind, object.material.flags & FLAG_ADDITIVE != 0);
            return self.background.atmosphere(c, origin, dir, h.t);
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
        let blend = (h.material.flags & FLAG_BLEND_TRANSPARENCY != 0 && settings.transparency)
            .then(|| {
                let t = std::mem::take(&mut s.transparency).clamp(0.0, 1.0);
                let entering = h.geometric.dot(dir) < 0.0;
                let inside = if entering {
                    Medium::inside(h.material, medium.index)
                } else {
                    Medium::AIR
                };
                let from = h.point - outward * clearance(&h);
                let behind = if depth < settings.max_depth {
                    self.trace(from, dir, settings, depth + 1, weight, inside)
                } else {
                    self.background.color(from, dir)
                };
                (t, behind, entering)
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
        c += self.light(&s, h.point + outward * eps, n, view, settings);
        let u = n.dot(view).abs();
        if depth < settings.max_depth {
            if settings.reflections {
                let (tint, amount) = s.reflection_at(u);
                let w = tint * amount;
                if (w * weight).element_sum() / 3.0 > MIN_WEIGHT {
                    let r = dir - 2.0 * n.dot(dir) * n;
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
                        refract(dir, n, ratio)
                    } else {
                        dir
                    };
                    // Total internal reflection sends the ray back to this side.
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
        if let Some((t, behind, _)) = blend {
            c = c.lerp(behind, t);
        }
        if h.material.flags & FLAG_FUZZY != 0 && depth < settings.max_depth {
            let cover = FUZZY_COVER * u.min(1.0).powi(FUZZY_FALLOFF);
            let from = h.point - outward * clearance(&h);
            let behind = self.trace(from, dir, settings, depth + 1, weight, medium);
            c = behind.lerp(c, cover);
        }
        let (dim, tint) = medium.over(h.t);
        c *= dim * tint;
        self.background.atmosphere(c, origin, dir, h.t)
    }

    /// Bryce's lighting at a point (@0x5e2680): the sun and the other lights, then ambient and
    /// sky light. `n` faces the viewer, `v` points to it; `p` is already lifted off the surface.
    fn light(&self, s: &Surface, p: Vec3, n: Vec3, v: Vec3, settings: &Settings) -> Vec3 {
        let l = &self.lighting;
        let mut c = Vec3::ZERO;
        if s.diffusion > 0.0 || s.specularity > 0.0 {
            for (dir, color, intensity, distance, shadows) in self.lights_at(p) {
                let settings = Settings {
                    shadows: settings.shadows && shadows,
                    ..*settings
                };
                c += self.light_from(s, p, n, v, &settings, dir, color, intensity, distance);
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
            let (dir, color, intensity, distance) = light.at(p)?;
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
                    let matter = self.matter(object, h.point, dir, length, settings);
                    amount *= 1.0 - matter.alpha;
                    if amount <= 0.0 {
                        return (Vec3::ZERO, 0.0);
                    }
                }
                origin = beyond;
                continue;
            }
            let (s, n) = self.surface(&h, settings);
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
            // Straight up or down off the surface, however shallow the ray.
            let across = if h.geometric.dot(dir) < 0.0 {
                -h.geometric
            } else {
                h.geometric
            };
            origin = h.point + across * clearance(&h);
        }
        (color, amount)
    }
}

fn is_volume(m: &Material) -> bool {
    m.flags & (FLAG_VOLUME | FLAG_BEAMS) != 0
}

/// `d` bent through a surface with normal `n` (facing back along `d`) at index ratio
/// `ratio` = n₁/n₂; the mirror direction when the light can't get out (total internal
/// reflection).
fn refract(d: Vec3, n: Vec3, ratio: f32) -> Vec3 {
    let cos_i = -n.dot(d);
    let k = 1.0 - ratio * ratio * (1.0 - cos_i * cos_i);
    if k < 0.0 {
        return d + 2.0 * cos_i * n;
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
    fn a_fuzzy_surface_lets_some_of_whats_behind_through() {
        use vybe_core::plane::PlaneKind;
        use vybe_core::scene::Object;
        let seen = |flags: u32| {
            let mut wall = Object::plane(PlaneKind::Ground);
            let m = &mut wall.material.material;
            m.flags = flags;
            m.diffusion.value = 0.0;
            m.ambience.value = 1.0;
            m.specularity.value = 0.0;
            m.reflection.value = 0.0;
            m.transparency.value = 0.0;
            let from = Vec3::new(3.0, 4.0, 2.0);
            let dir = Vec3::new(0.6, -0.8, 0.0);
            with(vec![wall]).trace(from, dir, &Settings::default(), 0, Vec3::ONE, Medium::AIR)
        };
        assert!((seen(FLAG_FUZZY) - seen(0)).length() > 1e-3);
    }

    #[test]
    fn blend_transparency_mixes_the_solid_surface_with_whats_behind() {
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
        let (c, below, under, sky) = seen(FLAG_BLEND_TRANSPARENCY, 0.75);
        // Neither the black tint nor the refraction index plays a part.
        assert!(
            (c - solid.lerp(below, 0.75)).length() < 0.02,
            "{c} {solid} {below}"
        );
        // Seen from underneath, the surface isn't there.
        assert!((under - sky).length() < 0.02, "{under} {sky}");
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
        m.flags = FLAG_BLEND_TRANSPARENCY;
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
        // Out of glass at a steep angle: reflected.
        let g = Vec3::new(0.9, -0.1, 0.0).normalize();
        let r = refract(g, n, 1.5);
        assert!(r.y > 0.0, "{r}");
    }
}
