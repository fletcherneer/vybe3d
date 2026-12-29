//! Volumes: a material in one of these modes fills its object instead of covering it with a
//! surface. Clouds are matter (Bryce @0x5e7ce0); light beams are whatever the lamps light up
//! inside (@0x5e9f20). `docs/formats/shading.md` "Volumes".

use glam::Vec3;
use vybe_core::mesh::Primitive;
use vybe_formats::material::TextureRef;
use vybe_materials::Sample;

use crate::scene::{RenderObject, RenderScene};
use crate::shade::Settings;
use crate::surface::{FLAG_ADDITIVE, FLAG_TEXTURED, Surface, Textures};

/// Material flag: the object is a cloud volume (clouds, fire, smoke).
pub const FLAG_VOLUME: u32 = 0x100;
/// Material flag: a light volume, showing the beams of the lamps and the sun inside it.
pub const FLAG_BEAMS: u32 = 0x400;

/// A step's brightness in a light volume, per unit of light reaching it: from the sun, and
/// from a lamp.
const SUN_BEAM: f32 = 0.02;
const LAMP_BEAM: f32 = 0.09;
/// Like [`DENSITY_PER_RADIUS`], for light volumes.
const BEAM_DENSITY_PER_RADIUS: f32 = 10.0;

/// How the edge setting shapes the fade at the surface: the rate is e^(6·(1−edge)) + 5.
const EDGE_RATE: f32 = 6.0;
const EDGE_FLOOR: f32 = 5.0;
/// The quality setting's step, in object radii: 0.001 + 0.999·e^(8·log₁₀ quality).
const MIN_STEP: f32 = 0.001;
const STEP_CURVE: f32 = 8.0;
/// Samples along one ray, at least and at most. Bryce has no lower limit; a coarse step leaves
/// bands in a small picture.
const SAMPLES: (f32, f32) = (24.0, 192.0);
/// A step's opacity is 1 − (1 − a)^(length × this), with the length in object radii.
const DENSITY_PER_RADIUS: f32 = 20.0;
/// The march stops once the matter is this opaque.
const SOLID: f32 = 0.999;

/// What a ray meets on its way through a volume: the colour its samples add up to (already
/// weighted by how much each hides), and how much it hides in all. Bryce doesn't light it.
pub(crate) struct Matter {
    pub color: Vec3,
    pub alpha: f32,
}

impl Matter {
    /// Laid over `behind` as Bryce does it (@0x5e3f40): the opacity counts again on top of the
    /// weighted colour, so thin matter is darker than its material. An `additive` one only
    /// brightens what's behind.
    pub fn over(&self, behind: Vec3, additive: bool) -> Vec3 {
        if additive {
            behind + self.color * self.alpha
        } else {
            behind.lerp(self.color, self.alpha)
        }
    }
}

fn step(quality: f32) -> f32 {
    MIN_STEP + (1.0 - MIN_STEP) * (STEP_CURVE * quality.clamp(1e-10, 1.0).log10()).exp()
}

/// How much of its opacity matter keeps `depth` inside the object's surface.
fn edge_fade(edge: f32, depth: f32) -> f32 {
    let rate = (EDGE_RATE * (1.0 - edge.clamp(0.0, 3.0))).exp() + EDGE_FLOOR;
    1.0 - (-rate * depth.max(0.0)).exp()
}

/// How far inside `shape` the point `q` is, where `q` runs −1..1 over the object's bounds.
fn depth(shape: Option<Primitive>, q: Vec3) -> f32 {
    let round = (q.x * q.x + q.z * q.z).sqrt();
    let side = |v: f32| 1.0 - v.abs();
    match shape {
        Some(Primitive::Sphere) => 1.0 - q.length(),
        Some(Primitive::Cylinder) => (1.0 - round).min(side(q.y)),
        // A cone or pyramid narrows to its apex at the top.
        Some(Primitive::Cone) => ((1.0 - q.y) * 0.5 - round).min(side(q.y)),
        Some(Primitive::Pyramid) => ((1.0 - q.y) * 0.5 - q.x.abs().max(q.z.abs())).min(side(q.y)),
        _ => side(q.x).min(side(q.y)).min(side(q.z)),
    }
}

impl RenderScene {
    /// The matter from `entry` along unit `dir` for `length`, inside `object`.
    pub(crate) fn matter(
        &self,
        object: &RenderObject,
        entry: Vec3,
        dir: Vec3,
        length: f32,
        settings: &Settings,
    ) -> Matter {
        let m = &object.material;
        let beams = m.flags & FLAG_BEAMS != 0;
        let textured = settings.textures && m.flags & FLAG_TEXTURED != 0;
        let centre = (object.local_min + object.local_max) * 0.5;
        let half = ((object.local_max - object.local_min) * 0.5).max(Vec3::splat(1e-6));
        let inside = |p: Vec3| (object.to_object.transform_point3(p) - centre) / half;
        let span = (inside(entry + dir * length) - inside(entry)).length();
        let count = (span / step(m.volume_quality))
            .clamp(SAMPLES.0, SAMPLES.1)
            .ceil();
        let dt = span / count;

        let plain = Surface::from_material(m).diffuse;
        let (mut color, mut alpha) = (Vec3::ZERO, 0.0f32);
        for i in 0..count as u32 {
            let p = entry + dir * (length * (i as f32 + 0.5) / count);
            let fade = edge_fade(m.volume_edge, depth(object.shape, inside(p)));
            if fade <= 0.0 {
                continue;
            }
            let samples = if textured {
                self.sample_textures(object, p, Vec3::Y)
            } else {
                Vec::new()
            };
            let lookup = |r: TextureRef| -> Option<Sample> {
                samples.iter().find(|(t, _)| *t == r).map(|(_, s)| *s)
            };
            let tex = Textures {
                sample: &lookup,
                height: 0.0,
            };
            let mut a = tex.opacity(m) * fade;
            if a <= 0.0 {
                continue;
            }
            a = a.powf(m.volume_sharpness.max(0.0)).min(1.0);
            let diffuse = if textured {
                Surface::textured(m, &tex).0.diffuse
            } else {
                plain
            };
            let (diffuse, a, rate) = if beams {
                let (tint, lit) = self.lit(p, settings);
                (diffuse * tint, (lit * a).min(1.0), BEAM_DENSITY_PER_RADIUS)
            } else {
                (diffuse, a, DENSITY_PER_RADIUS)
            };
            let w = (1.0 - alpha) * (1.0 - (1.0 - a).powf(dt * rate));
            color += diffuse * w;
            alpha += w;
            if alpha > SOLID {
                alpha = 1.0;
                break;
            }
        }
        Matter { color, alpha }
    }

    /// What the sun and the visible lamps bring to a point in a light volume: the colour they tint it
    /// (one after another, as Bryce does) and how brightly it shows.
    fn lit(&self, p: Vec3, settings: &Settings) -> (Vec3, f32) {
        let l = &self.lighting;
        let sun = (
            l.sun_dir,
            l.sun_color,
            l.sun_intensity,
            f32::MAX,
            true,
            SUN_BEAM,
        );
        let lamps = self.lights.iter().filter_map(|light| {
            let (dir, color, intensity, distance) = light.beam_at(p)?;
            Some((
                dir,
                color,
                intensity,
                distance,
                light.casts_shadows,
                LAMP_BEAM,
            ))
        });
        let (mut tint, mut lit) = (Vec3::ONE, 0.0);
        for (dir, color, intensity, distance, shadows, share) in std::iter::once(sun).chain(lamps) {
            if intensity.abs() < 1e-4 {
                continue;
            }
            tint *= color;
            // What gets through counts in full here, whatever the sky's shadow strength.
            let mut amount = 1.0;
            if settings.shadows && shadows {
                let (shade, through) = self.shadow(p, dir, distance, settings);
                amount = through;
                if through > 0.0 {
                    tint *= shade;
                }
            }
            lit += intensity * amount * share;
        }
        (tint, lit.clamp(0.0, 1.0))
    }

    /// The volumes `origin` is inside, laid over `seen`: what a camera in a volume sees of it.
    pub(crate) fn around(&self, origin: Vec3, dir: Vec3, settings: &Settings, seen: Vec3) -> Vec3 {
        let mut c = seen;
        for object in &self.objects {
            let m = &object.material;
            if m.flags & (FLAG_VOLUME | FLAG_BEAMS) == 0 {
                continue;
            }
            let centre = (object.local_min + object.local_max) * 0.5;
            let half = ((object.local_max - object.local_min) * 0.5).max(Vec3::splat(1e-6));
            let q = (object.to_object.transform_point3(origin) - centre) / half;
            if depth(object.shape, q) <= 0.0 {
                continue;
            }
            // As far as the first thing in the way, the volume's own far side included.
            let Some(length) = self.distance(origin, dir) else {
                continue;
            };
            let matter = self.matter(object, origin, dir, length, settings);
            c = matter.over(c, m.flags & FLAG_ADDITIVE != 0);
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_core::scene::{Object, Scene, Source};

    #[test]
    fn a_higher_quality_setting_takes_longer_steps() {
        assert!((step(1.0) - 1.0).abs() < 1e-6);
        assert!(step(0.2) < 0.005);
        assert!(step(0.0) >= MIN_STEP && step(-3.0) >= MIN_STEP);
    }

    #[test]
    fn matter_fades_out_at_the_surface_and_sooner_with_a_hard_edge() {
        assert_eq!(edge_fade(1.0, 0.0), 0.0);
        assert!(edge_fade(0.0, 0.1) > 0.99);
        assert!(edge_fade(1.0, 0.1) < 0.5);
        for shape in Primitive::ALL.map(Some).into_iter().chain([None]) {
            assert!(depth(shape, Vec3::new(0.0, -0.5, 0.0)) > 0.0, "{shape:?}");
            assert!(depth(shape, Vec3::splat(1.5)) < 0.0, "{shape:?}");
        }
    }

    fn cloud(density: f32) -> RenderScene {
        let mut o = Object::new("cloud", Primitive::Sphere.mesh(), 10.0);
        o.source = Source::Primitive(Primitive::Sphere);
        o.position = Vec3::ZERO;
        let m = &mut o.material.material;
        m.flags |= FLAG_VOLUME;
        m.volume_density.value = density;
        m.volume_edge = 1.0;
        let mut scene = Scene::default();
        scene.add(o);
        scene.default_ground = false;
        RenderScene::new(
            &scene,
            &|_, _| None,
            std::sync::Arc::new(vybe_materials::Tables::fallback()),
        )
    }

    #[test]
    fn a_volume_is_thin_at_its_rim_and_thick_through_its_middle() {
        let thick = cloud(0.0);
        let object = &thick.objects[0];
        let through = |x: f32, y: f32| {
            let entry = Vec3::new(x, y, (100.0 - x * x - y * y).max(0.0).sqrt());
            thick.matter(object, entry, -Vec3::Z, 2.0 * entry.z, &Settings::default())
        };
        let (middle, rim) = (through(0.0, 0.0).alpha, through(9.8, 0.0).alpha);
        assert!(middle > 0.9 && rim < middle * 0.8, "{middle} {rim}");
        // Full base density leaves nothing there.
        let empty = cloud(1.0);
        let m = empty.matter(
            &empty.objects[0],
            Vec3::new(0.0, 0.0, 10.0),
            -Vec3::Z,
            20.0,
            &Settings::default(),
        );
        assert_eq!(m.alpha, 0.0);
    }

    #[test]
    fn a_volumes_opacity_dims_its_colour_as_well() {
        let half = Matter {
            color: Vec3::splat(0.5),
            alpha: 0.5,
        };
        // Half-opaque white matter is a quarter bright over black, not half.
        assert_eq!(half.over(Vec3::ZERO, false), Vec3::splat(0.25));
        assert_eq!(half.over(Vec3::ONE, false), Vec3::splat(0.75));
        assert_eq!(half.over(Vec3::splat(0.5), true), Vec3::splat(0.75));
        // The march hands on the weighted colour: white matter's is its opacity.
        let thin = cloud(0.5);
        let entry = Vec3::new(9.0, 0.0, 19.0f32.sqrt());
        let m = thin.matter(
            &thin.objects[0],
            entry,
            -Vec3::Z,
            2.0 * entry.z,
            &Settings {
                textures: false,
                ..Default::default()
            },
        );
        assert!(m.alpha > 0.0 && m.alpha < 1.0, "{}", m.alpha);
        let white = Surface::from_material(&thin.objects[0].material).diffuse;
        assert!((m.color - white * m.alpha).length() < 1e-4, "{}", m.color);
    }

    #[test]
    fn light_volumes_show_the_lamps_and_cast_no_shadow() {
        use glam::Mat4;
        use vybe_core::scene::{Dimming, Light, LightKind};
        let scene = |beams: bool| {
            let mut o = Object::new("haze", Primitive::Sphere.mesh(), 10.0);
            o.source = Source::Primitive(Primitive::Sphere);
            o.position = Vec3::ZERO;
            let m = &mut o.material.material;
            m.flags |= FLAG_BEAMS;
            m.volume_density.value = 0.0;
            let mut scene = Scene::default();
            scene.add(o);
            scene.default_ground = false;
            scene.lights.push(Light {
                name: "lamp".into(),
                kind: LightKind::Point,
                color: [1.0, 0.0, 0.0],
                intensity: 20.0,
                matrix: Mat4::IDENTITY,
                visible: true,
                dimming: Dimming::Linear,
                casts_shadows: true,
                glow: beams.then(Box::default),
            });
            RenderScene::new(
                &scene,
                &|_, _| None,
                std::sync::Arc::new(vybe_materials::Tables::fallback()),
            )
        };
        let settings = Settings::default();
        let march = |s: &RenderScene| {
            let entry = Vec3::new(0.0, 0.0, 10.0);
            s.matter(&s.objects[0], entry, -Vec3::Z, 20.0, &settings)
        };
        let (lit, unlit) = (march(&scene(true)), march(&scene(false)));
        // The red lamp tints and brightens the haze; a lamp that isn't visible doesn't.
        assert!(lit.color.x > unlit.color.x + 0.1, "{}", lit.color);
        assert_eq!((lit.color.y, lit.color.z), (0.0, 0.0));
        assert!(lit.alpha > unlit.alpha, "{} {}", lit.alpha, unlit.alpha);
        let s = scene(true);
        let from = Vec3::new(0.0, -30.0, 0.0);
        assert_eq!(s.shadow(from, Vec3::Y, f32::MAX, &settings).1, 1.0);
        // A camera inside sees the haze it's in; one outside gets nothing added.
        let black = Vec3::ZERO;
        let inside = s.around(Vec3::new(0.0, 0.0, 5.0), -Vec3::Z, &settings, black);
        assert!(inside.x > 0.0, "{inside}");
        let outside = s.around(Vec3::new(0.0, 0.0, 50.0), -Vec3::Z, &settings, black);
        assert_eq!(outside, black);
    }

    #[test]
    fn rays_and_shadows_go_through_a_volume() {
        let (thick, empty) = (cloud(0.0), cloud(1.0));
        let settings = crate::Settings::default();
        let look = |s: &RenderScene| {
            s.trace(
                Vec3::new(0.0, 0.0, 40.0),
                -Vec3::Z,
                &settings,
                0,
                Vec3::ONE,
                crate::shade::Medium::AIR,
            )
        };
        let sky = empty.background.color(Vec3::new(0.0, 0.0, 40.0), -Vec3::Z);
        // Nothing in it: neither face shows, and the sky comes through.
        assert!((look(&empty) - sky).length() < 0.02, "{}", look(&empty));
        assert!((look(&thick) - sky).length() > 0.1, "{}", look(&thick));
        let shade =
            |s: &RenderScene| s.shadow(Vec3::new(0.0, -30.0, 0.0), Vec3::Y, f32::MAX, &settings);
        assert_eq!(shade(&empty).1, 1.0);
        assert!(shade(&thick).1 < 0.1, "{}", shade(&thick).1);
    }
}
