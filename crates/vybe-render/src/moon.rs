//! The moon opposite a set sun, and the coloured rings around the sun and moon, as Bryce's sky
//! routine (@0x5913c0) draws them (docs/formats/sky.md). Directions here are vybe3d's (z
//! towards the viewer); the moon's surface coordinates are worked out in Bryce's.

use std::sync::Arc;

use glam::Vec3;
use vybe_core::scene::SceneSky;
use vybe_formats::preview::Preview;
use vybe_formats::sky::{flag, hls};

/// The moon's angular radius for each of the sun's.
const RADIUS_PER_SUN: f32 = 1.8 / 1.22;
/// The halo around the moon: how tightly it hugs it, and what it adds beyond the moon's colour.
const HALO_EXPONENT: f32 = 120.0;
const HALO_LIFT: Vec3 = Vec3::new(0.054_688, 0.066_406, 0.125);
/// How fast a bright sky washes the moon's halo and rings out.
const SKY_WASH: f32 = 10.0;
/// What the disc adds to the sky behind it.
const DISC_LIFT: f32 = 0.305_18;
/// The picture's brightness: `(byte − 28) × 0.55 + 148.3`, over 255.
const PICTURE: (f32, f32, f32) = (28.0, 0.55, 148.3);
/// The picture's disc spans this much either side of its middle.
const PICTURE_SPAN: f32 = 0.49;
/// How fast a phase other than full dims the halo.
const PHASE_DIMMING: f32 = 5.770_78;

/// The two rings: angle from the middle in degrees, and strength.
const PRIMARY: (f32, f32) = (22.0, 0.9);
const SECONDARY: (f32, f32) = (46.0, 0.06);
/// A ring's width splits into these shares inside and outside its angle.
const RING_SPLIT: (f32, f32) = (0.2, 0.8);
/// How far the rainbow is washed out towards the light it surrounds.
const RING_PALE: f32 = 0.95;

/// Rainbow rings around a light.
#[derive(Debug, Clone, Copy)]
pub struct Rings {
    pub intensity: f32,
    /// The primary and secondary widths, in degrees.
    pub widths: [Option<f32>; 2],
}

impl Rings {
    pub fn new(sky: &SceneSky) -> Option<Self> {
        let s = &sky.sky;
        s.has(flag::RINGS).then(|| Self {
            intensity: s.ring_intensity as f32,
            widths: [
                Some(s.ring_primary_width as f32),
                s.has(flag::SECOND_RING)
                    .then_some(s.ring_secondary_width as f32),
            ],
        })
    }

    /// `c` with the rings drawn over it, `cos` being the cosine of the angle from the light,
    /// `light` its colour and `strength` how much of it shows.
    pub fn over(&self, mut c: Vec3, cos: f32, light: Vec3, strength: f32) -> Vec3 {
        for ((angle, weight), width) in [PRIMARY, SECONDARY].into_iter().zip(self.widths) {
            let Some(width) = width else { continue };
            let outer = (angle - width * RING_SPLIT.0).to_radians().cos();
            let mid = angle.to_radians().cos();
            let inner = (angle + width * RING_SPLIT.1).to_radians().cos();
            if !(cos > inner && cos < outer) {
                continue;
            }
            let edge = if cos >= mid { outer } else { inner };
            let fall = 1.0 - ((cos - mid) / (edge - mid)).abs();
            let hue = f64::from((cos - inner) / (outer - inner));
            let rainbow = Vec3::from_array(hls(hue, 0.5, 0.5).0);
            let color = rainbow.lerp(light, RING_PALE);
            c = c.lerp(color, fall * self.intensity * weight * strength);
        }
        c
    }
}

/// How the moon is lit when the sky gives it a phase.
#[derive(Debug, Clone, Copy)]
struct Phase {
    /// The direction the light comes from, in the disc's frame (x right, y up, z away).
    light: Vec3,
    ambient: f32,
    hardness: f32,
}

#[derive(Debug, Clone)]
pub struct Moon {
    dir: Vec3,
    color: Vec3,
    /// How much of the halo and rings shows.
    strength: f32,
    cos_radius: f32,
    tan_radius: f32,
    textured: bool,
    phase: Option<Phase>,
    rings: Option<Rings>,
    /// The horizon's glow, which tints the disc low in the sky.
    glow: Vec3,
    pub picture: Option<Arc<Preview>>,
}

impl Moon {
    /// The moon of `sky`, when its sun is down. `zenith` and `horizon` are the sky's colours.
    pub fn new(sky: &SceneSky, zenith: Vec3, horizon: Vec3) -> Option<Self> {
        let s = &sky.sky;
        let sun = sky.sun_dir();
        if sun.y >= 0.0 {
            return None;
        }
        let e = sun.y;
        let radius = s.sun_radius(f64::from(e)) as f32 * RADIUS_PER_SUN;
        let mut strength = (-SKY_WASH * zenith.max_element()).exp();
        let phase = s.has(flag::MOON_PHASE).then(|| {
            let angle = s.moon_phase_angle as f32;
            let ambient = s.moon_phase_es as f32;
            let from_full = if angle > 180.0 { 360.0 - angle } else { angle };
            let dimmed = strength * (-PHASE_DIMMING * from_full / 180.0).exp2();
            strength = dimmed.max(ambient * strength);
            let (sa, ca) = angle.to_radians().sin_cos();
            let (sb, cb) = (s.moon_phase_ta as f32).to_radians().sin_cos();
            Phase {
                light: Vec3::new(-cb * sa, -sb * sa, -ca),
                ambient,
                hardness: s.moon_phase_hardness as f32,
            }
        });
        Some(Self {
            dir: -sun,
            color: Vec3::new(0.5, 0.5, 0.625) * -e,
            strength,
            cos_radius: radius.cos(),
            tan_radius: radius.tan(),
            textured: s.has(flag::MOON_PICTURE),
            phase,
            rings: Rings::new(sky),
            glow: horizon,
            picture: None,
        })
    }

    /// The sky `c` along `d` with the moon, its halo and its rings over it.
    pub fn over(&self, mut c: Vec3, d: Vec3) -> Vec3 {
        let cos = d.dot(self.dir);
        if let Some(rings) = &self.rings {
            c = rings.over(c, cos, self.color, self.strength);
        }
        let near = ((cos + 1.0) / 2.0).clamp(0.0, 1.0);
        c += (self.color + HALO_LIFT) * (near.powf(HALO_EXPONENT) * self.strength);
        if cos < self.cos_radius {
            return c;
        }
        let at = self.place(d);
        let lit = self.phase.map_or(1.0, |p| {
            // The point of a ball facing the viewer that shows at `at`.
            let z = -(at.length().min(1.0) * std::f32::consts::FRAC_PI_2).cos();
            let normal = at.extend(z).normalize_or(Vec3::NEG_Z);
            let lit = normal.dot(p.light).max(0.0).powf(p.hardness);
            (1.0 - p.ambient) * lit + p.ambient
        });
        let face = match self.picture.as_deref().filter(|_| self.textured) {
            Some(picture) => {
                let tint = Vec3::ONE.lerp(self.glow, d.y.abs().powf(1.5));
                let uv = at * PICTURE_SPAN + 0.5;
                let texel = sample(picture, uv.x, 1.0 - uv.y) * 255.0;
                let shade = ((texel - PICTURE.0) * PICTURE.1 + PICTURE.2) / 255.0;
                (c + tint * DISC_LIFT) * shade
            }
            None => c + DISC_LIFT,
        };
        c.lerp(face, lit)
    }

    /// Where `d` falls on the disc: −1 to 1 rightwards and upwards.
    fn place(&self, d: Vec3) -> glam::Vec2 {
        // Bryce's frame has z the other way.
        let m = self.dir * Vec3::new(1.0, 1.0, -1.0);
        let p = d * Vec3::new(1.0, 1.0, -1.0) / d.dot(self.dir);
        let (mut x, mut y) = (p.x, p.y);
        let s = m.y.hypot(m.z);
        if s > 1e-7 {
            let (cos, sin) = (m.z / s, m.y / s);
            let along = sin * p.y + cos * p.z;
            y = cos * p.y - sin * p.z;
            x = s * p.x - m.x * along;
        }
        glam::Vec2::new(x, y) / self.tan_radius
    }
}

/// The picture at `(u, v)` (0 to 1, from the top left), between its four nearest pixels.
fn sample(picture: &Preview, u: f32, v: f32) -> Vec3 {
    let (w, h) = (picture.width, picture.height);
    if w == 0 || h == 0 || picture.rgb.len() < w * h {
        return Vec3::ZERO;
    }
    let x = (u.clamp(0.0, 1.0) * (w - 1) as f32).max(0.0);
    let y = (v.clamp(0.0, 1.0) * (h - 1) as f32).max(0.0);
    let at = |x: usize, y: usize| {
        let p = picture.rgb[y.min(h - 1) * w + x.min(w - 1)];
        Vec3::new(p[0].into(), p[1].into(), p[2].into()) / 255.0
    };
    let (i, j) = (x as usize, y as usize);
    let top = at(i, j).lerp(at(i + 1, j), x.fract());
    let bottom = at(i, j + 1).lerp(at(i + 1, j + 1), x.fract());
    top.lerp(bottom, y.fract())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_formats::sky::{Sky, SunLight};

    fn moon(dir: Vec3, picture: Option<Preview>) -> Moon {
        let radius = 0.1f32;
        Moon {
            dir: dir.normalize(),
            color: Vec3::splat(0.1),
            strength: 0.0,
            cos_radius: radius.cos(),
            tan_radius: radius.tan(),
            textured: true,
            phase: None,
            rings: None,
            glow: Vec3::ONE,
            picture: picture.map(Arc::new),
        }
    }

    /// Black on the left, white on the right.
    fn halves() -> Preview {
        Preview {
            width: 2,
            height: 1,
            rgb: vec![[0; 3], [255; 3]],
            mask: vec![255; 2],
        }
    }

    #[test]
    fn the_disc_brightens_the_sky_only_inside_it() {
        let m = moon(Vec3::new(0.2, 0.3, -1.0), None);
        let sky = Vec3::splat(0.2);
        assert_eq!(m.over(sky, -m.dir), sky);
        assert!((m.over(sky, m.dir) - (sky + DISC_LIFT)).length() < 1e-5);
        assert_eq!(m.over(sky, (m.dir + Vec3::X * 0.2).normalize()), sky);
    }

    #[test]
    fn the_picture_is_the_right_way_round() {
        let m = moon(Vec3::NEG_Z, Some(halves()));
        let sky = Vec3::splat(0.2);
        let right = m.over(sky, Vec3::new(0.08, 0.0, -1.0).normalize());
        let left = m.over(sky, Vec3::new(-0.08, 0.0, -1.0).normalize());
        assert!(right.x > left.x + 0.2, "{left} {right}");
        let up = m.place(Vec3::new(0.0, 0.05, -1.0).normalize());
        assert!(up.y > 0.4 && up.x.abs() < 1e-4, "{up}");
    }

    #[test]
    fn a_damaged_picture_is_black_not_a_crash() {
        let mut broken = halves();
        broken.rgb.clear();
        assert_eq!(sample(&broken, 0.5, 0.5), Vec3::ZERO);
        assert_eq!(sample(&halves(), 7.0, -3.0), Vec3::ONE);
    }

    #[test]
    fn rings_colour_only_their_own_angles() {
        let rings = Rings {
            intensity: 1.0,
            widths: [Some(4.0), None],
        };
        let sky = Vec3::ZERO;
        let at = |deg: f32| rings.over(sky, deg.to_radians().cos(), Vec3::ONE, 1.0);
        assert!(at(22.0).min_element() > 0.7);
        assert_eq!(at(10.0), sky);
        assert_eq!(at(46.0), sky);
        assert_eq!(rings.over(sky, f32::NAN, Vec3::ONE, 1.0), sky);
    }

    #[test]
    fn there_is_a_moon_only_once_the_sun_is_down() {
        let mut sky = SceneSky {
            preset: None,
            sky: Sky::default(),
            sun: SunLight::default(),
            clouds: [None, None],
            origin: None,
        };
        sky.sun.direction = [0.0, 0.5, 0.5];
        assert!(Moon::new(&sky, Vec3::ZERO, Vec3::ONE).is_none());
        sky.sun.direction = [0.0, -0.5, 0.5];
        let m = Moon::new(&sky, Vec3::ZERO, Vec3::ONE).unwrap();
        assert!(m.dir.y > 0.0);
    }
}
