//! `C3dBaseSky` / `C3dSunLight` payloads and `.bsk` sky libraries.
//! Layout: `docs/formats/sky.md`.

use crate::preview::{self, Preview};
use crate::reader::{OBJECT_HEADER, Payload};
use crate::texture::Texture;
use crate::{Result, Rgb};
use vybe_ccmf::CcmfFile;

/// Bryce's sky & atmosphere settings (one `C3dBaseSky` resource).
/// Field names follow the original animation channel names (`Sky_e*`).
#[derive(Debug, Clone, PartialEq, Default)]
// With serde (vybe3d project files), missing fields fall back to defaults so files stay readable
// as fields are added.
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
pub struct Sky {
    pub name: String,
    /// Raw mode/option bits; see docs/formats/sky.md. Use [`Sky::mode`] and friends to read them.
    pub flags: u32,
    pub cloud_height: f64,
    pub cumulus_color: Rgb,
    pub cirrus_color: Rgb,
    /// Cloud texture offset (scrolls with wind when animated).
    pub cloud_offset: [f64; 2],
    pub cloud_cover: f64,
    pub cloud_amplitude: f64,
    pub cloud_frequency: f64,
    /// Custom Sky mode's "Sky Color" (unused, left at the default blue, in the other modes).
    pub base_color: Rgb,
    /// Custom Sky mode's "Horizon Color".
    pub horizon_color: Rgb,
    /// "Sky Dome Color": a colour wash over the whole scene, not the colour at the zenith.
    pub dome_color: Rgb,
    /// The single background colour of [`SkyMode::AtmosphereOff`].
    pub default_color: Rgb,
    pub shadow_intensity: f64,
    pub ambient_color: Rgb,
    pub ambient_intensity: f64,
    pub haze_color: Rgb,
    pub haze_amount: f64,
    pub fog_color: Rgb,
    pub fog_height: f64,
    pub fog_amount: f64,
    pub moon_phase_angle: f64,
    pub moon_phase_es: f64,
    pub moon_phase_ta: f64,
    pub moon_phase_hardness: f64,
    pub base_illumination_scale: f64,
    pub max_illumination_scale: f64,
    pub link_color_blend: f64,
    pub link_value_blend: f64,
    pub ring_intensity: f64,
    pub ring_primary_width: f64,
    pub ring_secondary_width: f64,
    pub rainbow_distance: f64,
    pub rainbow_visibility: f64,
    pub rainbow_primary_width: f64,
    pub rainbow_secondary_width: f64,
    pub rainbow_ground_fade: f64,
    pub rainbow_ground_position: f64,
    pub rainbow_cloud_fade: f64,
    pub rainbow_cloud_position: f64,
    pub air_density: f64,
    pub wind_direction: f64,
    pub wind_speed: f64,
    pub wind_turbulence: f64,
    /// Resource ids of the two `C3dTexture`s that shape the cloud layers (0 = none).
    pub cloud_textures: [u32; 2],
    /// Per-channel animation track handles (43 entries, 0 = not animated).
    pub channels: Vec<u32>,
}

/// The four sky modes of the Sky & Fog palette, from the low bits of [`Sky::flags`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkyMode {
    /// Sky colours follow the sun's elevation.
    Soft,
    /// Like `Soft`, with darker tones.
    Darker,
    /// [`Sky::base_color`] and [`Sky::horizon_color`] regardless of the sun.
    Custom,
    /// A flat [`Sky::default_color`] background.
    AtmosphereOff,
}

impl SkyMode {
    pub const ALL: [SkyMode; 4] = [Self::Soft, Self::Darker, Self::Custom, Self::AtmosphereOff];

    pub fn name(self) -> &'static str {
        match self {
            Self::Soft => "Soft Sky",
            Self::Darker => "Darker Sky",
            Self::Custom => "Custom Sky",
            Self::AtmosphereOff => "Atmosphere Off",
        }
    }
}

/// Flag bits (docs/formats/sky.md).
pub mod flag {
    pub const ATMOSPHERE: u32 = 0x1;
    pub const SOFT: u32 = 0x2;
    pub const DARKER: u32 = 0x4;
    pub const CUSTOM: u32 = 0x8;
    pub const MODE_MASK: u32 = 0xf;
    pub const CLOUDS: u32 = 0x10;
    pub const CUMULUS: u32 = 0x20;
    pub const STRATUS: u32 = 0x40;
    pub const SUN_LINKED_TO_VIEW: u32 = 0x200;
    /// The sun looks bigger the lower it is.
    pub const SUN_GROWS_LOW: u32 = 0x10_0000;
    /// Coloured rings around the sun and moon; the second, wider one on top of the first.
    pub const RINGS: u32 = 0x1_0000;
    pub const SECOND_RING: u32 = 0x200_0000;
    /// The moon shows its picture, and a phase.
    pub const MOON_PICTURE: u32 = 0x2_0000;
    pub const MOON_PHASE: u32 = 0x4_0000;
    /// Haze and fog are drawn (and neither of the two bits below is set).
    pub const HAZE: u32 = 0x80;
    pub const HAZE_OFF: u32 = 0x400 | 0x800;
    /// The cloud layers shade whatever is under them.
    pub const CLOUD_SHADOWS: u32 = 0x1000;
    /// Haze / fog take the sun's colour looking towards it.
    pub const HAZE_SUN_TINT: u32 = 0x2000;
    pub const FOG_SUN_TINT: u32 = 0x20_0000;
    /// The cloud textures are read at fixed depths, not at their sheets' heights.
    pub const CLOUD_FIXED_SLICES: u32 = 0x40_0000;
}

impl Sky {
    pub fn mode(&self) -> SkyMode {
        match self.flags & flag::MODE_MASK {
            f if f & flag::ATMOSPHERE == 0 => SkyMode::AtmosphereOff,
            f if f & flag::CUSTOM != 0 => SkyMode::Custom,
            f if f & flag::DARKER != 0 => SkyMode::Darker,
            _ => SkyMode::Soft,
        }
    }

    pub fn set_mode(&mut self, m: SkyMode) {
        let bits = match m {
            SkyMode::Soft => flag::ATMOSPHERE | flag::SOFT,
            SkyMode::Darker => flag::ATMOSPHERE | flag::DARKER,
            SkyMode::Custom => flag::ATMOSPHERE | flag::CUSTOM,
            SkyMode::AtmosphereOff => 0,
        };
        self.flags = (self.flags & !flag::MODE_MASK) | bits;
    }

    pub fn has(&self, bit: u32) -> bool {
        self.flags & bit != 0
    }

    pub fn set(&mut self, bit: u32, on: bool) {
        if on {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }

    /// Whether haze and fog are drawn at all, whatever their amounts.
    pub fn atmosphere_shows(&self) -> bool {
        self.has(flag::HAZE) && !self.has(flag::HAZE_OFF)
    }

    /// Turns haze and fog on, for a sky whose amounts were just edited.
    pub fn show_atmosphere(&mut self) {
        self.set(flag::HAZE, true);
        self.set(flag::HAZE_OFF, false);
    }

    /// How far the cloud layers have drifted. Bryce works this out from the wind as an
    /// animation plays (@0x597540): without tracks for both the wind's direction and speed
    /// it's nowhere, whatever offset the sky has stored.
    pub fn drift(&self) -> [f64; 2] {
        let animated = |channel: usize| self.channels.get(channel).is_some_and(|id| *id != 0);
        if animated(WIND_DIRECTION_CHANNEL) && animated(WIND_SPEED_CHANNEL) {
            self.cloud_offset
        } else {
            [0.0; 2]
        }
    }

    /// Whether the cumulus / stratus cloud layers render (both need the master cloud bit).
    pub fn cloud_layers(&self) -> (bool, bool) {
        let on = self.has(flag::CLOUDS);
        (on && self.has(flag::CUMULUS), on && self.has(flag::STRATUS))
    }

    /// The colour the sky glows towards a sun at elevation `e` (its direction's y), and how
    /// tight that glow is: the higher the exponent, the closer to the sun it stays.
    pub fn sun_glow(&self, e: f64, disc: Rgb, halo: Rgb) -> (Rgb, f64) {
        let e = e.clamp(-1.0, 1.0);
        let below = 1.0 - e;
        // How much haze there is, 0..1: it widens the glow.
        let haze = if self.atmosphere_shows() {
            (self.haze_amount * 0.2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (color, exponent) = match self.mode() {
            SkyMode::Soft if e >= 0.0 => (
                hls((160.0 + 60.0 * below) / 255.0, 200.0 / 255.0, 1.0),
                3.0 - haze,
            ),
            SkyMode::Soft => (
                hls(220.0 / 255.0, (200.0 + 128.0 * e) / 255.0, 1.0 + e),
                3.0 - haze,
            ),
            SkyMode::Darker => {
                let color = if e >= 0.0 {
                    hls(
                        (140.0 + 115.0 * below) / 255.0,
                        (200.0 - 60.0 * below) / 255.0,
                        1.0,
                    )
                } else {
                    hls(1.0, (140.0 + 128.0 * e) / 255.0, 1.0 + e)
                };
                (color, 4.0 + 6.0 * below - 2.0 * haze)
            }
            SkyMode::Custom | SkyMode::AtmosphereOff => (halo, 6.0),
        };
        let color = Rgb(std::array::from_fn(|i| (color.0[i] + disc.0[i]) / 2.0));
        (color, exponent)
    }

    /// The angular radius of the sun's disc, in radians, at elevation `e`.
    pub fn sun_radius(&self, e: f64) -> f64 {
        let mut size = self.base_illumination_scale;
        if self.has(flag::SUN_GROWS_LOW) {
            let low = (1.0 - e.abs()).clamp(0.0, 1.0).powi(3);
            size += (self.max_illumination_scale - size) * low;
        }
        (size * 1.22).to_radians()
    }

    /// The sky colour Soft/Darker mode derives from the sun's elevation `e` (sun direction y,
    /// -1..1), before haze and the dome wash: an HLS colour whose hue swings from blue at noon
    /// to violet at the horizon, dimming to black once the sun is well below it.
    pub fn sun_sky_color(e: f64) -> Rgb {
        let e = e.clamp(-1.0, 1.0);
        let (h, l) = if e < 0.0 {
            (200.0 + 55.0 * e, (1.0 + 2.0 * e) * 64.0)
        } else {
            (200.0 - 55.0 * e, (1.0 + e) * 64.0)
        };
        if l <= 0.0 {
            return Rgb([0.0; 3]);
        }
        hls(h / 255.0, l / 255.0, 240.0 / 255.0)
    }

    /// The horizon glow Soft/Darker mode derives from the sun's elevation: deep red below the
    /// horizon, orange at sunset, pale yellow-white by midday.
    pub fn sun_horizon_color(e: f64) -> Rgb {
        let e = e.clamp(-1.0, 1.0);
        let c = if e < 0.0 {
            [e + 1.0, 0.0, 0.0]
        } else if e <= 0.5 {
            [1.0, e * 2.0, e]
        } else {
            [1.0, 1.0, (128.0 + (e * 2.0 - 1.0) * 127.0) / 255.0]
        };
        Rgb(c.map(|v| v as f32))
    }
}

/// HLS to RGB, all components 0..1 (the classic Foley & van Dam formulation).
pub fn hls(h: f64, l: f64, s: f64) -> Rgb {
    let m2 = if l <= 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let m1 = 2.0 * l - m2;
    let ch = |h: f64| {
        let h = h.rem_euclid(1.0) * 6.0;
        let v = if h < 1.0 {
            m1 + (m2 - m1) * h
        } else if h < 3.0 {
            m2
        } else if h < 4.0 {
            m1 + (m2 - m1) * (4.0 - h)
        } else {
            m1
        };
        v as f32
    };
    Rgb([ch(h + 1.0 / 3.0), ch(h), ch(h - 1.0 / 3.0)])
}

/// The sun (one `C3dSunLight` resource).
#[derive(Debug, Clone, PartialEq, Default)]
// With serde (vybe3d project files), missing fields fall back to defaults so files stay readable
// as fields are added.
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
pub struct SunLight {
    pub name: String,
    pub light_color: Rgb,
    pub intensity: f64,
    pub disc_color: Rgb,
    pub halo_color: Rgb,
    /// Unit vector towards the sun, Bryce world axes (y up).
    pub direction: [f64; 3],
    /// Resource id of a gel texture on the light (0 = none).
    pub gel_texture: u32,
}

/// One entry of a sky library: everything sharing a resource id.
#[derive(Debug, Clone, PartialEq)]
pub struct SkyPreset {
    pub id: u32,
    pub name: String,
    pub sky: Sky,
    pub sun: Option<SunLight>,
    /// The textures shaping the cumulus and stratus layers, where the library has them.
    pub clouds: [Option<Texture>; 2],
    /// Bryce's own rendered thumbnail of the preset (`skyprevcimage`).
    pub preview: Option<Preview>,
}

const SKY_BLOCK: usize = OBJECT_HEADER;
const SKY_LEN: usize = SKY_BLOCK + 0x438;
/// The animation channels of the wind (`Sky_eWindDir`, `Sky_eWindSpeed`).
const WIND_DIRECTION_CHANNEL: usize = 40;
const WIND_SPEED_CHANNEL: usize = 41;
const SKY_CHANNELS: usize = 43;

impl Sky {
    pub fn decode(data: &[u8]) -> Result<Self> {
        let p = Payload::new("C3dBaseSky", data, SKY_LEN)?;
        p.expect_version(SKY_BLOCK, &[2])?;
        let d = |o| p.f64(o);
        let c = |o| p.rgb(o);
        Ok(Self {
            name: p.object_name(),
            flags: p.u32(SKY_BLOCK + 4),
            cloud_height: d(0x110),
            cumulus_color: c(0x118),
            cirrus_color: c(0x124),
            cloud_offset: [d(0x130), d(0x138)],
            cloud_cover: d(0x140),
            cloud_amplitude: d(0x148),
            cloud_frequency: d(0x150),
            base_color: c(0x170),
            horizon_color: c(0x17c),
            dome_color: c(0x188),
            default_color: c(0x194),
            // Stored the other way round: 0 is a full shadow, 1 none.
            shadow_intensity: 1.0 - d(0x1a0),
            ambient_color: c(0x1a8),
            ambient_intensity: d(0x1b4),
            haze_color: c(0x1bc),
            haze_amount: d(0x1c8),
            fog_color: c(0x1d0),
            fog_height: d(0x1dc),
            fog_amount: d(0x1e4),
            cloud_textures: [p.u32(0x1f4), p.u32(0x1f8)],
            channels: (0..SKY_CHANNELS).map(|i| p.u32(0x1fc + 4 * i)).collect(),
            moon_phase_angle: d(0x2a8),
            moon_phase_es: d(0x2b0),
            moon_phase_ta: d(0x2b8),
            moon_phase_hardness: d(0x2c0),
            base_illumination_scale: d(0x2c8),
            max_illumination_scale: d(0x2d0),
            link_color_blend: d(0x2d8),
            link_value_blend: d(0x2e0),
            ring_intensity: d(0x2e8),
            ring_primary_width: d(0x2f0),
            ring_secondary_width: d(0x2f8),
            rainbow_distance: d(0x300),
            rainbow_visibility: d(0x308),
            rainbow_primary_width: d(0x310),
            rainbow_secondary_width: d(0x318),
            rainbow_ground_fade: d(0x320),
            rainbow_ground_position: d(0x328),
            rainbow_cloud_fade: d(0x330),
            rainbow_cloud_position: d(0x338),
            air_density: d(0x340),
            wind_direction: d(0x348),
            wind_speed: d(0x350),
            wind_turbulence: d(0x358),
        })
    }
}

/// `C3dSunLight` = object header + object block (0x178) + light block (0xC0) + sun block (0x40).
const LIGHT_BLOCK: usize = 0x280;
const SUN_BLOCK: usize = LIGHT_BLOCK + 0xc0;
const SUN_LEN: usize = SUN_BLOCK + 0x40;
/// The object flags word at 0x110, and its bit for a light that's switched on.
const OBJECT_FLAGS2: usize = 0x110;
pub const LIGHT_ON: u32 = 0x100;
/// In the same word, for lights: doesn't weaken with distance.
pub const LIGHT_NO_DIMMING: u32 = 0x400;
/// A "visible light".
pub const LIGHT_VISIBLE: u32 = 0x200;
/// Casts no shadows.
pub const LIGHT_NO_SHADOWS: u32 = 0x800;
/// Weakens with the square of the distance.
pub const LIGHT_SQUARED_DIMMING: u32 = 0x8000_0000;

impl SunLight {
    pub fn decode(data: &[u8]) -> Result<Self> {
        let p = Payload::new("C3dSunLight", data, SUN_LEN)?;
        p.expect_version(LIGHT_BLOCK, &[1])?;
        p.expect_version(SUN_BLOCK, &[1])?;
        Ok(Self {
            name: p.object_name(),
            light_color: p.rgb(LIGHT_BLOCK + 4),
            // A sun that's switched off lights nothing.
            intensity: if p.u32(OBJECT_FLAGS2) & LIGHT_ON != 0 {
                p.f64(LIGHT_BLOCK + 0x10)
            } else {
                0.0
            },
            gel_texture: p.u32(LIGHT_BLOCK + 0x2c),
            disc_color: p.rgb(SUN_BLOCK + 4),
            halo_color: p.rgb(SUN_BLOCK + 0x10),
            direction: p.vec3d(SUN_BLOCK + 0x1c),
        })
    }
}

/// Reads every preset in a `.bsk` sky library (or any CCmF file containing skies).
pub fn read_library(file: &CcmfFile) -> Result<Vec<SkyPreset>> {
    let resources = file.resources()?;
    let find = |ty: &str, id: u32| resources.iter().find(|r| r.type_name == ty && r.id == id);
    let mut out = Vec::new();
    for r in resources.iter().filter(|r| r.type_name == "C3dBaseSky") {
        let sky = Sky::decode(&file.resource_data(r)?)?;
        let sun = match find("C3dSunLight", r.id) {
            Some(s) => Some(SunLight::decode(&file.resource_data(s)?)?),
            None => None,
        };
        let name = match find("CPresetDescr", r.id) {
            Some(d) => {
                let b = file.resource_data(d)?;
                let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
                b[..end].iter().map(|&c| c as char).collect()
            }
            None => sky.name.clone(),
        };
        let preview = match find("skyprevcimage", r.id) {
            Some(i) => Some(Preview::decode(&file.resource_data(i)?, preview::SKY_SIZE)?),
            None => None,
        };
        let mut clouds = [None, None];
        for (slot, &id) in clouds.iter_mut().zip(&sky.cloud_textures) {
            if let Some(t) = find("C3dTexture", id).filter(|_| id != 0) {
                *slot = Some(Texture::decode(&file.resource_data(t)?)?);
            }
        }
        out.push(SkyPreset {
            clouds,
            id: r.id,
            name,
            sky,
            sun,
            preview,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sky_payload(big_endian: bool) -> Vec<u8> {
        let mut d = vec![0u8; SKY_LEN];
        let put32 = |d: &mut Vec<u8>, o: usize, v: u32| {
            d[o..o + 4].copy_from_slice(&if big_endian {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            })
        };
        let put64 = |d: &mut Vec<u8>, o: usize, v: f64| {
            d[o..o + 8].copy_from_slice(&if big_endian {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            })
        };
        put32(&mut d, 0, if big_endian { 0 } else { 1 });
        put32(&mut d, 4, 1);
        d[8..13].copy_from_slice(b"dusk!");
        put32(&mut d, SKY_BLOCK, 2);
        put32(&mut d, SKY_BLOCK + 4, 0x2f3);
        put64(&mut d, 0x1c8, 3.7);
        for (i, v) in [0.25f32, 0.5, 1.0].into_iter().enumerate() {
            put32(&mut d, 0x17c + 4 * i, v.to_bits());
        }
        put32(&mut d, 0x1f4, 0xabcd);
        put64(&mut d, 0x358, 0.8);
        d
    }

    #[test]
    fn clouds_only_drift_with_an_animated_wind() {
        let mut sky = Sky {
            cloud_offset: [100.0, -50.0],
            ..Default::default()
        };
        assert_eq!(sky.drift(), [0.0; 2]);
        sky.channels = vec![0; 43];
        sky.channels[WIND_SPEED_CHANNEL] = 7;
        assert_eq!(sky.drift(), [0.0; 2], "speed alone isn't enough");
        sky.channels[WIND_DIRECTION_CHANNEL] = 8;
        assert_eq!(sky.drift(), [100.0, -50.0]);
    }

    #[test]
    fn a_sun_thats_switched_off_has_no_light() {
        let mut data = vec![0u8; SUN_LEN];
        let mut put = |o: usize, v: u32| data[o..o + 4].copy_from_slice(&v.to_le_bytes());
        put(0, 1);
        put(LIGHT_BLOCK, 1);
        put(SUN_BLOCK, 1);
        data[LIGHT_BLOCK + 0x10..LIGHT_BLOCK + 0x18].copy_from_slice(&0.5f64.to_le_bytes());
        assert_eq!(SunLight::decode(&data).unwrap().intensity, 0.0);
        data[OBJECT_FLAGS2..OBJECT_FLAGS2 + 4].copy_from_slice(&LIGHT_ON.to_le_bytes());
        assert_eq!(SunLight::decode(&data).unwrap().intensity, 0.5);
    }

    #[test]
    fn decodes_both_byte_orders() {
        for be in [false, true] {
            let s = Sky::decode(&sky_payload(be)).unwrap();
            assert_eq!(s.name, "dusk!");
            assert_eq!(s.flags, 0x2f3);
            assert_eq!(s.haze_amount, 3.7);
            assert_eq!(s.horizon_color, Rgb([0.25, 0.5, 1.0]));
            assert_eq!(s.cloud_textures, [0xabcd, 0]);
            assert_eq!(s.wind_turbulence, 0.8);
            assert_eq!(s.shadow_intensity, 1.0, "a stored 0 is a full shadow");
            assert_eq!(s.channels.len(), 43);
        }
    }

    #[test]
    fn mode_bits() {
        let mut s = Sky::decode(&sky_payload(false)).unwrap();
        assert_eq!(s.flags & 0xf, 3);
        assert_eq!(s.mode(), SkyMode::Soft);
        for m in SkyMode::ALL {
            s.set_mode(m);
            assert_eq!(s.mode(), m);
            assert_eq!(s.flags & !0xf, 0x2f0, "other bits untouched");
        }
        assert_eq!(s.cloud_layers(), (true, true));
        s.set(flag::CLOUDS, false);
        assert_eq!(s.cloud_layers(), (false, false));
    }

    #[test]
    fn sun_driven_colours() {
        // Noon: saturated mid blue. Night: black.
        let noon = Sky::sun_sky_color(1.0).0;
        assert!(noon[2] > 0.9 && noon[0] < 0.1 && noon[1] > 0.4, "{noon:?}");
        assert_eq!(Sky::sun_sky_color(-0.6).0, [0.0; 3]);
        assert_eq!(Sky::sun_horizon_color(0.25).0, [1.0, 0.5, 0.25]);

        let mut sky = Sky::default();
        sky.set_mode(SkyMode::Darker);
        let white = Rgb([1.0; 3]);
        // The glow tightens as the sun sinks, and haze widens it again.
        let (_, high) = sky.sun_glow(1.0, white, white);
        let (color, low) = sky.sun_glow(0.0, white, white);
        assert!(low > high);
        assert!(color.0.iter().all(|&v| (0.5..=1.0).contains(&v)));
        sky.haze_amount = 2.0;
        sky.show_atmosphere();
        assert!(sky.sun_glow(0.0, white, white).1 < low);

        sky.base_illumination_scale = 1.0;
        sky.max_illumination_scale = 4.0;
        let fixed = sky.sun_radius(0.0);
        sky.set(flag::SUN_GROWS_LOW, true);
        assert!((sky.sun_radius(1.0) - fixed).abs() < 1e-9);
        assert!((sky.sun_radius(0.0) - 4.0 * fixed).abs() < 1e-9);
        let grey = hls(0.3, 0.5, 0.0).0;
        assert!(grey.iter().all(|&v| (v - 0.5).abs() < 1e-6));
        let red = hls(0.0, 0.5, 1.0).0;
        assert!((red[0] - 1.0).abs() < 1e-6 && red[1].abs() < 1e-6 && red[2].abs() < 1e-6);
    }

    #[test]
    fn rejects_short_or_wrong_version() {
        let d = sky_payload(false);
        assert!(Sky::decode(&d[..100]).is_err());
        let mut bad = d.clone();
        bad[SKY_BLOCK] = 9;
        assert!(Sky::decode(&bad).is_err());
        assert!(SunLight::decode(&d[..10]).is_err());
    }
}
