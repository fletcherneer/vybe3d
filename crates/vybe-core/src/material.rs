//! An object's surface: a Bryce material, the preset it came from, and what the viewport makes
//! of it. The material format is `docs/formats/material.md`.

use vybe_formats::Rgb;
use vybe_formats::material::{Material, MaterialPreset, Slots, Source, TextureRef};
use vybe_formats::picture::Picture;
use vybe_formats::preview::Preview;
use vybe_formats::texture::{ColorMap, Component, Filter, Noise, OUT_ALPHA, OUT_COLOR, Texture};

use crate::project::PresetRef;

/// The id of the picture the user put on an object themselves (see
/// [`ObjectMaterial::set_picture`]). Pictures from Bryce files have other ids; only the user's
/// own is saved in projects.
pub const OWN_PICTURE: u32 = u32::MAX;

/// Bryce's material flag for "channels may read textures".
const FLAG_TEXTURED: u32 = 0x40;

/// Ids of textures made in vybe3d start here, clear of those in Bryce's files.
const NEW_TEXTURE_IDS: u32 = 0xF000_0000;

/// What "New texture" starts from: soft two-colour noise.
pub fn new_texture() -> Texture {
    /// Smooth random noise, in three dimensions.
    const KERNEL: u8 = 6;
    const DIMS: u8 = 2;
    /// Cells of noise per unit of texture space.
    const SCALE: f32 = 30.0;
    /// A smooth clip, stretched to twice the contrast about the middle.
    const CONTRAST: Filter = Filter {
        kind: 12,
        n: 0,
        a: 2.0,
        b: -0.5,
    };
    /// The two-colour gradient.
    const TWO_COLOURS: u32 = 5;
    let mut c = Component {
        outputs: OUT_COLOR | OUT_ALPHA,
        noise: Noise {
            kernel: KERNEL,
            dims: DIMS,
            mode: 0,
            detail: 1,
        },
        filter: CONTRAST,
        scales: [SCALE; 3],
        map: ColorMap {
            mode: TWO_COLOURS,
            word: 0,
            colors: [[40, 60, 110], [230, 225, 200], [0; 3]],
        },
        ..Default::default()
    };
    c.rebuild_matrices();
    Texture {
        name: "New texture".into(),
        scale: [1.0; 3],
        outputs: OUT_COLOR | OUT_ALPHA,
        components: vec![c],
        ..Default::default()
    }
}

/// A Material Lab channel that can take its colour or value from a texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Channel {
    Diffuse,
    Ambient,
    Specular,
    Halo,
    Transparent,
    Diffusion,
    Ambience,
    Specularity,
    Metallicity,
    Transparency,
    Reflection,
    Bump,
    VolumeDensity,
}

impl Channel {
    pub const ALL: [Self; 13] = [
        Self::Diffuse,
        Self::Ambient,
        Self::Specular,
        Self::Halo,
        Self::Transparent,
        Self::Diffusion,
        Self::Ambience,
        Self::Specularity,
        Self::Metallicity,
        Self::Transparency,
        Self::Reflection,
        Self::Bump,
        Self::VolumeDensity,
    ];

    /// The channel's source and texture slots in `m`.
    pub fn get(self, m: &Material) -> (Source, Slots) {
        macro_rules! of {
            ($c:ident) => {
                (m.$c.source, m.$c.textures)
            };
        }
        match self {
            Self::Diffuse => of!(diffuse_color),
            Self::Ambient => of!(ambient_color),
            Self::Specular => of!(specular_color),
            Self::Halo => of!(halo_color),
            Self::Transparent => of!(transparent_color),
            Self::Diffusion => of!(diffusion),
            Self::Ambience => of!(ambience),
            Self::Specularity => of!(specularity),
            Self::Metallicity => of!(metallicity),
            Self::Transparency => of!(transparency),
            Self::Reflection => of!(reflection),
            Self::Bump => of!(bump),
            Self::VolumeDensity => of!(volume_density),
        }
    }

    fn get_mut(self, m: &mut Material) -> (&mut Source, &mut Slots) {
        macro_rules! of {
            ($c:ident) => {
                (&mut m.$c.source, &mut m.$c.textures)
            };
        }
        match self {
            Self::Diffuse => of!(diffuse_color),
            Self::Ambient => of!(ambient_color),
            Self::Specular => of!(specular_color),
            Self::Halo => of!(halo_color),
            Self::Transparent => of!(transparent_color),
            Self::Diffusion => of!(diffusion),
            Self::Ambience => of!(ambience),
            Self::Specularity => of!(specularity),
            Self::Metallicity => of!(metallicity),
            Self::Transparency => of!(transparency),
            Self::Reflection => of!(reflection),
            Self::Bump => of!(bump),
            Self::VolumeDensity => of!(volume_density),
        }
    }

    /// Drives the channel from `texture`, or with `None` from its own colour or value (the
    /// slot is left filled, so the texture can be switched back on).
    pub fn set_texture(self, m: &mut Material, texture: Option<TextureRef>) {
        let Some(texture) = texture else {
            *self.get_mut(m).0 = Source::Own;
            return;
        };
        // Channels showing the same texture share a column; a new texture takes a free one.
        let used: Vec<(u8, Option<TextureRef>)> = Self::ALL
            .iter()
            .filter(|&&c| c != self)
            .filter_map(|c| match c.get(m) {
                (Source::Column(n), slots) => Some((n, slots[0])),
                _ => None,
            })
            .collect();
        let column = used
            .iter()
            .find(|(_, t)| *t == Some(texture))
            .map(|&(n, _)| n)
            .or_else(|| (0..COLUMNS).find(|n| used.iter().all(|(u, _)| u != n)))
            .unwrap_or(0);
        let (source, slots) = self.get_mut(m);
        *source = Source::Column(column);
        *slots = [Some(texture), None, None];
        m.flags |= FLAG_TEXTURED;
    }
}

/// The Material Lab's texture columns, A to D.
const COLUMNS: u8 = 4;

/// How much each unit of a picture texture's scale adds to how often it repeats (@0x55f440).
const PICTURE_REPEATS_PER_SCALE: f64 = 17.0;

/// How many images a picture texture of this scale lays across its mapping.
pub fn picture_repeats(scale: f64) -> f64 {
    scale * PICTURE_REPEATS_PER_SCALE + 1.0
}

/// The scale that lays `repeats` images across the mapping.
pub fn picture_scale(repeats: f64) -> f64 {
    (repeats - 1.0) / PICTURE_REPEATS_PER_SCALE
}

/// Mapping mode that wraps a picture around the shape (Bryce's Parametric).
pub const PICTURE_WRAP: u32 = 2;
/// Mapping mode that lays a picture flat on the object from one side (Object Space).
pub const PICTURE_FLAT: u32 = 0;

/// Which channels a material's picture drives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PictureUse<'a> {
    pub picture: &'a Picture,
    pub diffuse: bool,
    pub ambient: bool,
    /// The image's transparent parts are see-through.
    pub transparency: bool,
}

/// The material on one object.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectMaterial {
    /// The library preset it started from (by library and name, so it relinks after a reload).
    /// `None` for an object that never had one applied.
    pub preset: Option<PresetRef>,
    pub material: Material,
    /// The average colour of the sphere in Bryce's preview of the preset. It stands in for a
    /// texture-driven diffuse colour the viewport can't draw (picture textures, or a preset
    /// whose texture isn't in the library).
    pub preview_color: Option<[f32; 3]>,
    /// The scene file in the library that [`ObjectMaterial::textures`] and the pictures came
    /// from, relative to the data directory: projects refer to it instead of copying them.
    pub origin: Option<String>,
    /// Procedural textures that came with the material, by resource id: a scene file carries
    /// its materials' textures itself. Looked up before the preset's library.
    pub textures: Vec<(u32, Texture)>,
    /// Textures the user changed or made, by resource id. They stand in for the originals and
    /// are saved in projects.
    pub edited: Vec<(u32, Texture)>,
    /// Picture textures that came with the material, likewise. Only the ray tracer draws them.
    pub pictures: Vec<(u32, Picture)>,
}

impl Default for ObjectMaterial {
    /// Bryce's material for a new object, with no preset.
    fn default() -> Self {
        Self {
            preset: None,
            material: Material::default(),
            preview_color: None,
            origin: None,
            textures: Vec::new(),
            edited: Vec::new(),
            pictures: Vec::new(),
        }
    }
}

impl ObjectMaterial {
    pub fn from_preset(library: &str, p: &MaterialPreset) -> Self {
        Self {
            preset: Some(PresetRef {
                library: library.into(),
                name: p.name.clone(),
                id: Some(p.id),
            }),
            material: p.material.clone(),
            preview_color: p.preview.as_ref().map(preview_color),
            origin: None,
            textures: Vec::new(),
            edited: Vec::new(),
            pictures: p.pictures.clone(),
        }
    }

    /// The material's own version of a texture: the user's edit, else what came with it.
    pub fn texture(&self, id: u32) -> Option<&Texture> {
        self.edited
            .iter()
            .chain(&self.textures)
            .find(|(i, _)| *i == id)
            .map(|(_, t)| t)
    }

    /// Makes `texture` the one `id` refers to on this object.
    pub fn edit_texture(&mut self, id: u32, texture: Texture) {
        match self.edited.iter_mut().find(|(i, _)| *i == id) {
            Some(e) => e.1 = texture,
            None => self.edited.push((id, texture)),
        }
    }

    /// Adds a texture of the user's own and returns its id. Nothing shows it until a channel
    /// is given it.
    pub fn add_texture(&mut self) -> u32 {
        let id = (NEW_TEXTURE_IDS..)
            .find(|&id| self.texture(id).is_none())
            .unwrap_or(NEW_TEXTURE_IDS);
        self.edited.push((id, new_texture()));
        id
    }

    /// A picture that came with the material (see [`ObjectMaterial::pictures`]).
    pub fn picture(&self, id: u32) -> Option<&Picture> {
        self.pictures.iter().find(|(i, _)| *i == id).map(|(_, p)| p)
    }

    /// The user's own picture, if they put one on.
    pub fn own_picture(&self) -> Option<&Picture> {
        self.picture(OWN_PICTURE)
    }

    pub fn own_picture_mut(&mut self) -> Option<&mut Picture> {
        self.pictures
            .iter_mut()
            .find(|(i, _)| *i == OWN_PICTURE)
            .map(|(_, p)| p)
    }

    /// Covers the object with `picture`, replacing the one it had: its colours give the diffuse
    /// and ambient colours.
    pub fn set_picture(&mut self, picture: Picture) {
        let see_through = self.picture_sees_through();
        self.remove_picture();
        self.pictures.push((OWN_PICTURE, picture));
        let m = &mut self.material;
        for c in [&mut m.diffuse_color, &mut m.ambient_color] {
            c.source = Source::Column(0);
            c.textures = [Some(TextureRef::Picture(OWN_PICTURE)), None, None];
        }
        m.flags |= FLAG_TEXTURED;
        if see_through {
            self.set_picture_see_through(true);
        }
    }

    /// Whether the user's picture cuts the surface away where the image is transparent.
    pub fn picture_sees_through(&self) -> bool {
        let t = &self.material.transparency;
        t.source.is_textured() && t.textures[0] == Some(TextureRef::Picture(OWN_PICTURE))
    }

    pub fn set_picture_see_through(&mut self, on: bool) {
        if on == self.picture_sees_through() || self.own_picture().is_none() {
            return;
        }
        let t = &mut self.material.transparency;
        if on {
            t.source = Source::Column(0);
            t.textures = [Some(TextureRef::Picture(OWN_PICTURE)), None, None];
            // The image alone decides what shows.
            t.value = 0.0;
        } else {
            t.source = Source::Own;
            t.textures = [None; 3];
        }
    }

    /// Takes the user's picture off: the channels it drove go back to their own settings.
    pub fn remove_picture(&mut self) {
        self.pictures.retain(|(i, _)| *i != OWN_PICTURE);
        let own = Some(TextureRef::Picture(OWN_PICTURE));
        let m = &mut self.material;
        for c in [&mut m.diffuse_color, &mut m.ambient_color] {
            if c.textures[0] == own {
                c.source = Source::Own;
                c.textures = [None; 3];
            }
        }
        if m.transparency.textures[0] == own {
            m.transparency.source = Source::Own;
            m.transparency.textures = [None; 3];
        }
    }

    /// The picture the viewport draws and the channels that take it: the diffuse colour's, else
    /// the ambient colour's, else the transparency's.
    pub fn picture_use(&self) -> Option<PictureUse<'_>> {
        let m = &self.material;
        let of = |source: Source, slots: &vybe_formats::material::Slots| match slots[0] {
            Some(TextureRef::Picture(id)) if source.is_textured() => Some(id),
            _ => None,
        };
        let channels = [
            of(m.diffuse_color.source, &m.diffuse_color.textures),
            of(m.ambient_color.source, &m.ambient_color.textures),
            of(m.transparency.source, &m.transparency.textures),
        ];
        let id = channels.iter().flatten().next().copied()?;
        let [diffuse, ambient, transparency] = channels.map(|c| c == Some(id));
        Some(PictureUse {
            picture: self.picture(id)?,
            diffuse,
            ambient,
            transparency,
        })
    }

    /// The material a new object starts with: Bryce's default, except that geometry with colours
    /// of its own (a DXF file's, a terrain's height tint) gets a white diffuse colour, so those
    /// show as they are.
    pub fn for_mesh(colors: &[[f32; 3]]) -> Self {
        if colors.iter().any(|c| *c != [1.0; 3]) {
            Self::with_color([1.0; 3])
        } else {
            Self::default()
        }
    }

    /// Bryce's default material with another diffuse colour (projects saved before materials
    /// stored only a colour).
    pub fn with_color(color: [f32; 3]) -> Self {
        let mut m = Self::default();
        m.material.diffuse_color.color = Rgb(color);
        m
    }

    /// Safe to render and edit, whatever a file held: numbers that aren't finite take the
    /// default material's value, and colours are clamped to 0..1.
    pub fn sanitized(mut self) -> Self {
        let d = Material::default();
        let m = &mut self.material;
        let num = |v: &mut f32, d: f32| {
            if !v.is_finite() {
                *v = d;
            }
        };
        let col = |c: &mut Rgb, d: Rgb| {
            for (v, d) in c.0.iter_mut().zip(d.0) {
                num(v, d);
                *v = v.clamp(0.0, 1.0);
            }
        };
        for (c, d) in [
            (&mut m.diffuse_color, &d.diffuse_color),
            (&mut m.ambient_color, &d.ambient_color),
            (&mut m.specular_color, &d.specular_color),
            (&mut m.halo_color, &d.halo_color),
            (&mut m.transparent_color, &d.transparent_color),
        ] {
            col(&mut c.color, d.color);
        }
        col(&mut m.volume_color, d.volume_color);
        for (v, d) in [
            (&mut m.diffusion, &d.diffusion),
            (&mut m.ambience, &d.ambience),
            (&mut m.specularity, &d.specularity),
            (&mut m.transparency, &d.transparency),
            (&mut m.reflection, &d.reflection),
            (&mut m.bump, &d.bump),
            (&mut m.metallicity, &d.metallicity),
            (&mut m.volume_density, &d.volume_density),
        ] {
            num(&mut v.value, d.value);
        }
        for (v, d) in [
            (&mut m.refraction, d.refraction),
            (&mut m.volume_edge, d.volume_edge),
            (&mut m.volume_sharpness, d.volume_sharpness),
            (&mut m.volume_quality, d.volume_quality),
        ] {
            num(v, d);
        }
        if let Some(c) = &mut self.preview_color {
            let mut rgb = Rgb(*c);
            col(&mut rgb, Rgb([0.5; 3]));
            *c = rgb.0;
        }
        self
    }

    /// The preset's name, or "Custom material".
    pub fn name(&self) -> &str {
        self.preset
            .as_ref()
            .map_or("Custom material", |p| p.name.as_str())
    }

    /// The colour that best stands for the surface: its diffuse colour, or Bryce's rendered
    /// colour when a texture decides it.
    pub fn base_color(&self) -> [f32; 3] {
        let d = &self.material.diffuse_color;
        match self.preview_color {
            Some(c) if d.source.is_textured() => c,
            _ => d.color.0,
        }
    }

    /// The procedural texture the viewport draws, and the channels that take it: the diffuse
    /// colour's texture, else the ambient colour's, else the transparency's. Channels using
    /// another texture column keep their own setting.
    pub fn texture_use(&self) -> Option<TextureUse> {
        let m = &self.material;
        let column = |source: Source| match source {
            Source::Column(c) => Some(c),
            _ => None,
        };
        // Whatever the column, the channel's texture sits in its first slot (`material.md`).
        let slot = |slots: &vybe_formats::material::Slots| match slots[0] {
            Some(TextureRef::Procedural(id)) => Some(id),
            _ => None,
        };
        let channels = [
            (column(m.diffuse_color.source), &m.diffuse_color.textures),
            (column(m.ambient_color.source), &m.ambient_color.textures),
            (column(m.transparency.source), &m.transparency.textures),
            (column(m.specular_color.source), &m.specular_color.textures),
            (column(m.bump.source), &m.bump.textures),
        ];
        let (texture, col) = channels
            .iter()
            .find_map(|&(c, slots)| Some((slot(slots)?, c?)))?;
        let uses = |i: usize| channels[i].0 == Some(col) && slot(channels[i].1) == Some(texture);
        Some(TextureUse {
            texture,
            diffuse: uses(0),
            ambient: uses(1),
            transparency: uses(2),
            specular: uses(3),
            bump: uses(4),
        })
    }

    /// The settings the viewport's preview shading uses.
    pub fn shading(&self) -> Shading {
        let m = &self.material;
        let base = self.base_color();
        let metal = m.metallicity.value.clamp(0.0, 1.0);
        let scale = |c: Rgb, k: f32| c.0.map(|v| v * k);
        // Metals tint their highlights with their own colour.
        let spec = scale(m.specular_color.color, m.specularity.value);
        let specular = std::array::from_fn(|i| spec[i] * (1.0 - metal + metal * base[i]));
        Shading {
            base,
            mesh_colors: self.preset.is_none(),
            diffusion: m.diffusion.value,
            ambient: scale(m.ambient_color.color, m.ambience.value),
            specular,
            metallicity: metal,
            reflection: m.reflection.value.clamp(0.0, 1.0),
            transparent: m.transparent_color.color.0,
            transparency: m.transparency.value.clamp(0.0, 1.0),
            ambience: m.ambience.value,
            specularity: m.specularity.value,
            bump: m.bump.value,
            shininess: shininess(m.halo_color.color),
            refraction: if m.flags & NO_REFRACTION_FLAG != 0 {
                1.0
            } else {
                m.refraction
            },
        }
    }
}

/// Which channels take their colour or value from the material's (first) procedural texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureUse {
    /// The texture's resource id in the preset's library file.
    pub texture: u32,
    pub diffuse: bool,
    pub ambient: bool,
    pub transparency: bool,
    /// The highlight takes the texture's colour (× specularity).
    pub specular: bool,
    /// The surface is bumped by the texture's value (× the bump amount).
    pub bump: bool,
}

/// What the viewport's preview shading needs from a material. Not Bryce's renderer: an
/// approximation that shows a material's colour, shine, reflection and see-through-ness.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shading {
    pub base: [f32; 3],
    /// Colours that come with the geometry (a DXF file's, a terrain's height tint) show until a
    /// material preset replaces them.
    pub mesh_colors: bool,
    pub diffusion: f32,
    /// Ambient colour × ambience: light the surface gives off even in shadow.
    pub ambient: [f32; 3],
    /// Specular colour × specularity, tinted by the base colour as metallicity rises.
    pub specular: [f32; 3],
    pub metallicity: f32,
    pub reflection: f32,
    pub transparent: [f32; 3],
    pub transparency: f32,
    /// The ambience on its own, for a texture that supplies the ambient colour.
    pub ambience: f32,
    /// The specularity on its own, for a texture that supplies the specular colour.
    pub specularity: f32,
    /// Bump height, for a texture that bumps the surface.
    pub bump: f32,
    /// The highlight's sharpness: Bryce's exponent 255·(1 − halo), so a bright halo colour
    /// spreads the highlight over the whole lit side (docs/formats/shading.md). The viewport
    /// uses the halo's average.
    pub shininess: f32,
    /// Refraction index, 1 when the material's no-refraction flag is set: see-through surfaces
    /// reflect more towards grazing angles the higher it is (Bryce's Fresnel term).
    pub refraction: f32,
}

/// Material flag: light passes straight through, unbent (docs/formats/shading.md).
const NO_REFRACTION_FLAG: u32 = 0x8;

/// Bryce's specular exponent for a halo colour, averaged over the channels.
fn shininess(halo: Rgb) -> f32 {
    /// Bryce's exponent at a black halo.
    const SHARPEST: f32 = 255.0;
    let h = halo.0.iter().sum::<f32>() / 3.0;
    SHARPEST * (1.0 - h.clamp(0.0, 1.0))
}

/// The middle of a material preview, where Bryce's sample sphere is, as a fraction of each side.
const SPHERE_MIDDLE: (f32, f32) = (0.3, 0.7);

/// The average colour of the middle of a preview (the sphere, away from sky and floor), 0..1.
pub fn preview_color(p: &Preview) -> [f32; 3] {
    let span = |len: usize| {
        let (a, b) = SPHERE_MIDDLE;
        let lo = (len as f32 * a) as usize;
        lo..((len as f32 * b) as usize).max(lo + 1).min(len)
    };
    let mut sum = [0u64; 3];
    let mut n = 0u64;
    for y in span(p.height) {
        for x in span(p.width) {
            let px = p.pixel(x, y);
            for i in 0..3 {
                sum[i] += u64::from(px[i]);
            }
            n += 1;
        }
    }
    sum.map(|s| s as f32 / (n.max(1) as f32 * 255.0))
}

#[cfg(test)]
mod channel_tests {
    use super::*;

    const A: TextureRef = TextureRef::Procedural(1);
    const B: TextureRef = TextureRef::Procedural(2);

    #[test]
    fn every_channel_takes_a_texture_and_gives_it_back() {
        for c in Channel::ALL {
            let mut m = Material::default();
            c.set_texture(&mut m, Some(A));
            assert_eq!(c.get(&m), (Source::Column(0), [Some(A), None, None]));
            assert_ne!(m.flags & FLAG_TEXTURED, 0);
            // No other channel changed.
            let others = Channel::ALL.iter().filter(|&&o| o != c);
            assert!(others.into_iter().all(|o| o.get(&m).0 == Source::Own));
            c.set_texture(&mut m, None);
            assert_eq!(c.get(&m), (Source::Own, [Some(A), None, None]));
        }
    }

    #[test]
    fn edited_textures_stand_in_for_the_originals() {
        let mut m = ObjectMaterial {
            textures: vec![(1, Texture::default())],
            ..Default::default()
        };
        let changed = new_texture();
        m.edit_texture(1, changed.clone());
        m.edit_texture(1, changed.clone());
        assert_eq!(m.edited.len(), 1);
        assert_eq!(m.texture(1), Some(&changed));
        assert_eq!(m.textures[0].1, Texture::default());
        let (a, b) = (m.add_texture(), m.add_texture());
        assert_ne!(a, b);
        assert!(m.texture(b).unwrap().is_valid());
    }

    #[test]
    fn channels_share_a_column_per_texture() {
        let mut m = Material::default();
        Channel::Diffuse.set_texture(&mut m, Some(A));
        Channel::Bump.set_texture(&mut m, Some(B));
        Channel::Ambient.set_texture(&mut m, Some(A));
        assert_eq!(Channel::Bump.get(&m).0, Source::Column(1));
        assert_eq!(Channel::Ambient.get(&m).0, Source::Column(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_formats::material::Source;

    fn preview(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Preview {
        Preview {
            width: w,
            height: h,
            rgb: (0..w * h).map(|i| f(i % w, i / w)).collect(),
            mask: vec![0; w * h],
        }
    }

    fn preset(name: &str, m: Material, p: Option<Preview>) -> MaterialPreset {
        MaterialPreset {
            pictures: Vec::new(),
            id: 1,
            name: name.into(),
            material: m,
            preview: p,
            textures: Vec::new(),
        }
    }

    #[test]
    fn a_preset_material_records_where_it_came_from() {
        let o = ObjectMaterial::from_preset("Metals", &preset("Gold", Material::default(), None));
        let p = o.preset.unwrap();
        assert_eq!(
            (p.library.as_str(), p.name.as_str(), p.id),
            ("Metals", "Gold", Some(1))
        );
    }

    #[test]
    fn preview_colour_averages_the_sphere_not_the_backdrop() {
        // A blue backdrop round a red sphere that covers the middle.
        let p = preview(96, 96, |x, y| {
            if (20..76).contains(&x) && (20..76).contains(&y) {
                [255, 0, 0]
            } else {
                [0, 0, 255]
            }
        });
        assert_eq!(preview_color(&p), [1.0, 0.0, 0.0]);
        // Tiny or empty previews don't panic or divide by zero.
        assert_eq!(preview_color(&preview(1, 1, |_, _| [255; 3])), [1.0; 3]);
        assert_eq!(preview_color(&preview(0, 0, |_, _| [0; 3])), [0.0; 3]);
    }

    #[test]
    fn a_textured_diffuse_colour_shows_as_bryces_render() {
        let mut m = Material::default();
        m.diffuse_color.color = Rgb([1.0; 3]);
        let grey = preview(96, 96, |_, _| [51, 102, 153]);
        let plain =
            ObjectMaterial::from_preset("Rocks", &preset("Flat", m.clone(), Some(grey.clone())));
        assert_eq!(
            plain.base_color(),
            [1.0; 3],
            "own colour wins when not textured"
        );
        m.diffuse_color.source = Source::Column(0);
        let rock = ObjectMaterial::from_preset("Rocks", &preset("Rock", m.clone(), Some(grey)));
        assert_eq!(rock.base_color(), [0.2, 0.4, 0.6]);
        assert_eq!(rock.name(), "Rock");
        assert_eq!(rock.preset.as_ref().unwrap().library, "Rocks");
        // Without a preview the stored colour is all there is.
        let bare = ObjectMaterial::from_preset("Rocks", &preset("Rock", m, None));
        assert_eq!(bare.base_color(), [1.0; 3]);
    }

    #[test]
    fn a_users_picture_goes_on_and_comes_off() {
        let picture = |name: &str| Picture {
            texture: vybe_formats::picture::PictureTexture {
                name: name.into(),
                mapping: PICTURE_WRAP,
                mirrored: false,
                scale: [0.04; 3],
                offset: [0.0; 3],
                image: 0,
            },
            image: std::sync::Arc::new(Preview {
                width: 1,
                height: 1,
                rgb: vec![[1, 2, 3]],
                mask: vec![0],
            }),
        };
        let mut m = ObjectMaterial::default();
        let before = m.clone();
        assert_eq!(m.picture_use(), None);
        m.set_picture_see_through(true);
        assert_eq!(m, before, "nothing to see through without a picture");

        m.set_picture(picture("a"));
        let u = m.picture_use().unwrap();
        assert!(u.diffuse && u.ambient && !u.transparency);
        assert!(m.material.flags & FLAG_TEXTURED != 0);
        m.set_picture_see_through(true);
        assert!(m.picture_use().unwrap().transparency);
        // Replacing keeps one picture, and the see-through choice.
        m.set_picture(picture("b"));
        assert_eq!(m.pictures.len(), 1);
        assert_eq!(m.own_picture().unwrap().texture.name, "b");
        assert!(m.picture_sees_through());
        m.set_picture_see_through(false);
        assert!(!m.picture_use().unwrap().transparency);

        m.remove_picture();
        assert_eq!(m.picture_use(), None);
        assert!(m.pictures.is_empty());
        assert_eq!(m.material.diffuse_color.source, Source::Own);
        assert_eq!(m.material.textures().count(), 0);
    }

    #[test]
    fn the_viewport_texture_follows_the_channels() {
        let mut m = Material::default();
        assert_eq!(
            ObjectMaterial::from_preset("L", &preset("P", m.clone(), None)).texture_use(),
            None
        );
        // Clouds: the ambient colour and the transparency take column A.
        m.ambient_color.source = Source::Column(0);
        m.ambient_color.textures[0] = Some(TextureRef::Procedural(7));
        m.transparency.source = Source::Column(0);
        m.transparency.textures[0] = Some(TextureRef::Procedural(7));
        let o = ObjectMaterial::from_preset("L", &preset("P", m.clone(), None));
        let want = TextureUse {
            texture: 7,
            diffuse: false,
            ambient: true,
            transparency: true,
            specular: false,
            bump: false,
        };
        assert_eq!(o.texture_use(), Some(want));
        // The diffuse colour's texture wins; a channel on another column keeps its own value.
        // A column B channel still keeps its texture in slot A, as every CD material does.
        m.diffuse_color.source = Source::Column(1);
        m.diffuse_color.textures[0] = Some(TextureRef::Procedural(9));
        let o = ObjectMaterial::from_preset("L", &preset("P", m.clone(), None));
        let want = TextureUse {
            texture: 9,
            diffuse: true,
            ambient: false,
            transparency: false,
            specular: false,
            bump: false,
        };
        assert_eq!(o.texture_use(), Some(want));
        // Highlights and bumps can take the same texture: a dark, shiny, bumpy preset.
        let mut shiny = m.clone();
        shiny.specular_color.source = Source::Column(1);
        shiny.specular_color.textures[0] = Some(TextureRef::Procedural(9));
        shiny.bump.source = Source::Column(1);
        shiny.bump.textures[0] = Some(TextureRef::Procedural(9));
        let o = ObjectMaterial::from_preset("L", &preset("P", shiny.clone(), None));
        let u = o.texture_use().unwrap();
        assert!(u.diffuse && u.specular && u.bump, "{u:?}");
        // On another column, or another texture, they keep their own.
        shiny.bump.source = Source::Column(2);
        shiny.specular_color.textures[0] = Some(TextureRef::Procedural(8));
        let o = ObjectMaterial::from_preset("L", &preset("P", shiny, None));
        let u = o.texture_use().unwrap();
        assert!(u.diffuse && !u.specular && !u.bump, "{u:?}");
        // Pictures and empty slots aren't drawn yet.
        m.diffuse_color.textures[0] = Some(TextureRef::Picture(9));
        m.ambient_color.textures[0] = None;
        m.transparency.textures[0] = None;
        let o = ObjectMaterial::from_preset("L", &preset("P", m, None));
        assert_eq!(o.texture_use(), None);
    }

    #[test]
    fn shading_follows_the_channels() {
        let mut m = Material::default();
        m.diffuse_color.color = Rgb([1.0, 0.5, 0.0]);
        m.specular_color.color = Rgb([1.0; 3]);
        m.specularity.value = 0.5;
        m.ambient_color.color = Rgb([0.0, 1.0, 0.0]);
        m.ambience.value = 0.25;
        m.reflection.value = 1.5; // out of range: clamped
        let mut o = ObjectMaterial::from_preset("L", &preset("P", m.clone(), None));
        let s = o.shading();
        assert_eq!(s.base, [1.0, 0.5, 0.0]);
        assert_eq!(s.ambient, [0.0, 0.25, 0.0]);
        assert_eq!(
            s.specular, [0.5; 3],
            "plastic highlights keep the light's colour"
        );
        assert_eq!(s.reflection, 1.0);
        assert!(
            !s.mesh_colors,
            "a preset replaces the geometry's own colours"
        );
        // A metal's highlight takes its colour.
        o.material.metallicity.value = 1.0;
        assert_eq!(o.shading().specular, [0.5, 0.25, 0.0]);
        // The halo sets the highlight's spread: black is Bryce's sharpest, white spreads it all over.
        o.material.halo_color.color = Rgb([0.0; 3]);
        assert_eq!(o.shading().shininess, 255.0);
        o.material.halo_color.color = Rgb([1.0, 0.5, 0.0]);
        assert_eq!(o.shading().shininess, 127.5);
        o.material.halo_color.color = Rgb([2.0; 3]);
        assert_eq!(o.shading().shininess, 0.0, "out-of-range halo clamps");
        // The refraction index, unless the material lets light through unbent.
        o.material.refraction = 1.33;
        assert_eq!(o.shading().refraction, 1.33);
        o.material.flags |= 0x8;
        assert_eq!(o.shading().refraction, 1.0);
        assert!(ObjectMaterial::default().shading().mesh_colors);
    }

    #[test]
    fn sanitizing_resets_bad_numbers_and_clamps_colours() {
        let mut o = ObjectMaterial::default();
        let m = &mut o.material;
        m.diffuse_color.color = Rgb([f32::NAN, 2.0, -1.0]);
        m.specularity.value = f32::INFINITY;
        m.bump.value = -0.5; // values keep their own ranges
        m.refraction = f32::NEG_INFINITY;
        o.preview_color = Some([f32::NAN, 1.5, 0.25]);
        let s = o.sanitized();
        assert_eq!(s.material.diffuse_color.color.0, [0.5, 1.0, 0.0]);
        assert_eq!(s.material.specularity.value, 0.0);
        assert_eq!(s.material.bump.value, -0.5);
        assert_eq!(s.material.refraction, 1.0);
        assert_eq!(s.preview_color, Some([0.5, 1.0, 0.25]));
        assert_eq!(
            ObjectMaterial::default().sanitized(),
            ObjectMaterial::default()
        );
    }

    #[test]
    fn untouched_objects_get_bryces_default() {
        let d = ObjectMaterial::default();
        assert_eq!(d.name(), "Custom material");
        assert_eq!(d.base_color(), [0.5; 3]);
        assert_eq!(d.shading().specular, [0.0; 3]);
        assert_eq!(ObjectMaterial::for_mesh(&[[1.0; 3]; 4]), d);
        assert_eq!(ObjectMaterial::for_mesh(&[]), d);
        let tinted = ObjectMaterial::for_mesh(&[[1.0; 3], [0.5, 0.4, 0.3]]);
        assert_eq!(tinted.base_color(), [1.0; 3], "own colours show unchanged");
        assert!(tinted.shading().mesh_colors);
        let c = ObjectMaterial::with_color([0.2, 0.4, 0.6]);
        assert_eq!(c.base_color(), [0.2, 0.4, 0.6]);
        assert_eq!(c.material.diffusion.value, 1.0);
    }
}
