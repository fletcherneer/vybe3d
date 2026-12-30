//! Volumes: a material in one of these modes fills its object instead of covering it with a
//! surface. Clouds are matter (Bryce @0x5e7ce0); solids are shapes cut from a textured density
//! and lit like surfaces (@0x5e8610); light beams are whatever the lamps light up inside
//! (@0x5e9f20). `docs/formats/shading.md` "Volumes".

use glam::Vec3;
use vybe_core::mesh::Primitive;
use vybe_formats::material::TextureRef;
use vybe_materials::Sample;

use crate::scene::{RenderObject, RenderScene};
use crate::shade::{Settings, face_viewer};
use crate::surface::{FLAG_ADDITIVE, FLAG_TEXTURED, Surface, Textures};

/// Material flag: the object is a cloud volume (clouds, fire, smoke).
pub const FLAG_VOLUME: u32 = 0x100;
/// Material flag: a solid cut from a textured density, lit like a surface wherever it is.
pub const FLAG_SOLID: u32 = 0x200;
/// The material flags that march through the object instead of covering it with a surface.
pub const MARCHED: u32 = FLAG_VOLUME | FLAG_SOLID | FLAG_BEAMS;
/// How far apart, in object radii, a solid volume's density is read to find which way it
/// faces.
const NORMAL_STEP: f32 = 0.001;
/// A solid volume's step counts this many times per object radius (@0x5e8610).
const SOLID_PER_RADIUS: f32 = 40.0;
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
/// A step's opacity is 1 − (1 − a)^(length × this), with the length in object radii.
const DENSITY_PER_RADIUS: f32 = 20.0;
/// A limit on the samples along one ray, far beyond what any setting asks for.
const MAX_STEPS: usize = 4096;
/// The march stops once the matter is this opaque.
const SOLID: f32 = 0.999;

/// What a ray meets on its way through a volume: the colour its samples add up to (already
/// weighted by how much each hides), and how much it hides in all. Only solids and light
/// volumes are lit.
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

/// Where Bryce samples `span` of a ray with steps of `step`, and how long a step each sample
/// stands for (@0x5e8610): from the way in, the last one cut to end on the way out.
fn steps(span: f32, step: f32) -> impl Iterator<Item = (f32, f32)> {
    std::iter::successors(Some((0.0, step)), move |&(at, step)| {
        let step = step.min(span - at);
        (step > 0.0).then_some((at + step, step))
    })
    .take(MAX_STEPS)
}

/// How much of its opacity matter keeps `depth` inside the object's surface.
fn edge_fade(edge: f32, depth: f32) -> f32 {
    let rate = (EDGE_RATE * (1.0 - edge.clamp(0.0, 3.0))).exp() + EDGE_FLOOR;
    1.0 - (-rate * depth.max(0.0)).exp()
}

fn sample_of(samples: &[(TextureRef, Sample)], r: TextureRef) -> Option<Sample> {
    samples.iter().find(|(t, _)| *t == r).map(|(_, s)| *s)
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
        // Whether the colour is wanted: a shadow ray only needs the opacity, which also spares
        // a solid volume from lighting itself over and over.
        colored: bool,
    ) -> Matter {
        let m = &object.material;
        let beams = m.flags & FLAG_BEAMS != 0;
        let textured = settings.textures && m.flags & FLAG_TEXTURED != 0;
        let centre = (object.local_min + object.local_max) * 0.5;
        let half = ((object.local_max - object.local_min) * 0.5).max(Vec3::splat(1e-6));
        let inside = |p: Vec3| (object.to_object.transform_point3(p) - centre) / half;
        let span = (inside(entry + dir * length) - inside(entry)).length();

        let solid = m.flags & FLAG_SOLID != 0;
        // The textures at a point, and how much matter is there.
        let read = |p: Vec3| -> (Vec<(TextureRef, Sample)>, f32) {
            let fade = edge_fade(m.volume_edge, depth(object.shape, inside(p)));
            if fade <= 0.0 {
                return (Vec::new(), 0.0);
            }
            let samples = if textured {
                self.sample_textures(object, p, -dir)
            } else {
                Vec::new()
            };
            let lookup = |r: TextureRef| sample_of(&samples, r);
            let a = Textures {
                sample: &lookup,
                height: 0.0,
            }
            .opacity(m)
                * fade;
            let a = if a <= 0.0 {
                0.0
            } else {
                a.powf(m.volume_sharpness.max(0.0)).min(1.0)
            };
            (samples, a)
        };
        let surface = |samples: &[(TextureRef, Sample)]| {
            let lookup = |r: TextureRef| sample_of(samples, r);
            let tex = Textures {
                sample: &lookup,
                height: 0.0,
            };
            if textured {
                Surface::textured(m, &tex).0
            } else {
                Surface::from_material(m)
            }
        };
        let from_object = object.to_object.inverse();
        let (mut color, mut alpha) = (Vec3::ZERO, 0.0f32);
        // Sampled where Bryce samples, bands and all: presets count on them.
        for (at, dt) in steps(span, step(m.volume_quality)) {
            let p = entry + dir * (length * at / span.max(f32::MIN_POSITIVE));
            let (samples, a) = read(p);
            if a <= 0.0 {
                continue;
            }
            let (seen, a, rate) = if beams {
                let (tint, lit) = self.lit(p, settings);
                let seen = surface(&samples).diffuse * tint;
                (seen, (lit * a).min(1.0), BEAM_DENSITY_PER_RADIUS)
            } else if solid {
                let seen = if colored {
                    // Towards where the matter thins out: that's the way its surface faces.
                    // Bryce steps back along its own axes (its z runs the other way), and
                    // where the density is flat there's no normal, so no direct light.
                    let back = [Vec3::X, Vec3::Y, Vec3::NEG_Z];
                    let thinner = back.map(|axis| {
                        let by = from_object.transform_vector3(axis * half * NORMAL_STEP);
                        read(p - by).1 - a
                    });
                    let thinner = Vec3::new(thinner[0], thinner[1], -thinner[2]);
                    let n = (object.normal_matrix * (thinner / half)).normalize_or_zero();
                    // Turned to the viewer, like a surface's.
                    let n = face_viewer(n, n, -dir);
                    // Lit as something opaque: Bryce zeroes transparency and reflection.
                    let mut lit = surface(&samples);
                    lit.transparency = 0.0;
                    self.light(&lit, [p, p], n, n, -dir, settings)
                } else {
                    Vec3::ZERO
                };
                (seen, a, SOLID_PER_RADIUS)
            } else {
                (surface(&samples).diffuse, a, DENSITY_PER_RADIUS)
            };
            let w = (1.0 - alpha) * (1.0 - (1.0 - a).powf(dt * rate));
            color += seen * w;
            alpha += w;
            if alpha > SOLID {
                alpha = 1.0;
                break;
            }
        }
        Matter { color, alpha }
    }

    /// What the sun and the lamps bring to a point in a light volume: the colour they tint it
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
            let (dir, color, intensity, distance) = self.lamp(light, p)?;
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
                // A blocked lamp turns the sample black, though another lamp may still
                // make it show: the dark between beams (traced on `VLX`).
                tint *= if through > 0.0 { shade } else { Vec3::ZERO };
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
            if m.flags & MARCHED == 0 {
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
            let matter = self.matter(object, origin, dir, length, settings, true);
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
    fn a_solid_is_sampled_from_the_way_in_to_the_way_out() {
        let at: Vec<_> = steps(1.0, 0.4).collect();
        assert_eq!(
            at.iter().map(|s| s.0).collect::<Vec<_>>(),
            [0.0, 0.4, 0.8, 1.0]
        );
        assert!((at[3].1 - 0.2).abs() < 1e-6 && at[1].1 == 0.4);
        // Nothing to cross still ends.
        assert_eq!(steps(0.0, 0.4).count(), 1);
        assert_eq!(steps(1.0, 1e-9).count(), MAX_STEPS);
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
            thick.matter(
                object,
                entry,
                -Vec3::Z,
                2.0 * entry.z,
                &Settings::default(),
                true,
            )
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
            true,
        );
        assert_eq!(m.alpha, 0.0);
    }

    #[test]
    fn a_solid_volume_is_lit_and_a_cloud_is_not() {
        let entry = Vec3::new(0.0, 0.0, 10.0);
        let through = |s: &RenderScene, colored| {
            s.matter(
                &s.objects[0],
                entry,
                -Vec3::Z,
                20.0,
                &Settings::default(),
                colored,
            )
        };
        let mut solid = cloud(0.0);
        solid.objects[0].material.flags ^= FLAG_VOLUME | FLAG_SOLID;
        let cloud = cloud(0.0);
        let (lit, flat) = (through(&solid, true), through(&cloud, true));
        assert!(lit.alpha > 0.99 && flat.alpha > 0.9);
        // Lit by the sun from one side, so not the cloud's even, unlit white.
        assert!(lit.color.max_element() < flat.color.max_element() - 0.05);
        // A shadow ray wants only the opacity.
        let shadow = through(&solid, false);
        assert_eq!((shadow.alpha, shadow.color), (lit.alpha, Vec3::ZERO));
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
            true,
        );
        assert!(m.alpha > 0.0 && m.alpha < 1.0, "{}", m.alpha);
        let white = Surface::from_material(&thin.objects[0].material).diffuse;
        assert!((m.color - white * m.alpha).length() < 1e-4, "{}", m.color);
    }

    #[test]
    fn light_volumes_show_every_lamp_that_is_on_and_cast_no_shadow() {
        use glam::Mat4;
        use vybe_core::scene::{Dimming, Light, LightKind};
        let scene = |on: bool| {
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
                visible: on,
                dimming: Dimming::Linear,
                casts_shadows: true,
                // Not a visible lamp: there's no ball to see, but it lights the volume.
                glow: None,
                gel: None,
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
            s.matter(&s.objects[0], entry, -Vec3::Z, 20.0, &settings, true)
        };
        let (lit, unlit) = (march(&scene(true)), march(&scene(false)));
        // The red lamp tints and brightens the haze; switched off it doesn't.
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
    fn a_blocked_lamp_turns_a_light_volume_black() {
        use glam::Mat4;
        use vybe_core::scene::{Dimming, Light, LightKind};
        let lamp = |x: f32| Light {
            name: "lamp".into(),
            kind: LightKind::Point,
            color: [1.0; 3],
            intensity: 20.0,
            matrix: Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
            visible: true,
            dimming: Dimming::None,
            casts_shadows: true,
            glow: None,
            gel: None,
        };
        let march = |walled: bool| {
            let mut o = Object::new("haze", Primitive::Sphere.mesh(), 10.0);
            o.source = Source::Primitive(Primitive::Sphere);
            o.position = Vec3::ZERO;
            o.material.material.flags |= FLAG_BEAMS;
            o.material.material.volume_density.value = 0.0;
            let mut scene = Scene::default();
            scene.add(o);
            if walled {
                // Between the haze and the lamp on the right only.
                let mut wall = Object::new("wall", Primitive::Cube.mesh(), 40.0);
                wall.position = Vec3::new(80.0, 0.0, 0.0);
                scene.add(wall);
            }
            scene.default_ground = false;
            scene.lights.extend([lamp(-200.0), lamp(200.0)]);
            let rs = RenderScene::new(
                &scene,
                &|_, _| None,
                std::sync::Arc::new(vybe_materials::Tables::fallback()),
            );
            let haze = &rs.objects[0];
            let entry = Vec3::new(0.0, 0.0, 10.0);
            rs.matter(haze, entry, -Vec3::Z, 20.0, &Settings::default(), true)
        };
        let (open, walled) = (march(false), march(true));
        assert!(open.color.x > 0.1, "{}", open.color);
        // The other lamp still makes it show, as black.
        assert_eq!(walled.color, Vec3::ZERO);
        assert!(walled.alpha > 0.1, "{}", walled.alpha);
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
