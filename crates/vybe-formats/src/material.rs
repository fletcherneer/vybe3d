//! `C3dBaseMaterial` (surface materials) and `.mat` preset libraries.
//! Layout and evidence: `docs/formats/material.md`.

use crate::picture::{self, Picture};
use crate::preview::{self, Preview};
use crate::reader::{OBJECT_HEADER, Payload};
use crate::texture::{OUT_COLOR, Texture};
use crate::{Result, Rgb};
use vybe_ccmf::CcmfFile;

/// Where a channel's colour or value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Source {
    /// The channel's own colour or value.
    #[default]
    Own,
    /// A texture column of the Material Lab: 0 = A … 3 = D.
    Column(u8),
    /// A code whose meaning isn't known yet (2 and 4 blend two or three textures), kept as is.
    Other(u32),
}

impl Source {
    fn from_code(c: u32) -> Self {
        match c {
            0 => Self::Own,
            0x1000_0000 => Self::Column(0),
            0x2000_0000 => Self::Column(1),
            0x4000_0000 => Self::Column(2),
            0x8000_0000 => Self::Column(3),
            c => Self::Other(c),
        }
    }

    /// True when a texture, not the channel's own setting, decides the result.
    pub fn is_textured(self) -> bool {
        self != Self::Own
    }
}

/// A texture a channel uses, by its resource id in the same file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TextureRef {
    /// A procedural `C3dTexture` (tag `brtx`).
    Procedural(u32),
    /// A picture `CPictTexture` (tag `pctx`).
    Picture(u32),
    /// Another tag (none on the CD), kept so nothing is lost.
    Unknown { tag: u32, id: u32 },
}

const TAG_PROCEDURAL: u32 = u32::from_be_bytes(*b"brtx");
const TAG_PICTURE: u32 = u32::from_be_bytes(*b"pctx");

impl TextureRef {
    fn from_words(tag: u32, id: u32) -> Option<Self> {
        match tag {
            0 if id == 0 => None,
            TAG_PROCEDURAL => Some(Self::Procedural(id)),
            TAG_PICTURE => Some(Self::Picture(id)),
            tag => Some(Self::Unknown { tag, id }),
        }
    }

    pub fn id(self) -> u32 {
        match self {
            Self::Procedural(id) | Self::Picture(id) | Self::Unknown { id, .. } => id,
        }
    }
}

/// Texture slots of one channel.
pub type Slots = [Option<TextureRef>; 3];

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
pub struct ColorChannel {
    pub color: Rgb,
    pub source: Source,
    pub textures: Slots,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
pub struct ValueChannel {
    pub value: f32,
    pub source: Source,
    pub textures: Slots,
}

/// A Bryce surface material: the Material Lab's colour and value channels, plus volume settings.
// With serde (vybe3d project files), missing fields fall back to defaults so files stay readable
// as fields are added.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
pub struct Material {
    pub name: String,
    /// Channel 13, `MatFlags`. Bits [`VOLUME_MODES`] choose a volume mode; the rest aren't
    /// decoded yet.
    pub flags: u32,
    pub diffuse_color: ColorChannel,
    pub ambient_color: ColorChannel,
    pub specular_color: ColorChannel,
    /// The specular halo's colour (channel `SpecExp`).
    pub halo_color: ColorChannel,
    pub transparent_color: ColorChannel,
    pub diffusion: ValueChannel,
    pub ambience: ValueChannel,
    pub specularity: ValueChannel,
    pub transparency: ValueChannel,
    pub reflection: ValueChannel,
    pub bump: ValueChannel,
    pub metallicity: ValueChannel,
    pub volume_density: ValueChannel,
    pub volume_color: Rgb,
    /// Index of refraction, 0 to 2.55 on the CD (1.33 water, 1.52 glass).
    pub refraction: f32,
    pub volume_edge: f32,
    pub volume_sharpness: f32,
    pub volume_quality: f32,
}

impl Default for Material {
    /// The material Bryce gives a new object, as stored on the CD's untouched objects:
    /// mid grey, fully diffuse, a little ambience, no shine.
    fn default() -> Self {
        let own = |v: f32| ValueChannel {
            value: v,
            ..Default::default()
        };
        let colour = |v: [f32; 3]| ColorChannel {
            color: Rgb(v),
            ..Default::default()
        };
        Self {
            name: "Material".into(),
            flags: 0,
            diffuse_color: colour([0.5; 3]),
            ambient_color: colour([1.0; 3]),
            specular_color: colour([1.0; 3]),
            halo_color: colour([0.8; 3]),
            transparent_color: colour([1.0; 3]),
            diffusion: own(1.0),
            ambience: own(0.2),
            specularity: own(0.0),
            transparency: own(0.0),
            reflection: own(0.0),
            bump: own(0.0),
            metallicity: own(0.0),
            volume_density: own(0.0),
            volume_color: Rgb([1.0; 3]),
            refraction: 1.0,
            volume_edge: 0.0,
            volume_sharpness: 1.0,
            volume_quality: 0.75,
        }
    }
}

/// Flag bits that select a volume mode. Without one, Bryce's reader resets the volume settings
/// to their defaults (files often hold leftovers there), and so does [`Material::decode`].
pub const VOLUME_MODES: u32 = 0x700;

/// The material block starts after the object header; its fields are 4-byte words.
const BLOCK: usize = OBJECT_HEADER;
const LEN: usize = BLOCK + 0x2c8;
const COLOR_CHANNELS: usize = 2;
const COLOR_STRIDE: usize = 14;
const VALUE_CHANNELS: usize = 72;
const VALUE_STRIDE: usize = 10;
const VOLUME: usize = 152;

fn word(w: usize) -> usize {
    BLOCK + 4 * w
}

impl Material {
    pub fn decode(data: &[u8]) -> Result<Self> {
        let p = Payload::new("C3dBaseMaterial", data, LEN)?;
        p.expect_version(BLOCK, &[1])?;
        let slots = |w: usize| -> Slots {
            std::array::from_fn(|s| {
                TextureRef::from_words(p.u32(word(w + 2 * s)), p.u32(word(w + 2 * s + 1)))
            })
        };
        let colour = |c: usize| {
            let w = COLOR_CHANNELS + COLOR_STRIDE * c;
            ColorChannel {
                textures: slots(w),
                source: Source::from_code(p.u32(word(w + 6))),
                color: p.rgb(word(w + 7)),
            }
        };
        let value = |v: usize| {
            let w = VALUE_CHANNELS + VALUE_STRIDE * v;
            ValueChannel {
                textures: slots(w),
                source: Source::from_code(p.u32(word(w + 6))),
                value: p.f32(word(w + 7)),
            }
        };
        let mut m = Self {
            name: p.object_name(),
            flags: p.u32(word(1)),
            diffuse_color: colour(0),
            ambient_color: colour(1),
            specular_color: colour(2),
            halo_color: colour(3),
            transparent_color: colour(4),
            diffusion: value(0),
            ambience: value(1),
            specularity: value(2),
            transparency: value(3),
            reflection: value(4),
            bump: value(5),
            metallicity: value(6),
            volume_density: value(7),
            volume_color: p.rgb(word(VOLUME)),
            refraction: p.f32(word(VOLUME + 3)),
            volume_edge: p.f32(word(VOLUME + 4)),
            volume_sharpness: p.f32(word(VOLUME + 5)),
            volume_quality: p.f32(word(VOLUME + 6)),
        };
        // Bryce applies a value channel's filled slot whatever its source word says (volume
        // presets rely on it), so say what it does.
        for c in [
            &mut m.diffusion,
            &mut m.ambience,
            &mut m.specularity,
            &mut m.transparency,
            &mut m.reflection,
            &mut m.bump,
            &mut m.metallicity,
            &mut m.volume_density,
        ] {
            if c.source == Source::Own && c.textures[0].is_some() {
                c.source = Source::Column(0);
            }
        }
        if m.flags & VOLUME_MODES == 0 {
            let d = Self::default();
            m.volume_density.value = d.volume_density.value;
            m.volume_edge = d.volume_edge;
            m.volume_sharpness = d.volume_sharpness;
            m.volume_quality = d.volume_quality;
        }
        Ok(m)
    }

    /// `texture`, which this material refers to as `r`, as Bryce holds it: one that a colour
    /// channel reads has its colour output on, whatever the file says (traced). Its finishing
    /// step then makes a colour even for a texture saved without one.
    pub fn as_read(&self, r: TextureRef, texture: &Texture) -> Texture {
        let mut t = texture.clone();
        let coloured = [
            &self.diffuse_color,
            &self.ambient_color,
            &self.specular_color,
            &self.halo_color,
            &self.transparent_color,
        ]
        .into_iter()
        .any(|c| c.source != Source::Own && c.textures.contains(&Some(r)));
        if coloured {
            t.outputs |= OUT_COLOR;
        }
        t
    }

    /// Every channel's texture slots, colour channels first.
    pub fn textures(&self) -> impl Iterator<Item = TextureRef> + '_ {
        [
            &self.diffuse_color.textures,
            &self.ambient_color.textures,
            &self.specular_color.textures,
            &self.halo_color.textures,
            &self.transparent_color.textures,
            &self.diffusion.textures,
            &self.ambience.textures,
            &self.specularity.textures,
            &self.transparency.textures,
            &self.reflection.textures,
            &self.bump.textures,
            &self.metallicity.textures,
            &self.volume_density.textures,
        ]
        .into_iter()
        .flatten()
        .flatten()
        .copied()
    }
}

/// One entry of a material library: everything sharing a resource id.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialPreset {
    pub id: u32,
    pub name: String,
    pub material: Material,
    /// Bryce's own render of the material on a sphere (`matprevcimage`, 96 × 96).
    pub preview: Option<Preview>,
    /// The procedural textures the material's channels use, by resource id.
    pub textures: Vec<(u32, Texture)>,
    /// The picture textures they use, likewise.
    pub pictures: Vec<(u32, Picture)>,
}

impl MaterialPreset {
    /// The procedural texture with resource id `id`, if the preset carries it.
    pub fn texture(&self, id: u32) -> Option<&Texture> {
        self.textures.iter().find(|(i, _)| *i == id).map(|(_, t)| t)
    }
}

/// Reads every preset in a `.mat` material library.
pub fn read_library(file: &CcmfFile) -> Result<Vec<MaterialPreset>> {
    let resources = file.resources()?;
    let find = |ty: &str, id: u32| resources.iter().find(|r| r.type_name == ty && r.id == id);
    let mut out = Vec::new();
    for r in resources
        .iter()
        .filter(|r| r.type_name == "C3dBaseMaterial")
    {
        let material = Material::decode(&file.resource_data(r)?)?;
        let name = match find("CPresetDescr", r.id) {
            Some(d) => preset_name(&file.resource_data(d)?),
            None => String::new(),
        };
        // A few presets have an empty description; the material's own name stands in.
        let name = if name.is_empty() {
            material.name.trim().to_owned()
        } else {
            name
        };
        let preview = match find("matprevcimage", r.id) {
            Some(i) => Some(Preview::decode(
                &file.resource_data(i)?,
                preview::SWATCH_SIZE,
            )?),
            None => None,
        };
        let mut textures: Vec<(u32, Texture)> = Vec::new();
        for t in material.textures() {
            let TextureRef::Procedural(id) = t else {
                continue;
            };
            if textures.iter().any(|(i, _)| *i == id) {
                continue;
            }
            if let Some(res) = find("C3dTexture", id) {
                textures.push((id, Texture::decode(&file.resource_data(res)?)?));
            }
        }
        let mut pictures: Vec<(u32, Picture)> = Vec::new();
        for t in material.textures() {
            let TextureRef::Picture(id) = t else {
                continue;
            };
            if pictures.iter().any(|(i, _)| *i == id) {
                continue;
            }
            if let Some(res) = find("CPictTexture", id)
                && let Some(p) = picture::load(file, &resources, res)?
            {
                pictures.push((id, p));
            }
        }
        out.push(MaterialPreset {
            pictures,
            id: r.id,
            name,
            material,
            preview,
            textures,
        });
    }
    Ok(out)
}

/// A `CPresetDescr` name: NUL-terminated Latin-1, trimmed (some CD names end in a tab).
pub(crate) fn preset_name(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    b[..end]
        .iter()
        .map(|&c| c as char)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A payload with every field set to something recognisable.
    fn payload(big_endian: bool) -> Vec<u8> {
        let mut d = vec![0u8; LEN];
        let put = |d: &mut Vec<u8>, w: usize, v: u32| {
            let o = word(w);
            d[o..o + 4].copy_from_slice(&if big_endian {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            })
        };
        let f = |v: f32| v.to_bits();
        d[..4].copy_from_slice(&if big_endian { [0; 4] } else { [1, 0, 0, 0] });
        d[8..14].copy_from_slice(b"Brass\0");
        put(&mut d, 0, 1);
        put(&mut d, 1, 0x48);
        for c in 0..5 {
            let w = COLOR_CHANNELS + COLOR_STRIDE * c;
            for i in 0..3 {
                put(&mut d, w + 7 + i, f((4 * c + i) as f32 / 32.0));
            }
        }
        for v in 0..8 {
            put(
                &mut d,
                VALUE_CHANNELS + VALUE_STRIDE * v + 7,
                f(v as f32 / 16.0),
            );
        }
        // Diffuse colour from column A (a procedural texture), bump from a picture in column C,
        // and a three-texture blend on reflection.
        put(&mut d, COLOR_CHANNELS + 6, 0x1000_0000);
        put(&mut d, COLOR_CHANNELS, TAG_PROCEDURAL);
        put(&mut d, COLOR_CHANNELS + 1, 77);
        let bump = VALUE_CHANNELS + VALUE_STRIDE * 5;
        put(&mut d, bump + 6, 0x4000_0000);
        put(&mut d, bump, TAG_PICTURE);
        put(&mut d, bump + 1, 78);
        let refl = VALUE_CHANNELS + VALUE_STRIDE * 4;
        put(&mut d, refl + 6, 4);
        for s in 0..3 {
            put(&mut d, refl + 2 * s, TAG_PROCEDURAL);
            put(&mut d, refl + 2 * s + 1, 90 + s as u32);
        }
        for (i, v) in [0.9, 0.8, 0.7, 1.52, 0.25, 0.5, 0.6]
            .into_iter()
            .enumerate()
        {
            put(&mut d, VOLUME + i, f(v));
        }
        d
    }

    #[test]
    fn decodes_every_field_in_both_byte_orders() {
        for be in [false, true] {
            let m = Material::decode(&payload(be)).unwrap();
            assert_eq!(m.name, "Brass");
            assert_eq!(m.flags, 0x48);
            assert_eq!(m.diffuse_color.color, Rgb([0.0, 1.0 / 32.0, 2.0 / 32.0]));
            assert_eq!(
                m.transparent_color.color,
                Rgb([0.5, 17.0 / 32.0, 18.0 / 32.0])
            );
            assert_eq!(m.diffusion.value, 0.0);
            assert_eq!(m.metallicity.value, 6.0 / 16.0);
            // Flags 0x48 choose no volume mode, so the volume settings read as defaults.
            assert_eq!(m.volume_density.value, 0.0);
            assert_eq!(m.diffuse_color.source, Source::Column(0));
            assert_eq!(
                m.diffuse_color.textures,
                [Some(TextureRef::Procedural(77)), None, None]
            );
            assert_eq!(m.bump.source, Source::Column(2));
            assert_eq!(m.bump.textures[0], Some(TextureRef::Picture(78)));
            assert_eq!(m.reflection.source, Source::Other(4));
            assert_eq!(m.specularity.source, Source::Own);
            assert!(!m.specularity.source.is_textured());
            assert_eq!(m.volume_color, Rgb([0.9, 0.8, 0.7]));
            assert_eq!(m.refraction, 1.52);
            assert_eq!(
                (m.volume_edge, m.volume_sharpness, m.volume_quality),
                (0.0, 1.0, 0.75)
            );
            let ids: Vec<u32> = m.textures().map(TextureRef::id).collect();
            assert_eq!(ids, [77, 90, 91, 92, 78]);
        }
    }

    #[test]
    fn volume_settings_are_read_only_with_a_volume_mode() {
        let mut d = payload(false);
        d[word(1)..word(1) + 4].copy_from_slice(&0x248u32.to_le_bytes());
        let m = Material::decode(&d).unwrap();
        assert_eq!(m.volume_density.value, 7.0 / 16.0);
        assert_eq!(
            (m.volume_edge, m.volume_sharpness, m.volume_quality),
            (0.25, 0.5, 0.6)
        );
        // Colour and refraction are kept either way.
        let plain = Material::decode(&payload(false)).unwrap();
        assert_eq!(
            (plain.refraction, plain.volume_color),
            (m.refraction, m.volume_color)
        );
    }

    #[test]
    fn a_value_channels_filled_slot_is_in_use_whatever_its_source_says() {
        let mut d = payload(false);
        let put = |d: &mut Vec<u8>, w: usize, v: u32| {
            d[word(w)..word(w) + 4].copy_from_slice(&v.to_le_bytes());
        };
        let refl = VALUE_CHANNELS + VALUE_STRIDE * 4;
        put(&mut d, refl + 6, 0);
        put(&mut d, COLOR_CHANNELS + 6, 0);
        let m = Material::decode(&d).unwrap();
        assert_eq!(m.reflection.source, Source::Column(0));
        // Colours keep what the file says, and an empty slot stays the channel's own.
        assert_eq!(m.diffuse_color.source, Source::Own);
        assert_eq!(m.specularity.source, Source::Own);
    }

    #[test]
    fn source_codes() {
        assert_eq!(Source::from_code(0), Source::Own);
        assert_eq!(Source::from_code(0x2000_0000), Source::Column(1));
        assert_eq!(Source::from_code(0x8000_0000), Source::Column(3));
        assert_eq!(Source::from_code(2), Source::Other(2));
        assert!(Source::Other(2).is_textured());
    }

    #[test]
    fn unknown_texture_tags_are_kept() {
        assert_eq!(TextureRef::from_words(0, 0), None);
        assert_eq!(
            TextureRef::from_words(5, 6),
            Some(TextureRef::Unknown { tag: 5, id: 6 })
        );
        // A zero tag with an id is still something, not an empty slot.
        assert_eq!(
            TextureRef::from_words(0, 6),
            Some(TextureRef::Unknown { tag: 0, id: 6 })
        );
    }

    #[test]
    fn bad_payloads_are_errors() {
        let d = payload(false);
        assert!(Material::decode(&d[..LEN - 1]).is_err(), "short");
        assert!(Material::decode(&[]).is_err());
        let mut v = d.clone();
        v[BLOCK] = 2;
        assert!(Material::decode(&v).is_err(), "unknown version");
        let mut v = d;
        v[..4].copy_from_slice(&[7, 7, 7, 7]);
        assert!(Material::decode(&v).is_err(), "unknown byte order");
    }

    #[test]
    fn preset_names_are_trimmed() {
        assert_eq!(preset_name(b"Brushed Gold\t\0junk"), "Brushed Gold");
        assert_eq!(preset_name(b"no terminator"), "no terminator");
        assert_eq!(preset_name(b""), "");
    }

    #[test]
    fn the_default_is_bryces_new_object_material() {
        let m = Material::default();
        assert_eq!(m.diffuse_color.color, Rgb([0.5; 3]));
        assert_eq!((m.diffusion.value, m.specularity.value), (1.0, 0.0));
        assert_eq!(m.refraction, 1.0);
        assert_eq!(m.textures().count(), 0);
    }

    #[test]
    fn a_texture_a_colour_channel_reads_gets_its_colour_output() {
        let (r, other) = (TextureRef::Procedural(7), TextureRef::Procedural(8));
        let mut m = Material::default();
        m.ambient_color.textures[0] = Some(r);
        m.bump.textures[0] = Some(other);
        m.bump.source = Source::Column(0);
        let t = Texture::default();
        // A slot the channel doesn't take its colour from changes nothing.
        assert_eq!(m.as_read(r, &t).outputs, 0);
        m.ambient_color.source = Source::Column(0);
        assert_eq!(m.as_read(r, &t).outputs, OUT_COLOR);
        // Nor does a value channel.
        assert_eq!(m.as_read(other, &t).outputs, 0);
    }
}
