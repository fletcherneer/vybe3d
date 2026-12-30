//! What rays see when they miss everything, and the haze and fog along the way. Haze and fog
//! are Bryce's (@0x594620, docs/formats/sky.md); the viewport (`vybe-app/src/scene.wgsl`) has
//! the same formulas, so keep the two together.

use std::sync::Arc;

use glam::Vec3;
use vybe_core::scene::{BRYCE_UNIT, SceneSky};
use vybe_formats::Rgb;
use vybe_formats::sky::{Sky, SkyMode, flag, hls};
use vybe_formats::texture::Texture;
use vybe_materials::{Env, Tables, TextureEval, noise};

use crate::moon::{Moon, Rings};

/// A rough zenith and horizon colour for the sky's mode, for the light surfaces get from the
/// sky. (The sky itself is drawn by [`Background`].) Darker mode differs mainly near the
/// horizon.
pub fn palette(s: &Sky, e: f32) -> (Rgb, Rgb) {
    let mix =
        |a: Rgb, b: [f32; 3], t: f32| Rgb(std::array::from_fn(|i| a.0[i] + (b[i] - a.0[i]) * t));
    let scale = |c: Rgb, k: f32| Rgb(c.0.map(|v| v * k));
    match s.mode() {
        // The guide calls Custom's horizon colour "the least obviously used": a thin band only.
        SkyMode::Custom => (s.base_color, mix(s.base_color, s.horizon_color.0, 0.3)),
        SkyMode::AtmosphereOff => (s.default_color, s.default_color),
        mode @ (SkyMode::Soft | SkyMode::Darker) => {
            let lift = 0.25 * e.max(0.0).powi(2);
            let zenith = scale(mix(Sky::sun_sky_color(f64::from(e)), [1.0; 3], lift), 0.85);
            let glow = Sky::sun_horizon_color(f64::from(e)).0;
            let horizon = mix(mix(zenith, glow, 0.2), [1.0; 3], 0.15);
            let k = if mode == SkyMode::Darker { 0.85 } else { 1.0 };
            (zenith, scale(horizon, k))
        }
    }
}

/// How a Bryce sky takes on the sun's colour (@0x5913c0, docs/formats/sky.md). With it,
/// `zenith` is the sky's own colour and `horizon` the glow haze brings in low down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glow {
    pub color: Vec3,
    /// How tight the glow is around the sun.
    pub exponent: f32,
    /// The sun disc's angular radius, in radians.
    pub sun_radius: f32,
}

/// The sky's look, resolved for rendering.
#[derive(Debug, Clone)]
pub struct Background {
    pub sun_dir: Vec3,
    pub zenith: Vec3,
    pub horizon: Vec3,
    pub haze: Vec3,
    pub haze_amount: f32,
    pub fog: Vec3,
    pub fog_amount: f32,
    pub fog_height: f32,
    /// The Sky Dome colour wash.
    pub wash: Vec3,
    /// Atmosphere Off: a flat background.
    pub flat: bool,
    /// The cloud height, in Bryce units: the sky is hazed as if it were this far up.
    pub sky_height: f32,
    /// Haze and fog take the sun's colour looking towards it.
    pub haze_tint: bool,
    pub fog_tint: bool,
    /// How far that goes: the sky's two sun-link amounts, multiplied.
    pub tint: f32,
    pub sun_disc: Vec3,
    pub sun_halo: Vec3,
    /// Bryce's glow around the sun; without it the sky is a plain gradient from `horizon` up
    /// to `zenith`.
    pub glow: Option<Glow>,
    pub clouds: Option<Clouds>,
    /// Up once the sun is down.
    pub moon: Option<Moon>,
    /// Around the sun.
    pub rings: Option<Rings>,
}

/// Texture-space units per Bryce unit of a cloud sheet, for a cloud frequency of 1.
const CLOUD_SCALE: f64 = 0.00256;
/// The slice of each layer's texture that Bryce takes (its third coordinate).
const CUMULUS_SLICE: f64 = 35_000.0 / 1024.0;
const STRATUS_SLICE: f64 = 10_000.0 / 1024.0;
/// The noise that breaks the sheets up (RND Linear), how much finer than each sheet it is, the
/// size its octaves halve down to and what their sum is scaled by (@0x5913c0).
const BREAK_UP_NOISE: u8 = 5;
const CUMULUS_BREAK_UP: f64 = 40.0;
const STRATUS_BREAK_UP: f64 = 20.0;
const BREAK_UP_FINEST: f64 = 0.001;
const BREAK_UP_GAIN: f64 = 0.8;
/// How far the cumulus sheet lies above the cloud height; the stratus sheet is at it.
const CUMULUS_LIFT: f64 = 25_000.0 / 1024.0;
/// What Bryce adds to the stratus coordinates, so the layers don't line up.
const STRATUS_SHIFT: f64 = 360.3;
/// The high sheet moves by this much of the sky's cloud offset.
const CUMULUS_OFFSET: f64 = 0.5;
/// The low sheet's colour darkens by this per unit of thickness, up to the thickest counted.
const STRATUS_DARKENING: f32 = 0.15;
const STRATUS_THICKEST: f32 = 4.0;
/// The moon's colour is at most this.
const MOON_MAX: Vec3 = Vec3::new(0.374, 0.374, 0.438);

/// The sun disc's angular radius when there's no sky to say, in radians: solid within the
/// first, gone at the second.
const SUN_DISC: (f32, f32) = (0.068, 0.074);
/// Haze starts this far from the eye, in Bryce units.
const HAZE_START: f32 = 5000.0 / 1024.0;
/// The distance over which haze of amount 0 takes hold, and how much each unit of amount
/// shortens it (Bryce units). The floor keeps amounts past the slider's range sensible.
const HAZE_DISTANCE: f32 = 400_000.0 / 1024.0;
const HAZE_DISTANCE_PER_AMOUNT: f32 = 78_000.0 / 1024.0;
const HAZE_DISTANCE_MIN: f32 = 1.0;
/// How quickly haze reaches full strength as its amount goes up.
const HAZE_STRENGTH: f32 = 2.4;
/// Where fog starts, and the distance over which it becomes solid at amount 0 and 1 (Bryce
/// units). Amounts below `FOG_FAINT` fade out altogether.
const FOG_START: f32 = 400.0 / 1024.0;
const FOG_DISTANCE: (f32, f32) = (20_000.0 / 1024.0, 1.0);
const FOG_FAINT: f32 = 0.1;
/// On the side away from the sun, the most its colour adds to the tint's base, and how much
/// that side counts.
const ANTI_SUN_TINT: Vec3 = Vec3::new(0.374, 0.374, 0.438);
const ANTI_SUN_WEIGHT: f32 = 0.85;
/// As far as any ray goes through the atmosphere.
const FARTHEST: f32 = 1e9;
/// Bryce's sky around the sun: how far from it the disc's halo reaches (the exponent on the
/// angle term), how much brighter than its colour the disc is, and the most its radius' cosine
/// can be.
const HALO_EXPONENT: f32 = 170.0;
const DISC_LIFT: f32 = 0.305;
const DISC_MIN_COS: f32 = 0.999_403;
/// The sky's brightness away from the sun, and how much it gains towards it.
const SKY_BRIGHTNESS: (f32, f32) = (0.7, 0.5);
/// How quickly the tint opposite the sun fades as the sky itself gets brighter.
const OPPOSITE_FADE: f32 = 10.0;

/// The colours of the two cloud sheets, worked out from the sun as Bryce does (@0x58ef90,
/// docs/formats/sky.md).
#[derive(Debug, Clone, Copy)]
struct CloudColors {
    /// The high sheet overhead, and what it turns into towards the horizon.
    high: Vec3,
    horizon: Vec3,
    /// The low sheet where the sun gets through it, and where it doesn't.
    lit: Vec3,
    shade: Vec3,
    /// The cumulus colour as the sun's height tints it: the low sheet's body.
    body: Vec3,
}

/// A colour the sun's height pulls towards, at its full strength when the sun is on the
/// horizon: this lightness, and how fast the pull fades as the sun leaves it (halvings per unit of
/// the sun's height).
const DUSK_LIGHTNESS: f64 = 0.51;
const DUSK_FALLOFF: f32 = 14.426_95;
/// How much of that pull the shade colour takes.
const SHADE_PULL: f32 = 0.75;
/// The body colour brightens with the sun's elevation, by this much per unit, down to
/// `NIGHT_BODY` once it is well set.
const BODY_GAIN: f32 = 3.0;
const NIGHT_BODY: f32 = 0.625;
/// How strongly the low sheet's bumps light and darken it, and between which factors.
const CLOUD_BUMP: f32 = 2.0;
const CLOUD_BUMP_MIN: f32 = 0.125;
const CLOUD_BUMP_MAX: f32 = 1.5;
/// The high sheet goes over from the sun's colour to the moon's as the sun sets this far.
const MOONRISE: f32 = 0.25;

impl CloudColors {
    fn new(sky: &SceneSky, horizon: Vec3) -> Self {
        let s = &sky.sky;
        let e = sky.sun_dir().y;
        // A hue that turns from red through yellow as the sun rises (and from violet below).
        let hue = f64::from((255.0 + 150.0 * e) as i32 % 255) / 255.0;
        let dusk = v(hls(hue, DUSK_LIGHTNESS, 1.0));
        let pull = (-DUSK_FALLOFF * e.abs()).exp2();
        let gain = if e > -(1.0 - NIGHT_BODY) / BODY_GAIN {
            1.0 + BODY_GAIN * e
        } else {
            NIGHT_BODY
        };
        let disc = v(sky.sun.disc_color);
        let moon = (Vec3::new(0.5, 0.5, 0.625) * -e).min(MOON_MAX);
        let high = disc.lerp(moon, (-e / MOONRISE).clamp(0.0, 1.0));
        Self {
            high,
            horizon,
            lit: if e >= 0.0 { disc } else { moon },
            shade: v(s.ambient_color).lerp(dusk, pull * SHADE_PULL),
            body: v(s.cumulus_color).lerp(dusk, pull) * gain,
        }
    }
}

/// The sky's flat cloud sheets as Bryce's @0x5913c0 lays them out: the one its flags call
/// cumulus is high up, fading into the horizon's colour towards it, and the stratus one is in
/// front of it.
#[derive(Clone)]
pub struct Clouds {
    cumulus: Option<Arc<TextureEval>>,
    stratus: Option<Arc<TextureEval>>,
    tables: Arc<Tables>,
    height: f64,
    offset: [f64; 2],
    frequency: f64,
    cover: f64,
    amplitude: f64,
    /// How far a fractal noise thins the sheets, 0..1 (the sky's "wind turbulence").
    break_up: f64,
    /// Read the textures at fixed depths rather than at each sheet's height.
    fixed_slices: bool,
    colors: CloudColors,
    sun_dir: Vec3,
    /// Whether the sheets shade what's under them.
    shadows: bool,
}

impl std::fmt::Debug for Clouds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Clouds")
            .field("height", &self.height)
            .field("cover", &self.cover)
            .finish_non_exhaustive()
    }
}

impl Clouds {
    /// The sheets `sky` has textures for, or `None`.
    fn new(sky: &SceneSky, horizon: Vec3, tables: &Arc<Tables>) -> Option<Self> {
        let s = &sky.sky;
        let (cumulus, stratus) = s.cloud_layers();
        let layer = |on: bool, texture: &Option<Texture>| {
            texture
                .as_ref()
                .filter(|_| on)
                .map(|t| Arc::new(TextureEval::new(t)))
        };
        let out = Self {
            cumulus: layer(cumulus, &sky.clouds[0]),
            stratus: layer(stratus, &sky.clouds[1]),
            tables: tables.clone(),
            height: s.cloud_height,
            offset: s.drift(),
            frequency: s.cloud_frequency,
            cover: s.cloud_cover,
            amplitude: s.cloud_amplitude,
            break_up: s.wind_turbulence,
            fixed_slices: s.has(flag::CLOUD_FIXED_SLICES),
            colors: CloudColors::new(sky, horizon),
            sun_dir: sky.sun_dir(),
            shadows: s.has(flag::CLOUD_SHADOWS) && s.has(flag::ATMOSPHERE),
        };
        (out.cumulus.is_some() || out.stratus.is_some()).then_some(out)
    }

    /// What the fractal break-up leaves of a sheet's density at texture coordinates `at`
    /// (@0x5913c0): octaves of linear noise, `detail` times as fine as the sheet.
    fn broken(&self, at: [f64; 2], detail: f64) -> f64 {
        let Some(noise) = noise::kernel(BREAK_UP_NOISE) else {
            return 1.0;
        };
        if self.break_up == 0.0 || !self.break_up.is_finite() {
            return 1.0;
        }
        let mut sum = 0.0;
        let mut size = 1.0;
        while size > BREAK_UP_FINEST {
            let p = [at[0] * detail / size, 0.0, at[1] * detail / size];
            sum += size * noise(&self.tables, p, 2);
            size *= 0.5;
        }
        let n = (sum * BREAK_UP_GAIN).clamp(0.0, 1.0);
        1.0 - (1.0 - n) * self.break_up
    }

    /// Where the ray from `eye` along `d` meets the sheet at `height`, in Bryce's texture
    /// coordinates, with `offset` times the sky's cloud offset.
    fn meet(&self, eye: Vec3, d: Vec3, height: f64, offset: f64) -> [f64; 2] {
        // Bryce's frame: its units, z the other way.
        let unit = f64::from(BRYCE_UNIT);
        let e = [eye.x, eye.y, -eye.z].map(|c| f64::from(c) / unit);
        // Bryce lets this go negative: from above a sheet, a rising ray still reads it, where
        // the ray's line crosses it behind the eye.
        let t = (height - e[1]) / f64::from(d.y);
        let scale = self.frequency * CLOUD_SCALE;
        [
            (e[0] + t * f64::from(d.x) + self.offset[0] * offset) * scale,
            (e[2] - t * f64::from(d.z) + self.offset[1] * offset) * scale,
        ]
    }

    /// How the low sheet's bumps light it: `gradient` (in the texture's space, which is
    /// Bryce's) against the sun. 1 for a texture without bumps.
    fn bump_shade(&self, gradient: [f64; 3]) -> f32 {
        let [x, y, z] = gradient.map(|v| v as f32);
        let lit = Vec3::new(x, y, -z).dot(self.sun_dir);
        (1.0 + CLOUD_BUMP * lit).clamp(CLOUD_BUMP_MIN, CLOUD_BUMP_MAX)
    }

    fn value(&self, texture: &TextureEval, p: [f64; 3]) -> f64 {
        texture.sample(&self.tables, p, &Env::default()).value
    }

    /// The high sheet's thickness (0 clear to 1 solid) along the ray.
    fn cumulus_density(&self, eye: Vec3, d: Vec3) -> Option<f32> {
        let texture = self.cumulus.as_ref()?;
        let height = self.height + CUMULUS_LIFT;
        let slice = if self.fixed_slices {
            CUMULUS_SLICE
        } else {
            height
        };
        let [u, w] = self.meet(eye, d, height, CUMULUS_OFFSET);
        let value = self.value(texture, [u + 0.5 * w, w, slice]);
        let density = self.cover + (value - 0.5) * self.amplitude;
        let density = density * self.broken([u, w], CUMULUS_BREAK_UP);
        Some(density.clamp(0.0, 1.0) as f32)
    }

    /// The low sheet's thickness along the ray, and where it met it: more than 1 is thick
    /// cloud, which darkens.
    fn stratus_density(&self, eye: Vec3, d: Vec3) -> Option<(f32, [f64; 2], f64)> {
        let texture = self.stratus.as_ref()?;
        let slice = if self.fixed_slices {
            STRATUS_SLICE
        } else {
            self.height
        };
        let at @ [u, w] = self.meet(eye, d, self.height, 1.0);
        let value = self.value(texture, [u + STRATUS_SHIFT, w + STRATUS_SHIFT, slice]);
        let density = self.cover + (2.0 * value - 1.0) * self.amplitude;
        let density = density * self.broken(at, STRATUS_BREAK_UP);
        Some((density.max(0.0) as f32, at, slice))
    }

    /// How much of the sun's light gets down through the sheets to `from`, towards the sun
    /// along `d` (@0x594130): each sheet leaves (1 − density) × the sun's height.
    fn sunlight(&self, from: Vec3, d: Vec3) -> f32 {
        if !self.shadows || d.y <= 0.0 {
            return 1.0;
        }
        let stratus = self.stratus_density(from, d).map(|s| s.0.min(1.0));
        [self.cumulus_density(from, d), stratus]
            .into_iter()
            .flatten()
            .map(|density| (1.0 - density) * d.y)
            .product()
    }

    /// `sky` seen through the sheets, looking up along `d` from `eye`.
    fn over(&self, sky: Vec3, eye: Vec3, d: Vec3) -> Vec3 {
        let colors = &self.colors;
        let mut c = sky;
        if let Some(thick) = self.cumulus_density(eye, d) {
            let low = (1.0 - d.y.abs()).clamp(0.0, 1.0);
            let color = colors.high.lerp(colors.horizon, low.powi(4));
            c = c.lerp(color, thick);
        }
        if let (Some(texture), Some((thick, [u, w], slice))) =
            (self.stratus.as_ref(), self.stratus_density(eye, d))
            && thick > 0.0
        {
            let thick = thick.min(STRATUS_THICKEST);
            // 1 looking at the sun, 0 looking away from it.
            let toward = ((d.dot(self.sun_dir) + 1.0) / 2.0).clamp(0.0, 1.0);
            let glare = toward * toward;
            // Two more reads of the texture break the colour up.
            let edge = self.value(texture, [0.5 * u, 0.5 * w, slice]) as f32;
            // The last read, whose bumps light the sheet.
            let last = texture.sample(&self.tables, [u, w, 0.5 * slice], &Env::default());
            let body = last.value as f32;
            let lit = (glare + edge - 0.5).clamp(0.0, 1.0);
            let mut color = colors.shade.lerp(colors.lit, lit);
            color = colors.body.lerp(color, (2.0 * body - 0.6).clamp(0.0, 1.0));
            color *= self.bump_shade(last.gradient);
            color *= 1.0 - STRATUS_DARKENING * thick - 0.5 * toward;
            // Thin cloud near the sun shines with it.
            color = color.lerp(colors.lit, ((1.0 - thick) * glare).clamp(0.0, 1.0));
            c = c.lerp(color, thick.min(1.0));
        }
        c
    }
}

/// The look without a sky: the viewport's defaults.
impl Default for Background {
    fn default() -> Self {
        Self {
            sun_dir: Vec3::new(-0.5, 0.5, -0.7).normalize(),
            zenith: Vec3::new(0.25, 0.45, 0.8),
            horizon: Vec3::new(0.75, 0.8, 0.9),
            haze: Vec3::new(0.8, 0.85, 0.9),
            haze_amount: 0.3,
            fog: Vec3::ONE,
            fog_amount: 0.0,
            fog_height: 0.0,
            wash: Vec3::ZERO,
            flat: false,
            sky_height: 10.0,
            haze_tint: false,
            fog_tint: false,
            tint: 0.0,
            sun_disc: Vec3::ONE,
            sun_halo: Vec3::new(1.0, 0.9, 0.7),
            glow: None,
            clouds: None,
            moon: None,
            rings: None,
        }
    }
}

fn v(c: Rgb) -> Vec3 {
    Vec3::from_array(c.0)
}

impl Background {
    pub fn new(sky: &SceneSky) -> Self {
        let s = &sky.sky;
        let sun_dir = sky.sun_dir();
        let (zenith, horizon, glow) = match s.mode() {
            SkyMode::AtmosphereOff => (s.default_color, s.default_color, None),
            mode => {
                let e = f64::from(sun_dir.y);
                let (zenith, horizon) = match mode {
                    SkyMode::Custom => (s.base_color, s.horizon_color),
                    _ => (Sky::sun_sky_color(e), Sky::sun_horizon_color(e)),
                };
                let (color, exponent) = s.sun_glow(e, sky.sun.disc_color, sky.sun.halo_color);
                let glow = Glow {
                    color: v(color),
                    exponent: exponent as f32,
                    sun_radius: s.sun_radius(e) as f32,
                };
                (zenith, horizon, Some(glow))
            }
        };
        let shows = s.atmosphere_shows();
        let amount = |a: f64| if shows { a as f32 } else { 0.0 };
        Self {
            sun_dir,
            zenith: v(zenith),
            horizon: v(horizon),
            haze: v(s.haze_color),
            haze_amount: amount(s.haze_amount),
            fog: v(s.fog_color),
            fog_amount: amount(s.fog_amount),
            fog_height: s.fog_height as f32,
            wash: v(s.dome_color),
            flat: s.mode() == SkyMode::AtmosphereOff,
            sky_height: s.cloud_height as f32,
            haze_tint: s.has(flag::HAZE_SUN_TINT),
            fog_tint: s.has(flag::FOG_SUN_TINT),
            tint: (s.link_color_blend * s.link_value_blend) as f32,
            sun_disc: v(sky.sun.disc_color),
            sun_halo: v(sky.sun.halo_color),
            moon: glow.and_then(|_| Moon::new(sky, v(zenith), v(horizon))),
            rings: glow.and_then(|_| Rings::new(sky)),
            glow,
            clouds: None,
        }
    }

    /// How much of the sun's light the cloud sheets let through to `from`, towards `d`.
    pub fn cloud_sunlight(&self, from: Vec3, d: Vec3) -> f32 {
        self.clouds.as_ref().map_or(1.0, |c| c.sunlight(from, d))
    }

    /// Adds the sky's cloud sheets, evaluating their textures with `tables`.
    pub fn with_clouds(mut self, sky: &SceneSky, tables: &Arc<Tables>) -> Self {
        self.clouds = Clouds::new(sky, self.horizon, tables);
        self
    }

    /// `color` (the haze's or the fog's) tinted by the sun, seen along `d`.
    fn tinted(&self, color: Vec3, d: Vec3, on: bool) -> Vec3 {
        if !on {
            return color;
        }
        let toward = d.dot(self.sun_dir);
        let (sun, weight) = if toward >= 0.0 {
            (self.sun_disc, toward)
        } else {
            let night = Vec3::new(0.5, 0.5, 0.625) * -self.sun_dir.y;
            (
                night.min(ANTI_SUN_TINT) + ANTI_SUN_TINT,
                -toward * ANTI_SUN_WEIGHT,
            )
        };
        color.lerp(sun, self.tint * weight)
    }

    /// How much of the haze colour replaces each of red, green and blue over `dist` Bryce
    /// units. With the sun high blue hazes first (blue distances); with it low, red.
    fn haze_weights(&self, dist: f32) -> Vec3 {
        let h = self.haze_amount;
        let past = (dist - HAZE_START).max(0.0);
        let over = (HAZE_DISTANCE - h * HAZE_DISTANCE_PER_AMOUNT).max(HAZE_DISTANCE_MIN);
        let bright = self.haze.element_sum() / 3.0;
        // Below the horizon it's the moon, opposite the sun, that's up.
        let height = 4.0 * self.sun_dir.y.abs();
        let k = Vec3::new(
            1.0 + ((2.0 - height).max(0.5) - 1.0) * bright,
            1.0,
            1.0 + (height.max(0.5) - 1.0) * bright,
        ) * (1.0 - (-HAZE_STRENGTH * h).exp());
        Vec3::ONE - (-k * (past / over)).exp()
    }

    /// The cloudless sky along `d` under Bryce's sun glow.
    fn glowing(&self, glow: Glow, d: Vec3) -> Vec3 {
        // 1 looking at the sun, 0 looking away from it.
        let toward = ((d.dot(self.sun_dir) + 1.0) / 2.0).clamp(0.0, 1.0);
        // Haze brings the horizon's glow up from below.
        let hazy = (self.haze_amount * 0.2).clamp(0.0, 1.0) * 0.5;
        let low = (1.0 - d.y.abs()).clamp(0.0, 1.0);
        let mut c = self.zenith.lerp(self.horizon, (hazy * low * low).min(1.0));
        c = c.lerp(glow.color, toward.powf(glow.exponent));
        if let Some(rings) = &self.rings {
            c = rings.over(c, d.dot(self.sun_dir), self.sun_disc, 1.0);
        }
        if d.dot(self.sun_dir) < glow.sun_radius.cos().min(DISC_MIN_COS) {
            c = c.lerp(self.sun_disc, (toward * toward).powf(HALO_EXPONENT));
        } else {
            c = self.sun_disc + DISC_LIFT;
        }
        c *= SKY_BRIGHTNESS.0 + SKY_BRIGHTNESS.1 * toward;
        // Opposite the sun a dim sky takes on a little of the night.
        let e = self.sun_dir.y;
        let weight = (1.0 - toward).powf(2.0 * glow.exponent)
            * (-OPPOSITE_FADE * self.zenith.max_element()).exp();
        c = c.lerp(Vec3::new(-0.5 * e, -0.5 * e, -0.625 * e), weight);
        match &self.moon {
            Some(moon) => moon.over(c, d),
            None => c,
        }
    }

    /// The sky seen from `eye` along the unit direction `d`.
    pub fn color(&self, eye: Vec3, d: Vec3) -> Vec3 {
        let up = d.y.clamp(0.0, 1.0);
        let mut c = match self.glow {
            _ if self.flat => self.zenith,
            Some(glow) => self.glowing(glow, d),
            None => self.horizon.lerp(self.zenith, 1.0 - (-up * 20.0).exp()),
        };
        if let Some(clouds) = self.clouds.as_ref().filter(|_| !self.flat && d.y > 0.0) {
            c = clouds.over(c, eye, d);
        }
        // The sky counts as half the cloud height away, further towards the horizon.
        let dist = (self.sky_height / (2.0 * d.y.abs())).min(FARTHEST);
        c = self.atmosphere(c, eye, d, dist * BRYCE_UNIT);
        if self.flat || self.glow.is_some() {
            return c;
        }
        c += self.wash * 0.08;
        let ang = d.dot(self.sun_dir).clamp(-1.0, 1.0).acos();
        c += self.sun_halo * (-ang * 14.0).exp() * 0.25;
        let disc = ((SUN_DISC.1 - ang) / (SUN_DISC.1 - SUN_DISC.0)).clamp(0.0, 1.0);
        c.lerp(self.sun_disc * 1.5, disc * disc * (3.0 - 2.0 * disc))
    }

    /// `c` seen from `eye` at `dist` along the unit direction `d`: height fog, then distance
    /// haze.
    pub fn atmosphere(&self, c: Vec3, eye: Vec3, d: Vec3, dist: f32) -> Vec3 {
        let mut c = c;
        let mut dist = (dist / BRYCE_UNIT).min(FARTHEST);
        if self.fog_amount > 0.0 && self.fog_height > 0.0 && dist > FOG_START {
            // How deep in the fog the ray is, averaged over its two ends.
            let depth = |t: f32| (1.0 - (eye.y / BRYCE_UNIT + t * d.y) / self.fog_height).max(0.0);
            let mut thick = (depth(FOG_START) + depth(dist)) / 2.0 * (dist - FOG_START);
            if self.fog_amount < FOG_FAINT {
                thick *= self.fog_amount / FOG_FAINT;
            }
            let solid = FOG_DISTANCE.0 + (FOG_DISTANCE.1 - FOG_DISTANCE.0) * self.fog_amount;
            let fog = self.tinted(self.fog, d, self.fog_tint);
            c = c.lerp(fog, (thick / solid).clamp(0.0, 1.0));
        }
        if self.haze_amount > 0.0 {
            // Haze doesn't go on above half the cloud height.
            if d.y > 0.0 {
                dist = dist.min(self.sky_height / (2.0 * d.y));
            }
            let haze = self.tinted(self.haze, d, self.haze_tint);
            c += (haze - c) * self.haze_weights(dist);
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sky_runs_from_horizon_to_zenith() {
        let b = Background {
            haze_amount: 0.0,
            ..Default::default()
        };
        let away = Vec3::new(0.5, 0.0, 0.7).normalize();
        assert!((b.color(Vec3::ZERO, away) - b.horizon).length() < 1e-4);
        let up = b.color(Vec3::ZERO, Vec3::Y);
        assert!((up - b.zenith).length() < 0.05, "{up}");
    }

    #[test]
    fn the_sun_shows_in_the_sky() {
        let b = Background::default();
        let c = b.color(Vec3::ZERO, b.sun_dir);
        assert!(c.min_element() > 1.0, "{c}");
    }

    #[test]
    fn atmosphere_off_is_flat_without_haze() {
        let b = Background {
            flat: true,
            haze_amount: 0.0,
            zenith: Vec3::new(0.1, 0.2, 0.3),
            ..Default::default()
        };
        assert_eq!(b.color(Vec3::ZERO, Vec3::Y), b.zenith);
        assert_eq!(b.color(Vec3::ZERO, Vec3::X), b.zenith);
    }

    #[test]
    fn the_sky_glows_in_the_suns_colour() {
        let mut sky = SceneSky::new(None, Sky::default(), None);
        sky.sky.set_mode(SkyMode::Custom);
        sky.sky.base_color = Rgb([0.1, 0.2, 0.3]);
        sky.sky.base_illumination_scale = 1.0;
        sky.sun.disc_color = Rgb([0.5, 0.4, 0.3]);
        sky.sun.halo_color = Rgb([0.5, 0.4, 0.3]);
        sky.sun.direction = [1.0, 0.0, 0.0];
        let b = Background::new(&sky);
        let away = b.color(Vec3::ZERO, -b.sun_dir);
        let side = b.color(Vec3::ZERO, Vec3::Y);
        let near = b.color(Vec3::ZERO, Vec3::new(1.0, 0.2, 0.0).normalize());
        assert!(away.x < side.x && side.x < near.x, "{away} {side} {near}");
        let disc = b.color(Vec3::ZERO, b.sun_dir);
        let expected = (b.sun_disc + DISC_LIFT) * (SKY_BRIGHTNESS.0 + SKY_BRIGHTNESS.1);
        assert!((disc - expected).length() < 1e-4, "{disc}");
    }

    #[test]
    fn an_eye_above_the_clouds_still_reads_across_them() {
        let clouds = Clouds {
            cumulus: None,
            stratus: None,
            tables: Arc::new(Tables::fallback()),
            height: 10.0,
            offset: [0.0; 2],
            frequency: 1.0,
            cover: 0.0,
            amplitude: 0.0,
            break_up: 0.0,
            fixed_slices: false,
            colors: CloudColors::new(&SceneSky::new(None, Default::default(), None), Vec3::ZERO),
            sun_dir: Vec3::Y,
            shadows: false,
        };
        let eye = Vec3::Y * 100.0 * BRYCE_UNIT;
        let one = clouds.meet(eye, Vec3::new(0.6, 0.8, 0.0), 10.0, 1.0);
        let other = clouds.meet(eye, Vec3::new(-0.6, 0.8, 0.0), 10.0, 1.0);
        assert!(one[0] < 0.0 && other[0] > 0.0, "{one:?} {other:?}");
    }

    #[test]
    fn distance_fades_into_the_haze() {
        let b = Background {
            haze_amount: 1.0,
            ..Default::default()
        };
        let see = |dist| b.atmosphere(Vec3::ZERO, Vec3::ZERO, Vec3::X, dist);
        // None at all near by, then more and more.
        assert_eq!(see(HAZE_START * BRYCE_UNIT * 0.9), Vec3::ZERO);
        assert!(see(500.0).length() < see(5000.0).length());
        assert!((see(1e12) - b.haze).length() < 1e-3);
    }

    #[test]
    fn haze_is_blue_under_a_high_sun_and_red_under_a_low_one() {
        let mut b = Background {
            haze_amount: 1.0,
            haze: Vec3::ONE,
            sun_dir: Vec3::Y,
            ..Default::default()
        };
        let w = b.haze_weights(100.0);
        assert!(w.z > w.y && w.y > w.x, "{w}");
        b.sun_dir = Vec3::X;
        let w = b.haze_weights(100.0);
        assert!(w.x > w.y && w.y > w.z, "{w}");
        // Past the slider's range it stays a fraction.
        b.haze_amount = 100.0;
        let w = b.haze_weights(FARTHEST);
        assert!(w.min_element() >= 0.0 && w.max_element() <= 1.0, "{w}");
    }

    #[test]
    fn fog_lies_low() {
        let b = Background {
            haze_amount: 0.0,
            fog_amount: 0.5,
            fog_height: 2.0,
            ..Default::default()
        };
        let through = |height: f32| {
            let eye = Vec3::Y * height * BRYCE_UNIT;
            b.atmosphere(Vec3::ZERO, eye, Vec3::X, 100.0 * BRYCE_UNIT)
        };
        assert_eq!(through(0.0), b.fog);
        assert_eq!(through(3.0), Vec3::ZERO);
        // A level ray to infinity is a number, not NaN.
        assert!(b.color(Vec3::ZERO, Vec3::X).is_finite());
    }

    #[test]
    fn haze_takes_the_suns_colour_towards_it() {
        let b = Background {
            sun_dir: Vec3::X,
            sun_disc: Vec3::new(1.0, 0.0, 0.0),
            tint: 1.0,
            ..Default::default()
        };
        assert_eq!(b.tinted(Vec3::ONE, Vec3::X, true), b.sun_disc);
        assert_eq!(b.tinted(Vec3::ONE, Vec3::X, false), Vec3::ONE);
        assert_eq!(b.tinted(Vec3::ONE, Vec3::Y, true), Vec3::ONE);
    }

    #[test]
    fn a_sky_without_the_haze_flag_has_no_haze_or_fog() {
        let mut sky = SceneSky::new(None, Sky::default(), None);
        sky.sky.haze_amount = 2.0;
        sky.sky.fog_amount = 0.5;
        let off = Background::new(&sky);
        assert_eq!((off.haze_amount, off.fog_amount), (0.0, 0.0));
        sky.sky.set(flag::HAZE_OFF, true);
        sky.sky.show_atmosphere();
        let on = Background::new(&sky);
        assert_eq!((on.haze_amount, on.fog_amount), (2.0, 0.5));
    }

    #[test]
    fn a_scene_sky_gives_its_colours() {
        let sky = SceneSky::new(None, Sky::default(), None);
        let b = Background::new(&sky);
        assert!((b.sun_dir.length() - 1.0).abs() < 1e-5);
        assert!(b.zenith.is_finite() && b.horizon.is_finite());
    }

    #[test]
    fn cloud_sheets_cover_the_sky_above_the_horizon_only() {
        let mut sky = SceneSky::new(None, Sky::default(), None);
        sky.sky.set_mode(SkyMode::Custom);
        sky.sky.set(flag::CLOUDS, true);
        sky.sky.set(flag::CUMULUS, true);
        sky.sky.cloud_cover = 1.0;
        sky.sky.cloud_amplitude = 0.0;
        sky.sky.cloud_height = 20.0;
        sky.sky.cloud_frequency = 1.0;
        sky.sky.cumulus_color = Rgb([0.9, 0.1, 0.2]);
        sky.sky.haze_amount = 0.0;
        let tables = Arc::new(Tables::fallback());
        let clear = Background::new(&sky);
        let up = Vec3::new(0.3, 0.8, 0.5).normalize();
        // No texture, no clouds.
        assert!(clear.clone().with_clouds(&sky, &tables).clouds.is_none());
        sky.clouds[0] = Some(Texture {
            components: vec![Default::default()],
            ..Texture::default()
        });
        let cloudy = Background::new(&sky).with_clouds(&sky, &tables);
        // Full cover with no variation is solid cloud, apart from the dome wash and sun.
        let c = cloudy.color(Vec3::ZERO, up);
        assert!((c - clear.color(Vec3::ZERO, up)).length() > 0.1, "{c}");
        let down = Vec3::new(0.3, -0.8, 0.5).normalize();
        assert_eq!(
            cloudy.color(Vec3::ZERO, down),
            clear.color(Vec3::ZERO, down)
        );
        // Clouds only shade when the sky says so.
        assert_eq!(cloudy.cloud_sunlight(Vec3::ZERO, up), 1.0);
        sky.sky.set(flag::CLOUD_SHADOWS, true);
        let shaded = |sky: &SceneSky, d: Vec3| {
            Background::new(sky)
                .with_clouds(sky, &tables)
                .cloud_sunlight(Vec3::ZERO, d)
        };
        // Solid cloud lets nothing through; a sun below the horizon isn't behind any.
        assert_eq!(shaded(&sky, up), 0.0);
        assert_eq!(shaded(&sky, down), 1.0);
        // A clear patch of sheet still takes the sun's height off.
        sky.sky.cloud_cover = 0.0;
        sky.sky.cloud_amplitude = 0.0;
        assert!((shaded(&sky, up) - up.y).abs() < 1e-6);
        assert_eq!(clear.cloud_sunlight(Vec3::ZERO, up), 1.0, "no sheets");
        // Switched off, the sheet isn't drawn.
        sky.sky.set(flag::CUMULUS, false);
        assert!(
            Background::new(&sky)
                .with_clouds(&sky, &tables)
                .clouds
                .is_none()
        );
    }

    #[test]
    fn the_sunset_tint_halves_as_the_sun_climbs() {
        // A sun 1 / 14.43 up has half the pull of one on the horizon.
        let colors = |height: f32| {
            let mut sky = SceneSky::new(None, Sky::default(), None);
            sky.sky.cumulus_color = Rgb([0.0; 3]);
            sky.sun.direction = [
                f64::from((1.0 - height * height).sqrt()),
                height.into(),
                0.0,
            ];
            CloudColors::new(&sky, Vec3::ONE)
        };
        let height = 1.0 / DUSK_FALLOFF;
        let hue = f64::from((255.0 + 150.0 * height) as i32 % 255) / 255.0;
        let dusk = v(hls(hue, DUSK_LIGHTNESS, 1.0));
        let body = colors(height).body / (1.0 + BODY_GAIN * height);
        assert!((body - dusk * 0.5).length() < 1e-4, "{body} {dusk}");
    }

    #[test]
    fn a_cloud_texture_with_bumps_is_lit_by_the_sun() {
        let mut sky = SceneSky::new(None, Sky::default(), None);
        sky.sky.set(flag::CLOUDS, true);
        sky.sky.set(flag::STRATUS, true);
        sky.clouds[1] = Some(Texture {
            components: vec![Default::default()],
            ..Texture::default()
        });
        // Bryce's z runs the other way, so this sun is at its −0.8.
        sky.sun.direction = [0.0, 0.6, -0.8];
        let tables = Arc::new(Tables::fallback());
        let mut clouds = Clouds::new(&sky, Vec3::ONE, &tables).unwrap();
        clouds.sun_dir = Vec3::new(0.0, 0.6, 0.8);
        assert_eq!(clouds.bump_shade([0.0; 3]), 1.0, "no bumps");
        assert!((clouds.bump_shade([0.0, 0.1, 0.0]) - 1.12).abs() < 1e-6);
        assert!((clouds.bump_shade([0.0, 0.0, 0.1]) - 0.84).abs() < 1e-6);
        assert_eq!(clouds.bump_shade([0.0, 9.0, 0.0]), CLOUD_BUMP_MAX);
        assert_eq!(clouds.bump_shade([0.0, -9.0, 0.0]), CLOUD_BUMP_MIN);
    }

    #[test]
    fn turbulence_thins_the_sheets_in_patches() {
        let mut sky = SceneSky::new(None, Sky::default(), None);
        sky.sky.set(flag::CLOUDS, true);
        sky.sky.set(flag::CUMULUS, true);
        sky.clouds[0] = Some(Texture {
            components: vec![Default::default()],
            ..Texture::default()
        });
        sky.sky.wind_turbulence = 0.8;
        let tables = Arc::new(Tables::fallback());
        let broken = Clouds::new(&sky, Vec3::ONE, &tables).unwrap();
        let left: Vec<f64> = (0..50)
            .map(|i| broken.broken([0.013 * f64::from(i), 0.4], CUMULUS_BREAK_UP))
            .collect();
        // Never more than the strength taken away, never anything added, and it varies.
        assert!(
            left.iter().all(|&v| (0.2 - 1e-9..=1.0).contains(&v)),
            "{left:?}"
        );
        assert!(left.iter().any(|&v| (v - left[0]).abs() > 0.01), "{left:?}");
        for none in [0.0, f64::NAN] {
            sky.sky.wind_turbulence = none;
            let whole = Clouds::new(&sky, Vec3::ONE, &tables).unwrap();
            assert_eq!(whole.broken([0.3, 0.4], STRATUS_BREAK_UP), 1.0);
        }
    }
}
