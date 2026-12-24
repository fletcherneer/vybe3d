//! What rays see when they miss everything, and the haze and fog along the way. Bryce's own
//! atmosphere (@0x5913c0, @0x594620) isn't decoded yet: this is the viewport's preview model
//! (`vybe-app/src/scene.wgsl`) without its clouds, so the two agree.

use std::sync::Arc;

use glam::Vec3;
use vybe_core::scene::{BRYCE_UNIT, SceneSky};
use vybe_formats::Rgb;
use vybe_formats::sky::{Sky, SkyMode};
use vybe_formats::texture::Texture;
use vybe_materials::{Env, Tables, TextureEval};

/// Zenith and horizon colours for the sky's mode (docs/formats/sky.md). `e` is the sun's
/// elevation (direction y). The Soft/Darker fit comes from Bryce's own thumbnails of cloudless,
/// low-haze presets: the sun-driven colour is the zenith, lifted slightly towards white when the
/// sun is high. Darker mode differs mainly near the horizon.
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
    /// Draw the pale line along the horizon.
    pub horizon_line: bool,
    pub sun_disc: Vec3,
    pub sun_halo: Vec3,
    pub clouds: Option<Clouds>,
}

/// Texture-space units per Bryce unit of a cloud sheet, for a cloud frequency of 1.
const CLOUD_SCALE: f64 = 0.00256;
/// The slice of each layer's texture that Bryce takes (its third coordinate).
const CUMULUS_SLICE: f64 = 35_000.0 / 1024.0;
const STRATUS_SLICE: f64 = 10_000.0 / 1024.0;
/// How far the cumulus sheet lies above the cloud height; the stratus sheet is at it.
const CUMULUS_LIFT: f64 = 25_000.0 / 1024.0;
/// What Bryce adds to the stratus coordinates, so the layers don't line up.
const STRATUS_SHIFT: f64 = 360.3;

/// The sun disc's angular radius, in radians: solid within the first, gone at the second.
/// Measured against Bryce's Watertest render.
const SUN_DISC: (f32, f32) = (0.068, 0.074);
/// Soft and Darker skies have a thin pale line along the horizon: how quickly it fades going up
/// (in sine of the elevation), and how far it is from the zenith colour towards white.
const HORIZON_LINE_HEIGHT: f32 = 0.025;
const HORIZON_LINE_WHITE: f32 = 0.85;
/// The sun's elevations (its direction's y) over which clouds go from night to day, and how
/// much of their colour they keep at night.
const DUSK: (f32, f32) = (-0.3, 0.25);
const NIGHT_LIGHT: f32 = 0.1;

/// How much of its colour something lit only by the sky keeps, with the sun at elevation `e`
/// (its direction's y).
fn daylight(e: f32) -> f32 {
    let day = ((e - DUSK.0) / (DUSK.1 - DUSK.0)).clamp(0.0, 1.0);
    NIGHT_LIGHT + (1.0 - NIGHT_LIGHT) * day * day * (3.0 - 2.0 * day)
}

/// One cloud sheet: its texture and colour.
#[derive(Clone)]
struct Layer {
    texture: Arc<TextureEval>,
    /// Its colour where it's thinnest, and where it's solid.
    thin: Vec3,
    color: Vec3,
}

/// The sky's flat cloud sheets as Bryce's @0x5913c0 lays them out: the one its flags call
/// cumulus is high up, fading into the sun's colour towards the horizon, and the stratus one is
/// in front of it. The colouring is an approximation of Bryce's.
#[derive(Clone)]
pub struct Clouds {
    cumulus: Option<Layer>,
    stratus: Option<Layer>,
    tables: Arc<Tables>,
    height: f64,
    offset: [f64; 2],
    frequency: f64,
    cover: f64,
    amplitude: f64,
    /// The sun-lit colour the high sheet has near the horizon.
    glow: Vec3,
    /// How much daylight there is, 0..1.
    light: f32,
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
    fn new(sky: &SceneSky, tables: &Arc<Tables>) -> Option<Self> {
        let s = &sky.sky;
        let (cumulus, stratus) = s.cloud_layers();
        let sun_dir = sky.sun_dir();
        let light = daylight(sun_dir.y);
        let layer = |on: bool, texture: &Option<Texture>, thin: Rgb, color: Rgb| {
            texture.as_ref().filter(|_| on).map(|t| Layer {
                texture: Arc::new(TextureEval::new(t)),
                thin: v(thin),
                color: v(color),
            })
        };
        let out = Self {
            cumulus: layer(cumulus, &sky.clouds[0], s.cirrus_color, s.cumulus_color),
            stratus: layer(stratus, &sky.clouds[1], s.cirrus_color, s.cumulus_color),
            tables: tables.clone(),
            height: s.cloud_height,
            offset: s.cloud_offset,
            frequency: s.cloud_frequency,
            cover: s.cloud_cover,
            amplitude: s.cloud_amplitude,
            glow: v(Sky::sun_horizon_color(f64::from(sun_dir.y))),
            light,
        };
        (out.cumulus.is_some() || out.stratus.is_some()).then_some(out)
    }

    /// Where the ray from `eye` along `d` meets the sheet `lift` above the cloud height, in
    /// Bryce's texture coordinates.
    fn meet(&self, eye: Vec3, d: Vec3, lift: f64) -> [f64; 2] {
        // Bryce's frame: its units, z the other way.
        let unit = f64::from(BRYCE_UNIT);
        let e = [eye.x, eye.y, -eye.z].map(|c| f64::from(c) / unit);
        let t = (self.height + lift - e[1]).max(0.0) / f64::from(d.y);
        let scale = self.frequency * CLOUD_SCALE;
        [
            (e[0] + t * f64::from(d.x) + self.offset[0]) * scale,
            (e[2] - t * f64::from(d.z) + self.offset[1]) * scale,
        ]
    }

    fn value(&self, layer: &Layer, p: [f64; 3]) -> f64 {
        layer.texture.sample(&self.tables, p, &Env::default()).value
    }

    /// `sky` seen through the sheets, looking up along `d` from `eye`.
    fn over(&self, sky: Vec3, eye: Vec3, d: Vec3) -> Vec3 {
        let mut c = sky;
        let low = (1.0 - d.y).clamp(0.0, 1.0);
        if let Some(l) = &self.cumulus {
            let [u, w] = self.meet(eye, d, CUMULUS_LIFT);
            let value = self.value(l, [u + 0.5 * w, w, CUMULUS_SLICE]);
            let density = self.cover + (value - 0.5) * self.amplitude;
            let thick = density.clamp(0.0, 1.0) as f32;
            let color = l.thin.lerp(l.color, thick).lerp(self.glow, low * low) * self.light;
            c = c.lerp(color, density.clamp(0.0, 1.0) as f32);
        }
        if let Some(l) = &self.stratus {
            let [u, w] = self.meet(eye, d, 0.0);
            let value = self.value(l, [u + STRATUS_SHIFT, w + STRATUS_SHIFT, STRATUS_SLICE]);
            let density = self.cover + (2.0 * value - 1.0) * self.amplitude;
            // Thin cloud is white with the light through it; thick cloud shows its colour.
            let thick = density.clamp(0.0, 1.0) as f32;
            let color = l.thin.lerp(l.color, thick) * self.light;
            c = c.lerp(color, thick);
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
            horizon_line: false,
            sun_disc: Vec3::ONE,
            sun_halo: Vec3::new(1.0, 0.9, 0.7),
            clouds: None,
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
        let (zenith, horizon) = palette(s, sun_dir.y);
        Self {
            sun_dir,
            zenith: v(zenith),
            horizon: v(horizon),
            haze: v(s.haze_color),
            haze_amount: s.haze_amount as f32,
            fog: v(s.fog_color),
            fog_amount: s.fog_amount as f32,
            fog_height: s.fog_height as f32,
            wash: v(s.dome_color),
            flat: s.mode() == SkyMode::AtmosphereOff,
            horizon_line: matches!(s.mode(), SkyMode::Soft | SkyMode::Darker),
            sun_disc: v(sky.sun.disc_color),
            sun_halo: v(sky.sun.halo_color),
            clouds: None,
        }
    }

    /// Adds the sky's cloud sheets, evaluating their textures with `tables`.
    pub fn with_clouds(mut self, sky: &SceneSky, tables: &Arc<Tables>) -> Self {
        self.clouds = Clouds::new(sky, tables);
        self
    }

    /// How much haze colour replaces the sky looking `up` (sine of the elevation).
    fn haze_weight(&self, up: f32) -> f32 {
        let h = self.haze_amount;
        1.0 - (-h * h * 0.035 / up.max(0.03)).exp()
    }

    /// Haze lit from behind, looking towards a low sun.
    fn haze_glow(&self, d: Vec3) -> f32 {
        let toward = d.dot(self.sun_dir).max(0.0);
        let t = (self.sun_dir.y / 0.5).clamp(0.0, 1.0);
        let low_sun = 1.0 - t * t * (3.0 - 2.0 * t);
        let up = if self.sun_dir.y + 0.1 >= 0.0 {
            1.0
        } else {
            0.0
        };
        (self.haze_amount * 1.6).clamp(0.0, 1.0) * toward.powi(3) * low_sun * up
    }

    /// The sky seen from `eye` along the unit direction `d`.
    pub fn color(&self, eye: Vec3, d: Vec3) -> Vec3 {
        let up = d.y.clamp(0.0, 1.0);
        if self.flat {
            return self.zenith.lerp(self.haze, self.haze_weight(up));
        }
        let mut c = self.horizon.lerp(self.zenith, 1.0 - (-up * 20.0).exp());
        if let Some(clouds) = self.clouds.as_ref().filter(|_| d.y > 0.0) {
            c = clouds.over(c, eye, d);
        }
        let haze = self.haze_weight(up).max(self.haze_glow(d));
        c = c.lerp(self.haze, haze);
        if self.horizon_line && d.y > 0.0 {
            let line = self.zenith.lerp(Vec3::ONE, HORIZON_LINE_WHITE);
            c = c.lerp(line, (-up / HORIZON_LINE_HEIGHT).exp());
        }
        c += self.wash * 0.08;
        let ang = d.dot(self.sun_dir).clamp(-1.0, 1.0).acos();
        c += self.sun_halo * (-ang * 14.0).exp() * 0.25;
        let disc = ((SUN_DISC.1 - ang) / (SUN_DISC.1 - SUN_DISC.0)).clamp(0.0, 1.0);
        c.lerp(self.sun_disc * 1.5, disc * disc * (3.0 - 2.0 * disc))
    }

    /// `c` seen from `dist` away at height `y`: distance haze, then height fog.
    pub fn atmosphere(&self, c: Vec3, dist: f32, y: f32) -> Vec3 {
        let h = self.haze_amount;
        let hz = 1.0 - (-dist * (0.0005 + h * h * 0.0012)).exp();
        let far = self.horizon.lerp(self.haze, self.haze_weight(0.0));
        let mut c = c.lerp(far, hz);
        if self.fog_amount > 0.0 {
            let fh = (self.fog_height * 20.0).max(1.0);
            let f = self.fog_amount
                * (-y.max(0.0) / fh).exp()
                * (1.0 - (-dist.min(4000.0) * 0.002).exp());
            c = c.lerp(self.fog, f.clamp(0.0, 1.0));
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_formats::sky::flag;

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
    fn distance_fades_into_the_horizon() {
        let b = Background {
            haze_amount: 1.0,
            ..Default::default()
        };
        let near = b.atmosphere(Vec3::ZERO, 1.0, 0.0);
        let far = b.atmosphere(Vec3::ZERO, 100_000.0, 0.0);
        assert!(near.length() < 0.01);
        assert!(far.length() > 1.0);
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
        // Switched off, the sheet isn't drawn.
        sky.sky.set(flag::CUMULUS, false);
        assert!(
            Background::new(&sky)
                .with_clouds(&sky, &tables)
                .clouds
                .is_none()
        );
    }
}
