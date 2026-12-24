//! What rays see when they miss everything, and the haze and fog along the way. Bryce's own
//! atmosphere (@0x5913c0, @0x594620) isn't decoded yet: this is the viewport's preview model
//! (`vybe-app/src/scene.wgsl`) without its clouds, so the two agree.

use glam::Vec3;
use vybe_core::scene::SceneSky;
use vybe_formats::Rgb;
use vybe_formats::sky::{Sky, SkyMode};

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
#[derive(Debug, Clone, Copy, PartialEq)]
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
    pub sun_disc: Vec3,
    pub sun_halo: Vec3,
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
            sun_disc: Vec3::ONE,
            sun_halo: Vec3::new(1.0, 0.9, 0.7),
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
            sun_disc: v(sky.sun.disc_color),
            sun_halo: v(sky.sun.halo_color),
        }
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

    /// The sky seen along the unit direction `d`.
    pub fn color(&self, d: Vec3) -> Vec3 {
        let up = d.y.clamp(0.0, 1.0);
        if self.flat {
            return self.zenith.lerp(self.haze, self.haze_weight(up));
        }
        let mut c = self.horizon.lerp(self.zenith, 1.0 - (-up * 20.0).exp());
        let haze = self.haze_weight(up).max(self.haze_glow(d));
        c = c.lerp(self.haze, haze);
        c += self.wash * 0.08;
        let ang = d.dot(self.sun_dir).clamp(-1.0, 1.0).acos();
        c += self.sun_halo * (-ang * 14.0).exp() * 0.25;
        let disc = ((0.022 - ang) / (0.022 - 0.016)).clamp(0.0, 1.0);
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

    #[test]
    fn the_sky_runs_from_horizon_to_zenith() {
        let b = Background {
            haze_amount: 0.0,
            ..Default::default()
        };
        let away = Vec3::new(0.5, 0.0, 0.7).normalize();
        assert!((b.color(away) - b.horizon).length() < 1e-4);
        let up = b.color(Vec3::Y);
        assert!((up - b.zenith).length() < 0.05, "{up}");
    }

    #[test]
    fn the_sun_shows_in_the_sky() {
        let b = Background::default();
        let c = b.color(b.sun_dir);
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
        assert_eq!(b.color(Vec3::Y), b.zenith);
        assert_eq!(b.color(Vec3::X), b.zenith);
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
}
