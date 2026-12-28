//! The surface record Bryce shades with: a material's channels at one point, after its
//! textures. `docs/formats/shading.md` ("Surface record", "Textured channels").

use glam::Vec3;
use vybe_formats::material::{ColorChannel, Material, Slots, Source, TextureRef, ValueChannel};
use vybe_materials::Sample;

/// Material flag: fuzzy, a surface that thins out the more it's seen edge on.
pub const FLAG_FUZZY: u32 = 0x1;
/// How solid a fuzzy surface is seen head on, and how sharply that falls off with the angle
/// (measured against Bryce's render of TheLight; its own rule isn't decoded).
pub const FUZZY_COVER: f32 = 0.6;
pub const FUZZY_FALLOFF: i32 = 4;
/// Material flag: the material has textures to evaluate.
pub const FLAG_TEXTURED: u32 = 0x40;
/// Material flag: replaces the shading with a flat glow (see [`Surface::from_material`]).
pub const FLAG_GLOW: u32 = 0x4;
/// Material flag: no refraction.
pub const FLAG_NO_REFRACTION: u32 = 0x8;
/// Blend transparency: the surface's own light fades as it gets more see-through, instead of
/// adding to what shows through it.
pub const FLAG_BLEND_TRANSPARENCY: u32 = 0x2;
/// Material flag: the surface's light adds to what's straight behind it.
pub const FLAG_ADDITIVE: u32 = 0x2000;

/// Strength of the Fresnel terms: 1 − e^(−k·(index − 1)).
const FRESNEL_RATE: f32 = 10.0;
/// How quickly dense glass takes on its diffuse colour: 1 − e^(−k·(index − 1)).
const GLASS_TINT_RATE: f32 = 3.0;
/// Material flag: bumps flatten with distance.
pub const FLAG_BUMP_FADE: u32 = 0x10;
/// How fast they do, per Bryce unit of distance and unit of texture scale.
const FADE_PROCEDURAL: f32 = 0.00016;
const FADE_PICTURE: f32 = 0.0004;
/// Bryce's exponent for it (@0x561540).
const FADE_EXPONENT: f32 = std::f32::consts::LOG2_E;

/// How much of a bump is left `distance` Bryce units along the ray, under
/// [`FLAG_BUMP_FADE`], for a bump texture of this `scale`.
pub fn bump_fade(scale: f64, distance: f32, picture: bool) -> f32 {
    let k = if picture {
        FADE_PICTURE
    } else {
        FADE_PROCEDURAL
    };
    let x = (scale as f32 * distance * k).max(0.0);
    if x.is_finite() {
        (-x * FADE_EXPONENT).exp2()
    } else {
        1.0
    }
}

/// The bump gradient's weight per unit of bump height.
pub const BUMP_SCALE: f32 = 20.0;

/// One point's shading inputs. Colours are 0..1 RGB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surface {
    pub diffuse: Vec3,
    pub diffusion: f32,
    pub ambient: Vec3,
    pub ambience: f32,
    pub specular: Vec3,
    pub specularity: f32,
    pub halo: Vec3,
    pub transparent: Vec3,
    pub transparency: f32,
    pub reflection: f32,
    pub bump: f32,
    pub metallicity: f32,
    pub refraction: f32,
}

fn rgb(c: &ColorChannel) -> Vec3 {
    Vec3::from_array(c.color.0)
}

fn color(s: &Sample) -> Vec3 {
    Vec3::from_array(s.color.map(|v| f32::from(v) / 255.0))
}

/// The textures at one point, for reading textured channels: `sample` evaluates a texture the
/// material refers to (`None` if it can't be drawn, like a picture texture), `height` is the
/// point's height in the scene, 0..1 (source 2 blends by its square).
pub struct Textures<'a> {
    pub sample: &'a dyn Fn(TextureRef) -> Option<Sample>,
    pub height: f32,
}

impl Textures<'_> {
    fn slot(&self, slots: &Slots, i: usize) -> Option<Sample> {
        slots
            .get(i)
            .copied()
            .flatten()
            .and_then(|t| (self.sample)(t))
    }

    /// The channel's samples in slots A and B, and the weight of B: a column source reads
    /// slot A alone, a blend mixes A into B.
    fn read(&self, source: Source, slots: &Slots) -> Option<(Sample, Option<(Sample, f32)>)> {
        if !source.is_textured() {
            return None;
        }
        let a = self.slot(slots, 0)?;
        let w = match source {
            Source::Other(2) => (self.height * self.height).clamp(0.0, 1.0),
            Source::Other(4) => self
                .slot(slots, 2)
                .map_or(0.0, |s| s.value.clamp(0.0, 1.0) as f32),
            _ => return Some((a, None)),
        };
        Some((a, Some((self.slot(slots, 1).unwrap_or(a), w))))
    }

    fn mix<T>(&self, source: Source, slots: &Slots, f: impl Fn(&Sample) -> T) -> Option<T>
    where
        T: std::ops::Add<Output = T>
            + std::ops::Sub<Output = T>
            + std::ops::Mul<f32, Output = T>
            + Copy,
    {
        let (a, b) = self.read(source, slots)?;
        let a = f(&a);
        Some(match b {
            Some((b, w)) => a + (f(&b) - a) * w,
            None => a,
        })
    }

    /// The texture colour a colour channel takes, or `None` to keep its own.
    fn color(&self, c: &ColorChannel) -> Option<Vec3> {
        self.mix(c.source, &c.textures, color)
    }

    /// The texture value a value channel takes, or `None` to keep its own.
    fn value(&self, c: &ValueChannel) -> Option<f32> {
        self.mix(c.source, &c.textures, |s| s.value as f32)
    }

    /// How much matter a volume material has here, 0..1: what its density leaves, or with a
    /// textured density, how far the texture rises above it (@0x561a30).
    pub(crate) fn opacity(&self, m: &Material) -> f32 {
        let own = m.volume_density.value;
        let density = match self.value(&m.volume_density) {
            Some(t) => 1.0 - t + own,
            None => own,
        };
        (1.0 - density).clamp(0.0, 1.0)
    }

    /// The texture's bump gradient for the bump channel.
    fn gradient(&self, c: &ValueChannel) -> Option<Vec3> {
        self.mix(c.source, &c.textures, |s| {
            Vec3::from_array(s.gradient.map(|v| v as f32))
        })
    }
}

impl Surface {
    /// The channels' own colours and values, then the material's flags (@0x5678a0, @0x5e3f40).
    pub fn from_material(m: &Material) -> Self {
        let mut s = Self::own(m);
        s.apply_flags(m.flags);
        s
    }

    /// The channels' own colours and values.
    fn own(m: &Material) -> Self {
        Self {
            diffuse: rgb(&m.diffuse_color),
            diffusion: m.diffusion.value,
            ambient: rgb(&m.ambient_color),
            ambience: m.ambience.value,
            specular: rgb(&m.specular_color),
            specularity: m.specularity.value,
            halo: rgb(&m.halo_color),
            transparent: rgb(&m.transparent_color),
            transparency: m.transparency.value,
            reflection: m.reflection.value,
            bump: m.bump.value,
            metallicity: m.metallicity.value,
            refraction: m.refraction,
        }
    }

    fn apply_flags(&mut self, flags: u32) {
        if flags & FLAG_GLOW != 0 {
            self.diffusion = 0.0;
            self.ambient = self.diffuse;
            self.ambience = 0.3 - self.transparency * 0.3;
            self.specularity = 0.0;
            self.reflection = 0.0;
            self.bump = 0.0;
            self.transparency = 0.7 - self.transparency * 0.3;
            // Nor does it bend what's seen through it: a lamp's beam doesn't act as a lens
            // (measured: `Calypso SpaceBase`).
            self.refraction = 1.0;
        }
        if flags & FLAG_NO_REFRACTION != 0 {
            self.refraction = 1.0;
        }
    }

    /// The surface with `m`'s textured channels read from `tex` (@0x561a30), and the bump
    /// gradient, already weighted, to subtract from the normal (zero without bump).
    pub fn textured(m: &Material, tex: &Textures) -> (Self, Vec3) {
        if m.flags & FLAG_TEXTURED == 0 {
            return (Self::from_material(m), Vec3::ZERO);
        }
        // Textures first, then the flags, as Bryce does.
        let mut s = Self::own(m);
        let col = |c: &ColorChannel, own: Vec3| tex.color(c).unwrap_or(own);
        let val = |c: &ValueChannel| tex.value(c);
        s.diffuse = col(&m.diffuse_color, s.diffuse);
        s.ambient = col(&m.ambient_color, s.ambient);
        s.specular = col(&m.specular_color, s.specular);
        s.halo = col(&m.halo_color, s.halo);
        s.transparent = col(&m.transparent_color, s.transparent);
        for (c, v) in [
            (&m.diffusion, &mut s.diffusion),
            (&m.ambience, &mut s.ambience),
            (&m.specularity, &mut s.specularity),
            (&m.metallicity, &mut s.metallicity),
        ] {
            if let Some(t) = val(c) {
                *v = t;
            }
        }
        if let Some(t) = val(&m.transparency) {
            s.transparency = ((1.0 - t) + m.transparency.value).min(1.0);
        }
        if let Some(t) = val(&m.reflection) {
            s.reflection = if m.reflection.value > 0.0 {
                m.reflection.value * t
            } else {
                0.0
            };
            // Bryce stores min(1, specularity + t) and then overwrites it with this.
            s.specularity = (s.diffusion - t).max(0.0);
        }
        let mut bump = Vec3::ZERO;
        if let Some(g) = tex.gradient(&m.bump) {
            bump = g * (m.bump.value * BUMP_SCALE);
        }
        s.apply_flags(m.flags);
        (s, bump)
    }

    /// The Fresnel strength *f*: how much transparency gives way to reflection at grazing
    /// angles (@0x5626d0).
    pub fn fresnel(&self) -> f32 {
        if self.transparency == 0.0 || self.refraction <= 1.0 {
            return 0.0;
        }
        1.0 - (-FRESNEL_RATE * (self.refraction - 1.0)).exp()
    }

    /// The share of light a shadow ray keeps passing through, seen at |n·v| = `u` (@0x5e32f0).
    pub fn shadow_transparency(&self, u: f32) -> f32 {
        let f = self.fresnel();
        let mut t = self.transparency;
        if t > 0.0 && f > 0.0 {
            t *= 1.0 + f * ((0.98 * u).powf(0.8) - 1.0);
            if t > 0.0 {
                t *= 1.0 + f * u.powi(4);
            }
        }
        t
    }

    /// The reflection's tint and amount at |n·v| = `u` (@0x5e3480).
    pub fn reflection_at(&self, u: f32) -> (Vec3, f32) {
        let tint = Vec3::ONE - (Vec3::ONE - self.diffuse) * self.metallicity.max(0.0);
        let f = self.fresnel();
        let mut amount = self.reflection;
        if self.transparency > 0.0 && f > 0.0 {
            amount += self.transparency * f * (1.0 - (0.98 * u).powf(0.8));
        }
        (tint, amount)
    }

    /// The transmitted light's tint and amount at |n·v| = `u` (@0x5e3630).
    pub fn transmission_at(&self, u: f32) -> (Vec3, f32) {
        let g = 1.0 - (-GLASS_TINT_RATE * (self.refraction - 1.0).max(0.0)).exp();
        let tint = self.transparent * (Vec3::ONE + g * (self.diffuse - Vec3::ONE));
        let f = self.fresnel();
        let mut amount = self.transparency;
        if amount > 0.0 && f > 0.0 {
            amount *= 1.0 + f * ((0.98 * u).powf(0.8) - 1.0);
        }
        (tint, amount)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(color: [u8; 3], value: f64) -> Sample {
        Sample {
            color,
            value,
            gradient: [0.1, 0.0, 0.0],
        }
    }

    #[test]
    fn bumps_fade_with_distance_and_texture_scale() {
        assert_eq!(bump_fade(1.0, 0.0, false), 1.0);
        let near = bump_fade(1.0, 100.0, false);
        let far = bump_fade(1.0, 10_000.0, false);
        assert!(near > 0.97 && far < 0.21, "{near} {far}");
        assert!(bump_fade(0.1, 10_000.0, false) > far);
        assert!(bump_fade(1.0, 10_000.0, true) < far);
        // Nonsense leaves the bump alone.
        assert_eq!(bump_fade(f64::NAN, 10.0, false), 1.0);
        assert_eq!(bump_fade(-1.0, 10.0, false), 1.0);
    }

    #[test]
    fn the_defaults_come_from_the_material() {
        let s = Surface::from_material(&Material::default());
        assert_eq!(s.diffuse, Vec3::splat(0.5));
        assert_eq!(s.diffusion, 1.0);
        assert_eq!(s.ambience, 0.2);
        assert_eq!(s.refraction, 1.0);
        assert_eq!(s.fresnel(), 0.0);
    }

    #[test]
    fn the_glow_flag_replaces_the_shading() {
        let mut m = Material {
            flags: FLAG_GLOW,
            ..Default::default()
        };
        m.transparency.value = 0.5;
        m.reflection.value = 1.0;
        let s = Surface::from_material(&m);
        assert_eq!(s.diffusion, 0.0);
        assert_eq!(s.ambient, s.diffuse);
        assert!((s.ambience - 0.15).abs() < 1e-6);
        assert!((s.transparency - 0.55).abs() < 1e-6);
        assert_eq!(s.reflection, 0.0);
    }

    #[test]
    fn a_glowing_surface_bends_nothing() {
        let mut m = Material {
            flags: FLAG_GLOW,
            ..Default::default()
        };
        m.refraction = 1.33;
        let s = Surface::from_material(&m);
        assert_eq!((s.refraction, s.fresnel()), (1.0, 0.0));
    }

    #[test]
    fn no_refraction_means_index_one() {
        let mut m = Material {
            flags: FLAG_NO_REFRACTION,
            ..Default::default()
        };
        m.refraction = 1.5;
        assert_eq!(Surface::from_material(&m).refraction, 1.0);
    }

    #[test]
    fn glass_reflects_more_at_grazing_angles() {
        let mut m = Material::default();
        m.transparency.value = 1.0;
        m.refraction = 1.5;
        let s = Surface::from_material(&m);
        let f = s.fresnel();
        assert!((f - (1.0 - (-5.0f32).exp())).abs() < 1e-6);
        let (_, face) = s.reflection_at(1.0);
        let (_, edge) = s.reflection_at(0.0);
        assert!(edge > face, "{edge} > {face}");
        assert!((edge - f).abs() < 1e-6);
        let (_, through_face) = s.transmission_at(1.0);
        let (_, through_edge) = s.transmission_at(0.0);
        assert!(through_face > through_edge);
        // What isn't transmitted at the edge is reflected.
        assert!((through_edge + edge - 1.0).abs() < 1e-5);
    }

    #[test]
    fn metals_tint_their_reflections() {
        let mut m = Material::default();
        m.diffuse_color.color.0 = [0.8, 0.6, 0.2];
        m.metallicity.value = 1.0;
        let (tint, _) = Surface::from_material(&m).reflection_at(1.0);
        assert!((tint - Vec3::new(0.8, 0.6, 0.2)).length() < 1e-6);
        m.metallicity.value = 0.0;
        let (tint, _) = Surface::from_material(&m).reflection_at(1.0);
        assert_eq!(tint, Vec3::ONE);
    }

    #[test]
    fn dense_glass_takes_on_its_colour() {
        let mut m = Material::default();
        m.diffuse_color.color.0 = [1.0, 0.0, 0.0];
        m.transparency.value = 1.0;
        m.refraction = 1.0;
        assert_eq!(Surface::from_material(&m).transmission_at(1.0).0, Vec3::ONE);
        m.refraction = 2.5;
        let (tint, _) = Surface::from_material(&m).transmission_at(1.0);
        assert!(tint.y < 0.1 && tint.x == 1.0, "{tint}");
    }

    fn textured_material() -> Material {
        let mut m = Material {
            flags: FLAG_TEXTURED,
            ..Default::default()
        };
        let t = Some(TextureRef::Procedural(1));
        m.diffuse_color.source = Source::Column(1);
        m.diffuse_color.textures[0] = t;
        m.transparency.source = Source::Column(0);
        m.transparency.textures[0] = t;
        m.transparency.value = 0.2;
        m.reflection.source = Source::Column(0);
        m.reflection.textures[0] = t;
        m.reflection.value = 0.5;
        m.bump.source = Source::Column(0);
        m.bump.textures[0] = t;
        m.bump.value = 0.5;
        m
    }

    #[test]
    fn textured_channels_follow_bryce() {
        let m = textured_material();
        let f = |t: TextureRef| (t.id() == 1).then(|| sample([255, 0, 0], 0.6));
        let (s, bump) = Surface::textured(
            &m,
            &Textures {
                sample: &f,
                height: 0.0,
            },
        );
        assert_eq!(s.diffuse, Vec3::new(1.0, 0.0, 0.0));
        // (1 − 0.6) + 0.2.
        assert!((s.transparency - 0.6).abs() < 1e-6);
        assert!((s.reflection - 0.3).abs() < 1e-6);
        // Bryce's overwrite: diffusion (1) − value.
        assert!((s.specularity - 0.4).abs() < 1e-6);
        assert!((bump.x - 0.1 * 0.5 * BUMP_SCALE).abs() < 1e-5);
    }

    #[test]
    fn without_the_textured_flag_textures_are_ignored() {
        let mut m = textured_material();
        m.flags = 0;
        let f = |_: TextureRef| Some(sample([255, 0, 0], 0.6));
        let (s, bump) = Surface::textured(
            &m,
            &Textures {
                sample: &f,
                height: 0.0,
            },
        );
        assert_eq!(s, Surface::from_material(&m));
        assert_eq!(bump, Vec3::ZERO);
    }

    #[test]
    fn blends_mix_two_textures() {
        let mut m = Material {
            flags: FLAG_TEXTURED,
            ..Default::default()
        };
        m.diffuse_color.source = Source::Other(4);
        m.diffuse_color.textures = [1, 2, 3].map(|i| Some(TextureRef::Procedural(i)));
        let f = |t: TextureRef| {
            Some(match t.id() {
                1 => sample([0, 0, 0], 0.0),
                2 => sample([255, 255, 255], 1.0),
                _ => sample([0, 0, 0], 0.25),
            })
        };
        let tex = Textures {
            sample: &f,
            height: 0.0,
        };
        let (s, _) = Surface::textured(&m, &tex);
        assert!((s.diffuse - Vec3::splat(0.25)).length() < 1e-6);
        // Source 2 blends by the height squared.
        m.diffuse_color.source = Source::Other(2);
        let tex = Textures {
            sample: &f,
            height: 0.5,
        };
        let (s, _) = Surface::textured(&m, &tex);
        assert!((s.diffuse - Vec3::splat(0.25)).length() < 1e-6);
    }

    #[test]
    fn a_missing_texture_keeps_the_channel_own_setting() {
        let m = textured_material();
        let f = |_: TextureRef| None;
        let (s, bump) = Surface::textured(
            &m,
            &Textures {
                sample: &f,
                height: 0.0,
            },
        );
        assert_eq!(s.diffuse, Vec3::splat(0.5));
        assert_eq!(s.transparency, 0.2);
        assert_eq!(bump, Vec3::ZERO);
    }

    #[test]
    fn a_volume_holds_what_its_density_leaves_or_the_texture_adds() {
        let mut m = Material::default();
        m.volume_density.value = 0.75;
        let none = |_: TextureRef| None;
        let bright = |_: TextureRef| {
            Some(Sample {
                color: [0; 3],
                value: 0.9,
                gradient: [0.0; 3],
            })
        };
        let opacity = |m: &Material, sample: &dyn Fn(TextureRef) -> Option<Sample>| {
            Textures {
                sample,
                height: 0.0,
            }
            .opacity(m)
        };
        assert_eq!(opacity(&m, &none), 0.25);
        m.volume_density.source = Source::Column(0);
        m.volume_density.textures[0] = Some(TextureRef::Procedural(1));
        assert!((opacity(&m, &bright) - 0.15).abs() < 1e-6);
        m.volume_density.value = 0.95;
        assert_eq!(opacity(&m, &bright), 0.0);
    }
}
