//! `.vybe` project files: a zip holding
//!
//! ```text
//! manifest.json    format name + version, the app that wrote it
//! scene.json       objects (layer order, each with its material), sky, camera
//! thumbnail.png    a small render of the viewport (optional)
//! meshes/N.mesh    geometry the project embeds (files imported from outside the Bryce library)
//! ```
//!
//! Primitives are stored by name, and Bryce library assets by their path in the user's own
//! imported library. They're referenced rather than embedded, so a project never contains data
//! from the Bryce CD and can be shared freely. The records here are the file's schema,
//! deliberately separate from the in-memory types: internal refactors can't silently change the
//! file format. Spec: docs/formats/vybe.md.

use std::collections::HashMap;
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::sync::Arc;

use vybe_formats::picture::{Picture, PictureTexture};
use vybe_formats::preview::Preview;

use crate::br3::SceneTextures;
use crate::error::{Context, Result, bail, ensure};
use crate::import::MAX_PICTURE_SIDE;
use crate::material::OWN_PICTURE;
use crate::terrain::{self, Terrain};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use vybe_formats::material::Material;
use vybe_formats::sky::{Sky, SunLight};
use vybe_formats::texture::Texture;
use zip::write::SimpleFileOptions;

use crate::material::ObjectMaterial;
use crate::mesh::{Mesh, Primitive};
use crate::plane::PlaneKind;
use crate::scene::{Dimming, Group, Light, LightKind, Object, ObjectId, Scene, SceneSky, Source};

pub const EXTENSION: &str = "vybe";
const FORMAT: &str = "vybe3d project";
/// 2 added object materials (version 1 stored a colour per object; it still loads).
/// 3 added infinite planes (`"kind": "plane"` sources), which older readers can't show.
/// 4 added object skew (shear from scene files), `ground: false` and lights, which older
/// readers would drop.
const VERSION: u32 = 10;

const MANIFEST: &str = "manifest.json";
const SCENE: &str = "scene.json";
const THUMBNAIL: &str = "thumbnail.png";

// Caps on what we'll read from an entry, whatever its header claims (zip bombs, corrupt files).
const MAX_JSON: u64 = 64 << 20;
const MAX_MESH: u64 = 1 << 30;
const MAX_THUMBNAIL: u64 = 8 << 20;
const MAX_PICTURE: u64 = 64 << 20;

// ------------------------------------------------------------------ schema

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    #[serde(default)]
    generator: String,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct SceneDoc {
    /// Bottom layer first.
    objects: Vec<ObjectDoc>,
    sky: Option<SkyDoc>,
    camera: Option<CameraDoc>,
    /// Version 4: `false` when there's no ground at y = 0 without a ground plane (opened Bryce
    /// scenes). Absent means there is.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    ground: bool,
    /// Version 4: lights besides the sun.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    lights: Vec<LightDoc>,
}

#[derive(Serialize, Deserialize)]
struct LightDoc {
    name: String,
    /// `point` or `spot`.
    kind: String,
    /// A spotlight's falloff towards its edge.
    #[serde(default)]
    falloff: f32,
    color: [f32; 3],
    intensity: f32,
    /// The light's own space to the world, a 4 × 4 matrix as four columns.
    matrix: [[f32; 4]; 4],
    #[serde(default = "yes")]
    visible: bool,
    /// How it weakens with distance: `linear` (when absent), `squared` or `none`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dimming: Option<String>,
    #[serde(default = "yes")]
    shadows: bool,
    /// A "visible light": the material the lamp's ball wears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    glow: Option<Box<Material>>,
    /// Version 10: a radial light's gel. Its textures are kept like an object's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gel: Option<Box<MaterialDoc>>,
}

impl From<&Light> for LightDoc {
    fn from(l: &Light) -> Self {
        let (kind, falloff) = match l.kind {
            LightKind::Point => ("point", 0.0),
            LightKind::Spot { falloff } => ("spot", falloff),
        };
        Self {
            name: l.name.clone(),
            kind: kind.into(),
            falloff,
            color: l.color,
            intensity: l.intensity,
            matrix: l.matrix.to_cols_array_2d(),
            visible: l.visible,
            dimming: match l.dimming {
                Dimming::Linear => None,
                Dimming::Squared => Some("squared".into()),
                Dimming::None => Some("none".into()),
            },
            shadows: l.casts_shadows,
            glow: l.glow.clone(),
            gel: l.gel.as_deref().map(|m| {
                let mut doc = MaterialDoc::from(m);
                match &m.origin {
                    Some(path) => doc.scene = Some(path.clone()),
                    None => doc.textures = m.textures.clone(),
                }
                Box::new(doc)
            }),
        }
    }
}

impl LightDoc {
    fn into_light(self) -> Result<Light> {
        let kind = match self.kind.as_str() {
            "point" => LightKind::Point,
            "spot" => LightKind::Spot {
                falloff: self.falloff,
            },
            other => bail!("light \"{}\": unknown kind {other:?}", self.name),
        };
        let dimming = match self.dimming.as_deref() {
            None | Some("linear") => Dimming::Linear,
            Some("squared") => Dimming::Squared,
            Some("none") => Dimming::None,
            Some(other) => bail!("light \"{}\": unknown dimming {other:?}", self.name),
        };
        let finite = self
            .color
            .iter()
            .chain(&[self.intensity, self.falloff])
            .all(|v| v.is_finite())
            && self.matrix.iter().flatten().all(|v| v.is_finite());
        ensure!(finite, "light \"{}\" has invalid settings", self.name);
        Ok(Light {
            name: self.name,
            kind,
            color: self.color,
            intensity: self.intensity,
            matrix: glam::Mat4::from_cols_array_2d(&self.matrix),
            visible: self.visible,
            dimming,
            casts_shadows: self.shadows,
            glow: self.glow,
            gel: self.gel.map(|d| Box::new(ObjectMaterial::from(*d))),
        })
    }
}

fn is_true(b: &bool) -> bool {
    *b
}

#[derive(Serialize, Deserialize)]
struct ObjectDoc {
    id: u64,
    name: String,
    source: SourceDoc,
    position: [f32; 3],
    /// Degrees, applied Y, then X, then Z.
    rotation: [f32; 3],
    scale: [f32; 3],
    /// Version 4: shear applied before scaling, columns of a 3×3 matrix; absent means none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skew: Option<[[f32; 3]; 3]>,
    /// Version 2. Older files have only `color`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    material: Option<MaterialDoc>,
    /// Version 1: the object's colour, before materials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color: Option<[f32; 3]>,
    #[serde(default = "yes")]
    visible: bool,
    #[serde(default)]
    locked: bool,
    /// Version 7: the model this is a part of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<GroupDoc>,
    /// The object opens a hole in the ground.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cuts_ground: bool,
    /// Version 10: the primitive an embedded mesh was cut from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cut_from: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct GroupDoc {
    id: u64,
    name: String,
}

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum SourceDoc {
    Primitive {
        name: String,
    },
    /// Path relative to the user's Bryce data directory, `/`-separated.
    Library {
        path: String,
    },
    /// An infinite plane, by [`PlaneKind::name`]: its geometry is implied.
    Plane {
        name: String,
    },
    /// Name of a mesh entry in this zip.
    Embedded {
        mesh: String,
    },
    /// Version 8: an edited terrain; `grid` names a zip entry of `size`² little-endian u16
    /// heights.
    Terrain {
        grid: String,
        size: usize,
        clip: [u16; 2],
        #[serde(default)]
        lattice: bool,
    },
}

/// The scene's sky: every setting, plus which preset it started from.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct SkyDoc {
    preset: Option<PresetRef>,
    sky: Sky,
    sun: SunLight,
    /// Version 7: the library scene the sky came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<String>,
    /// Version 7: cloud textures with no library file to refer to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clouds: Option<[Option<Texture>; 2]>,
}

impl From<&SceneSky> for SkyDoc {
    fn from(s: &SceneSky) -> Self {
        Self {
            preset: s.preset.clone(),
            sky: s.sky.clone(),
            sun: s.sun.clone(),
            origin: s.origin.clone(),
            // A preset's or a library scene's are read back from the library.
            clouds: (s.preset.is_none()
                && s.origin.is_none()
                && s.clouds.iter().any(Option::is_some))
            .then(|| s.clouds.clone()),
        }
    }
}

impl From<SkyDoc> for SceneSky {
    fn from(d: SkyDoc) -> Self {
        let mut sky = SceneSky::new(d.preset, d.sky, Some(d.sun));
        sky.origin = d.origin;
        if let Some(clouds) = d.clouds {
            sky.clouds = clouds.map(|t| t.filter(Texture::is_valid));
        }
        sky
    }
}

/// An object's material: every setting, plus which preset it started from.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct MaterialDoc {
    preset: Option<PresetRef>,
    material: Material,
    #[serde(default)]
    preview_color: Option<[f32; 3]>,
    /// Version 5: the user's own picture. Pictures from Bryce files are never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    picture: Option<PictureDoc>,
    /// Version 6: the library scene file the textures and pictures are read from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scene: Option<String>,
    /// Version 6: textures and pictures of a scene from outside the library, stored here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    textures: Vec<(u32, Texture)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pictures: Vec<(u32, PictureDoc)>,
    /// Version 9: textures changed or made in vybe3d.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    edited: Vec<(u32, Texture)>,
}

fn is_zero(v: &[f64; 3]) -> bool {
    *v == [0.0; 3]
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct PictureDoc {
    name: String,
    mapping: u32,
    /// Every other repeat turned over; absent when not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    mirrored: bool,
    scale: [f64; 3],
    /// Shift in images; absent when there is none.
    #[serde(default, skip_serializing_if = "is_zero")]
    offset: [f64; 3],
    /// The entry holding the image, a PNG with alpha.
    image: String,
}

impl From<&ObjectMaterial> for MaterialDoc {
    fn from(m: &ObjectMaterial) -> Self {
        Self {
            preset: m.preset.clone(),
            material: m.material.clone(),
            preview_color: m.preview_color,
            picture: None,
            scene: None,
            textures: Vec::new(),
            pictures: Vec::new(),
            edited: m.edited.clone(),
        }
    }
}

impl From<MaterialDoc> for ObjectMaterial {
    fn from(d: MaterialDoc) -> Self {
        ObjectMaterial {
            preset: d.preset,
            material: d.material,
            preview_color: d.preview_color,
            origin: d.scene,
            textures: d.textures,
            edited: d.edited,
            pictures: Vec::new(),
        }
        .sanitized()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct PresetRef {
    /// Library name, e.g. "Sky Presets" or "Sky 3".
    pub library: String,
    pub name: String,
    /// The preset's resource id in its library file. Names aren't unique (many CD libraries
    /// call every preset the same), ids are. Missing in projects saved before it was recorded:
    /// those find the preset by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct CameraDoc {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: [f32; 3],
    pub fov_deg: f32,
    /// Version 4: lens shift; absent means none.
    #[serde(default, skip_serializing_if = "no_shift")]
    pub shift: [f32; 2],
    /// Version 4: radians of roll; absent means level.
    #[serde(default, skip_serializing_if = "level")]
    pub roll: f32,
}

fn level(roll: &f32) -> bool {
    *roll == 0.0
}

fn no_shift(s: &[f32; 2]) -> bool {
    *s == [0.0; 2]
}

/// An RGBA image, row-major.
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Everything a save writes.
pub struct Project<'a> {
    pub scene: &'a Scene,
    pub camera: Option<CameraDoc>,
    pub thumbnail: Option<&'a Thumbnail>,
}

/// A project read back from disk.
pub struct Loaded {
    /// Nothing selected; object ids as saved (clashes fixed).
    pub scene: Scene,
    pub camera: Option<CameraDoc>,
    /// Library assets that couldn't be found (placeholders stand in for them).
    pub missing: Vec<String>,
}

/// Supplies geometry for the objects a project refers to.
pub trait Assets {
    fn primitive(&mut self, p: Primitive) -> Arc<Mesh>;
    /// `path` is relative to the Bryce data directory.
    fn library(&mut self, path: &str) -> Result<Arc<Mesh>>;
    /// The textures of a scene file, `path` likewise relative to the data directory.
    fn scene_textures(&mut self, path: &str) -> Result<SceneTextures>;
}

/// Reads the textures and pictures of materials that refer to a library scene and don't have
/// them yet. Returns the scene files that couldn't be read; their references are kept.
pub fn attach_scene_textures(scene: &mut Scene, assets: &mut dyn Assets) -> Vec<String> {
    let mut read: HashMap<String, Option<SceneTextures>> = HashMap::new();
    let mut missing = Vec::new();
    let materials = scene
        .objects
        .iter_mut()
        .map(|o| &mut o.material)
        .chain(scene.lights.iter_mut().filter_map(|l| l.gel.as_deref_mut()));
    for material in materials {
        let Some(path) = material.origin.clone() else {
            continue;
        };
        let found = read.entry(path.clone()).or_insert_with(|| {
            let found = assets.scene_textures(&path).ok();
            if found.is_none() {
                missing.push(path.clone());
            }
            found
        });
        if let Some(t) = found {
            t.attach(material);
        }
    }
    if let Some(sky) = &mut scene.sky
        && let Some(path) = sky.origin.clone()
    {
        let found = read.remove(&path).unwrap_or_else(|| {
            let found = assets.scene_textures(&path).ok();
            if found.is_none() {
                missing.push(path.clone());
            }
            found
        });
        if let Some(t) = found {
            t.attach_clouds(sky);
        }
    }
    missing
}

// ------------------------------------------------------------------ save

/// Writes a project atomically: to a temporary file beside `path`, then renamed over it, so a
/// failed save never damages the previous version.
pub fn save(path: &Path, project: &Project<'_>) -> Result<()> {
    let tmp = path.with_extension(format!("{EXTENSION}.saving"));
    let result = (|| -> Result<()> {
        let file = std::fs::File::create(&tmp)
            .with_context(|| format!("can't create {}", tmp.display()))?;
        let file = write_zip(file, project)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path).with_context(|| format!("can't write {}", path.display()))?;
    Ok(())
}

fn write_zip<W: Write + Seek>(w: W, project: &Project<'_>) -> Result<W> {
    let mut zip = zip::ZipWriter::new(w);
    let deflate = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);

    let manifest = Manifest {
        format: FORMAT.into(),
        version: VERSION,
        generator: format!("vybe3d {}", env!("CARGO_PKG_VERSION")),
    };
    zip.start_file(MANIFEST, deflate)?;
    zip.write_all(&serde_json::to_vec_pretty(&manifest)?)?;

    // Embedded meshes, written once even when several objects share one.
    let mut embedded: Vec<(*const Mesh, String)> = Vec::new();
    let mut objects = Vec::with_capacity(project.scene.objects.len());
    // The user's pictures, likewise written once each.
    let mut images: Vec<(*const Preview, String)> = Vec::new();
    for o in &project.scene.objects {
        let mut material = MaterialDoc::from(&o.material);
        let mut picture_doc = |zip: &mut zip::ZipWriter<W>, p: &Picture| -> Result<PictureDoc> {
            let key = Arc::as_ptr(&p.image);
            let entry = match images.iter().find(|(k, _)| *k == key) {
                Some((_, n)) => n.clone(),
                None => {
                    let n = format!("pictures/{}.png", images.len());
                    zip.start_file(n.as_str(), stored)?;
                    zip.write_all(&encode_picture(&p.image)?)?;
                    images.push((key, n.clone()));
                    n
                }
            };
            Ok(PictureDoc {
                name: p.texture.name.clone(),
                mapping: p.texture.mapping,
                mirrored: p.texture.mirrored,
                scale: p.texture.scale,
                offset: p.texture.offset,
                image: entry,
            })
        };
        if let Some(p) = o.material.own_picture() {
            material.picture = Some(picture_doc(&mut zip, p)?);
        }
        // What came with the material: referred to when it's from the library. A preset's
        // pictures are read from its library again, so only a scene from elsewhere is left.
        match &o.material.origin {
            Some(path) => material.scene = Some(path.clone()),
            None if o.material.preset.is_none() => {
                material.textures = o.material.textures.clone();
                for (id, p) in &o.material.pictures {
                    if *id != OWN_PICTURE {
                        material.pictures.push((*id, picture_doc(&mut zip, p)?));
                    }
                }
            }
            None => {}
        }
        let source = match &o.source {
            Source::Primitive(p) => SourceDoc::Primitive {
                name: p.name().into(),
            },
            Source::Library(path) => SourceDoc::Library { path: path.clone() },
            Source::Terrain(t) => {
                let name = format!("terrains/{}.r16", objects.len());
                zip.start_file(name.as_str(), deflate)?;
                let bytes: Vec<u8> = t.heights.iter().flat_map(|h| h.to_le_bytes()).collect();
                zip.write_all(&bytes)?;
                SourceDoc::Terrain {
                    grid: name,
                    size: t.size,
                    clip: t.clip,
                    lattice: t.lattice,
                }
            }
            Source::Plane(k) => SourceDoc::Plane {
                name: k.name().into(),
            },
            Source::Embedded => {
                let key = Arc::as_ptr(&o.mesh);
                let name = match embedded.iter().find(|(k, _)| *k == key) {
                    Some((_, n)) => n.clone(),
                    None => {
                        let n = format!("meshes/{}.mesh", embedded.len());
                        zip.start_file(n.as_str(), deflate)?;
                        zip.write_all(&encode_mesh(&o.mesh))?;
                        embedded.push((key, n.clone()));
                        n
                    }
                };
                SourceDoc::Embedded { mesh: name }
            }
        };
        objects.push(ObjectDoc {
            id: o.id.0,
            name: o.name.clone(),
            source,
            position: o.position.to_array(),
            rotation: o.rotation.to_array(),
            scale: o.scale.to_array(),
            skew: (o.skew != glam::Mat3::IDENTITY).then(|| o.skew.to_cols_array_2d()),
            material: Some(material),
            color: None,
            visible: o.visible,
            locked: o.locked,
            cuts_ground: o.cuts_ground,
            cut_from: o.cut_from.map(|p| p.name().into()),
            group: o.group.as_ref().map(|g| GroupDoc {
                id: g.id,
                name: g.name.clone(),
            }),
        });
    }
    let doc = SceneDoc {
        objects,
        sky: project.scene.sky.as_ref().map(SkyDoc::from),
        camera: project.camera,
        ground: project.scene.default_ground,
        lights: project.scene.lights.iter().map(LightDoc::from).collect(),
    };
    zip.start_file(SCENE, deflate)?;
    zip.write_all(&serde_json::to_vec_pretty(&doc)?)?;

    if let Some(t) = project.thumbnail {
        zip.start_file(THUMBNAIL, stored)?;
        zip.write_all(&encode_png(t)?)?;
    }
    Ok(zip.finish()?)
}

// ------------------------------------------------------------------ load

pub fn load(path: &Path, assets: &mut dyn Assets) -> Result<Loaded> {
    let file =
        std::fs::File::open(path).with_context(|| format!("can't open {}", path.display()))?;
    read_zip(file, assets)
}

fn read_zip<R: Read + Seek>(r: R, assets: &mut dyn Assets) -> Result<Loaded> {
    let mut zip = zip::ZipArchive::new(r).context("not a vybe3d project (not a zip archive)")?;
    let manifest: Manifest = serde_json::from_slice(&read_entry(&mut zip, MANIFEST, MAX_JSON)?)
        .context("damaged project manifest")?;
    ensure!(manifest.format == FORMAT, "not a vybe3d project");
    if manifest.version > VERSION {
        bail!(
            "this project was saved by a newer vybe3d ({}, format version {}); update vybe3d to open it",
            manifest.generator,
            manifest.version
        );
    }
    let doc: SceneDoc = serde_json::from_slice(&read_entry(&mut zip, SCENE, MAX_JSON)?)
        .context("damaged scene data")?;

    let mut meshes: HashMap<String, Arc<Mesh>> = HashMap::new();
    let mut library: HashMap<String, Option<Arc<Mesh>>> = HashMap::new();
    let mut missing = Vec::new();
    let mut objects = Vec::with_capacity(doc.objects.len());
    let mut images: HashMap<String, Arc<Preview>> = HashMap::new();
    for mut d in doc.objects {
        // The pictures stored for this object, the user's own among them.
        let mut stored = Vec::new();
        if let Some(m) = &mut d.material {
            let own = m.picture.take().map(|p| (OWN_PICTURE, p));
            for (id, p) in std::mem::take(&mut m.pictures).into_iter().chain(own) {
                stored.push((id, read_picture(&mut zip, &mut images, p, &d.name)?));
            }
            ensure!(
                m.textures
                    .iter()
                    .chain(&m.edited)
                    .all(|(_, t)| t.is_valid()),
                "object \"{}\" has a damaged texture",
                d.name
            );
        }
        let (source, mesh) = match d.source {
            SourceDoc::Primitive { name } => {
                let p = Primitive::from_name(&name)
                    .with_context(|| format!("unknown shape \"{name}\""))?;
                (Source::Primitive(p), assets.primitive(p))
            }
            SourceDoc::Plane { name } => {
                let k = PlaneKind::from_name(&name)
                    .with_context(|| format!("unknown plane \"{name}\""))?;
                (Source::Plane(k), crate::plane::plane_mesh())
            }
            SourceDoc::Library { path } => {
                let found = library
                    .entry(path.clone())
                    .or_insert_with(|| assets.library(&path).ok())
                    .clone();
                let mesh = match found {
                    Some(m) => m,
                    None => {
                        if !missing.contains(&path) {
                            missing.push(path.clone());
                        }
                        // Keep the reference so saving again doesn't lose it.
                        assets.primitive(Primitive::Cube)
                    }
                };
                (Source::Library(path), mesh)
            }
            SourceDoc::Terrain {
                grid,
                size,
                clip,
                lattice,
            } => {
                ensure!(
                    (2..=terrain::MAX_SIZE).contains(&size),
                    "terrain \"{}\" has an impossible size",
                    d.name
                );
                let bytes = read_entry(&mut zip, &grid, MAX_MESH)?;
                ensure!(bytes.len() == size * size * 2, "damaged {grid}");
                let t = Terrain {
                    size,
                    heights: bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&b| u16::from_le_bytes(b))
                        .collect(),
                    clip,
                    lattice,
                };
                let mesh = t.mesh();
                (Source::Terrain(Arc::new(t)), mesh)
            }
            SourceDoc::Embedded { mesh } => {
                let m = match meshes.get(&mesh) {
                    Some(m) => m.clone(),
                    None => {
                        let bytes = read_entry(&mut zip, &mesh, MAX_MESH)?;
                        let m = decode_mesh(&bytes).with_context(|| format!("damaged {mesh}"))?;
                        meshes.insert(mesh, m.clone());
                        m
                    }
                };
                (Source::Embedded, m)
            }
        };
        let finite = |v: [f32; 3]| v.iter().all(|x| x.is_finite());
        let skew = d.skew.unwrap_or(glam::Mat3::IDENTITY.to_cols_array_2d());
        ensure!(
            finite(d.position)
                && finite(d.rotation)
                && finite(d.scale)
                && skew.iter().all(|c| finite(*c)),
            "object \"{}\" has an invalid transform",
            d.name
        );
        let mut o = Object::new(d.name, mesh, 1.0);
        o.id = ObjectId(d.id);
        o.source = source;
        o.position = Vec3::from_array(d.position);
        o.rotation = Vec3::from_array(d.rotation);
        o.scale = Vec3::from_array(d.scale);
        o.skew = glam::Mat3::from_cols_array_2d(&skew);
        match (d.material, d.color) {
            (Some(m), _) => o.material = m.into(),
            (None, Some(c)) => o.material = ObjectMaterial::with_color(c).sanitized(),
            // Neither: keep the material a new object of this geometry gets.
            (None, None) => {}
        }
        // The channels that show them are already in the material.
        o.material.pictures.extend(stored);
        o.visible = d.visible;
        o.locked = d.locked;
        o.cuts_ground = d.cuts_ground;
        o.cut_from = d.cut_from.as_deref().and_then(Primitive::from_name);
        o.group = d.group.map(|g| Group {
            id: g.id,
            name: g.name,
        });
        objects.push(o);
    }
    let mut scene = Scene::with_objects(objects);
    scene.sky = doc.sky.map(SceneSky::from);
    for path in attach_scene_textures(&mut scene, assets) {
        if !missing.contains(&path) {
            missing.push(path);
        }
    }
    scene.default_ground = doc.ground;
    scene.lights = doc
        .lights
        .into_iter()
        .map(LightDoc::into_light)
        .collect::<Result<_>>()?;
    Ok(Loaded {
        scene,
        camera: doc.camera,
        missing,
    })
}

/// The preview image stored in a project, if it has one (for Open Recent).
pub fn read_thumbnail(path: &Path) -> Option<Thumbnail> {
    let file = std::fs::File::open(path).ok()?;
    let mut zip = zip::ZipArchive::new(file).ok()?;
    decode_png(&read_entry(&mut zip, THUMBNAIL, MAX_THUMBNAIL).ok()?).ok()
}

fn read_entry<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    max: u64,
) -> Result<Vec<u8>> {
    let entry = zip
        .by_name(name)
        .with_context(|| format!("project is missing {name}"))?;
    ensure!(entry.size() <= max, "{name} is too large");
    let mut out = Vec::with_capacity(entry.size() as usize);
    // `take` enforces the cap even if the header lies about the size.
    entry.take(max + 1).read_to_end(&mut out)?;
    ensure!(out.len() as u64 <= max, "{name} is too large");
    Ok(out)
}

// ------------------------------------------------------------------ meshes

/// The picture `doc` describes, its image read once however many objects show it.
fn read_picture<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    images: &mut HashMap<String, Arc<Preview>>,
    doc: PictureDoc,
    object: &str,
) -> Result<Picture> {
    ensure!(
        doc.scale.iter().chain(&doc.offset).all(|v| v.is_finite()),
        "object \"{object}\" has an invalid picture"
    );
    let image = match images.get(&doc.image) {
        Some(i) => i.clone(),
        None => {
            let bytes = read_entry(zip, &doc.image, MAX_PICTURE)?;
            let i = decode_picture(&bytes).with_context(|| format!("damaged {}", doc.image))?;
            images.insert(doc.image.clone(), i.clone());
            i
        }
    };
    Ok(Picture {
        texture: PictureTexture {
            name: doc.name,
            mapping: doc.mapping,
            mirrored: doc.mirrored,
            scale: doc.scale,
            offset: doc.offset,
            image: 0,
        },
        image,
    })
}

fn encode_picture(image: &Preview) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, image.width as u32, image.height as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let rgba: Vec<u8> = image
        .rgb
        .iter()
        .zip(&image.mask)
        .flat_map(|(&[r, g, b], &a)| [r, g, b, a])
        .collect();
    let mut writer = enc.write_header().context("can't encode a picture")?;
    writer
        .write_image_data(&rgba)
        .context("can't encode a picture")?;
    writer.finish().context("can't encode a picture")?;
    Ok(out)
}

/// Reads a picture as [`encode_picture`] writes them.
fn decode_picture(bytes: &[u8]) -> Result<Arc<Preview>> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().context("not a PNG")?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    ensure!(
        info.color_type == png::ColorType::Rgba
            && info.bit_depth == png::BitDepth::Eight
            && (1..=MAX_PICTURE_SIDE).contains(&width)
            && (1..=MAX_PICTURE_SIDE).contains(&height),
        "unexpected picture format"
    );
    let mut rgba = vec![0; width as usize * height as usize * 4];
    reader.next_frame(&mut rgba).context("cut short")?;
    let pixels = rgba.as_chunks::<4>().0;
    Ok(Arc::new(Preview {
        width: width as usize,
        height: height as usize,
        rgb: pixels.iter().map(|&[r, g, b, _]| [r, g, b]).collect(),
        mask: pixels.iter().map(|p| p[3]).collect(),
    }))
}

const MESH_MAGIC: &[u8; 8] = b"VYMESH\x00\x01";

/// `magic, u32 vertex count, u32 index count, positions, normals, colours (f32×3 each),
/// indices (u32)`, all little-endian.
fn encode_mesh(m: &Mesh) -> Vec<u8> {
    let n = m.positions.len();
    let mut out = Vec::with_capacity(16 + n * 36 + m.indices.len() * 4);
    out.extend_from_slice(MESH_MAGIC);
    out.extend_from_slice(&(n as u32).to_le_bytes());
    out.extend_from_slice(&(m.indices.len() as u32).to_le_bytes());
    for v in m.positions.iter().chain(&m.normals) {
        for c in v.to_array() {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    for c in m.colors.iter().flatten() {
        out.extend_from_slice(&c.to_le_bytes());
    }
    for i in &m.indices {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out
}

fn decode_mesh(b: &[u8]) -> Result<Arc<Mesh>> {
    ensure!(b.len() >= 16 && &b[..8] == MESH_MAGIC, "not a vybe3d mesh");
    let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    let (n, m) = (u32_at(8) as usize, u32_at(12) as usize);
    let need = n
        .checked_mul(36)
        .and_then(|v| v.checked_add(m.checked_mul(4)?))
        .and_then(|v| v.checked_add(16));
    ensure!(need == Some(b.len()), "mesh size doesn't match its header");
    ensure!(m % 3 == 0, "index count isn't a multiple of 3");
    let floats: Vec<f32> = b[16..16 + n * 36]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect();
    ensure!(
        floats.iter().all(|f| f.is_finite()),
        "mesh has invalid numbers"
    );
    let vec3s = |s: &[f32]| -> Vec<Vec3> {
        s.as_chunks::<3>()
            .0
            .iter()
            .map(|c| Vec3::from_array(*c))
            .collect()
    };
    let positions = vec3s(&floats[..n * 3]);
    let normals = vec3s(&floats[n * 3..n * 6]);
    let colors: Vec<[f32; 3]> = floats[n * 6..].as_chunks::<3>().0.to_vec();
    let indices: Vec<u32> = b[16 + n * 36..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    ensure!(
        indices.iter().all(|&i| (i as usize) < n),
        "mesh index out of range"
    );
    Ok(Mesh::new(positions, Some(normals), Some(colors), indices))
}

// ------------------------------------------------------------------ thumbnails

fn encode_png(t: &Thumbnail) -> Result<Vec<u8>> {
    ensure!(
        t.rgba.len() == t.width as usize * t.height as usize * 4,
        "thumbnail size mismatch"
    );
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, t.width, t.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&t.rgba)?;
    Ok(out)
}

fn decode_png(b: &[u8]) -> Result<Thumbnail> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(b));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info()?;
    let (w, h) = (reader.info().width, reader.info().height);
    ensure!(
        w > 0 && h > 0 && w <= 2048 && h <= 2048,
        "thumbnail too large"
    );
    let mut buf = vec![0; reader.output_buffer_size().context("thumbnail too large")?];
    let info = reader.next_frame(&mut buf)?;
    let px = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => px
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => bail!("unexpected palette thumbnail"),
    };
    Ok(Thumbnail {
        width: w,
        height: h,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct TestAssets {
        known: Vec<&'static str>,
    }

    impl Assets for TestAssets {
        fn primitive(&mut self, p: Primitive) -> Arc<Mesh> {
            p.mesh()
        }
        fn library(&mut self, path: &str) -> Result<Arc<Mesh>> {
            ensure!(self.known.contains(&path), "not found");
            Ok(Primitive::Cone.mesh())
        }
        fn scene_textures(&mut self, path: &str) -> Result<SceneTextures> {
            ensure!(self.known.contains(&path), "not found");
            let (textures, pictures) = scene_extras();
            Ok(SceneTextures::new(textures, pictures))
        }
    }

    type Extras = (Vec<(u32, Texture)>, Vec<(u32, Picture)>);

    /// A procedural texture (id 5) and a picture (id 6), as a scene file carries them.
    fn scene_extras() -> Extras {
        let texture = Texture {
            name: "rock".into(),
            components: vec![Default::default()],
            ..Texture::default()
        };
        let picture = Picture {
            texture: PictureTexture {
                name: "bricks".into(),
                mapping: 2,
                mirrored: true,
                scale: [0.04; 3],
                offset: [0.25, 0.0, 0.0],
                image: 1,
            },
            image: Arc::new(Preview {
                width: 1,
                height: 1,
                rgb: vec![[3, 2, 1]],
                mask: vec![255],
            }),
        };
        (vec![(5, texture)], vec![(6, picture)])
    }

    /// The first sample object with a material as a scene gives it.
    fn textured_scene(origin: Option<&str>) -> Scene {
        use vybe_formats::material::TextureRef;
        let mut sc = scene(&sample());
        let (textures, pictures) = scene_extras();
        let m = &mut sc.objects[0].material;
        *m = ObjectMaterial::default();
        m.material.diffuse_color.textures[0] = Some(TextureRef::Procedural(5));
        m.material.ambient_color.textures[0] = Some(TextureRef::Picture(6));
        m.origin = origin.map(Into::into);
        m.textures = textures;
        m.pictures = pictures;
        sc
    }

    fn save_bytes(sc: &Scene) -> Vec<u8> {
        let p = Project {
            scene: sc,
            camera: None,
            thumbnail: None,
        };
        write_zip(Cursor::new(Vec::new()), &p).unwrap().into_inner()
    }

    fn entries(bytes: &[u8]) -> Vec<String> {
        zip::ZipArchive::new(Cursor::new(bytes))
            .unwrap()
            .file_names()
            .filter_map(|n| n.ok())
            .map(|n| n.into_owned())
            .collect()
    }

    #[test]
    fn edited_textures_are_saved_even_on_a_preset_material() {
        let mut scene = textured_scene(None);
        let m = &mut scene.objects[0].material;
        m.preset = Some(PresetRef {
            library: "L".into(),
            name: "P".into(),
            id: Some(1),
        });
        m.textures.clear();
        let id = m.add_texture();
        let made = m.edited.clone();
        let bytes = save_bytes(&scene);
        let mut assets = TestAssets {
            known: vec!["cd/OBJ Models/oldtree.obj"],
        };
        let back = read_zip(Cursor::new(&bytes), &mut assets).unwrap().scene;
        assert_eq!(back.objects[0].material.edited, made);
        assert_eq!(back.objects[0].material.texture(id), Some(&made[0].1));
    }

    #[test]
    fn a_library_scenes_textures_are_referred_to_not_copied() {
        let sc = textured_scene(Some("cd/scene.br3"));
        let bytes = save_bytes(&sc);
        assert!(!entries(&bytes).iter().any(|n| n.starts_with("pictures/")));
        let json = String::from_utf8(
            read_entry(
                &mut zip::ZipArchive::new(Cursor::new(&bytes)).unwrap(),
                SCENE,
                MAX_JSON,
            )
            .unwrap(),
        )
        .unwrap();
        assert!(!json.contains("rock") && !json.contains("bricks"), "{json}");

        let mut assets = TestAssets {
            known: vec!["cd/scene.br3", "cd/OBJ Models/oldtree.obj"],
        };
        let l = read_zip(Cursor::new(&bytes), &mut assets).unwrap();
        assert_eq!(l.scene.objects[0].material, sc.objects[0].material);
        assert!(l.missing.is_empty(), "{:?}", l.missing);

        // Without the scene file the link survives, and attaching later fills it in.
        let mut none = TestAssets { known: Vec::new() };
        let l = read_zip(Cursor::new(&bytes), &mut none).unwrap();
        assert!(l.missing.contains(&"cd/scene.br3".to_string()));
        let mut later = l.scene;
        assert_eq!(
            later.objects[0].material.origin.as_deref(),
            Some("cd/scene.br3")
        );
        assert!(later.objects[0].material.textures.is_empty());
        assert!(attach_scene_textures(&mut later, &mut assets).is_empty());
        assert_eq!(later.objects[0].material, sc.objects[0].material);
    }

    #[test]
    fn other_scenes_textures_are_stored_in_the_project() {
        let sc = textured_scene(None);
        let bytes = save_bytes(&sc);
        assert!(entries(&bytes).contains(&"pictures/0.png".to_string()));
        let mut assets = TestAssets { known: Vec::new() };
        let l = read_zip(Cursor::new(&bytes), &mut assets).unwrap();
        let (got, want) = (&l.scene.objects[0].material, &sc.objects[0].material);
        assert_eq!(got.textures, want.textures);
        assert_eq!(got.pictures[0].1.image, want.pictures[0].1.image);

        // A texture that couldn't have been decoded from a file is refused.
        let mut bad = textured_scene(None);
        bad.objects[0].material.textures[0].1.components.clear();
        let bytes = save_bytes(&bad);
        assert!(read_zip(Cursor::new(&bytes), &mut assets).is_err());
    }

    fn sample() -> Vec<Object> {
        let tri = Mesh::new(
            vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            None,
            Some(vec![[1.0, 0.0, 0.0]; 3]),
            vec![0, 1, 2],
        );
        let mut a = Object::new("Ball", Primitive::Sphere.mesh(), 5.0);
        a.id = ObjectId(7);
        a.source = Source::Primitive(Primitive::Sphere);
        a.position = Vec3::new(1.0, 2.0, 3.0);
        a.rotation = Vec3::new(0.0, 45.0, 0.0);
        a.material = ObjectMaterial::from_preset(
            "Metals",
            &vybe_formats::material::MaterialPreset {
                pictures: Vec::new(),
                id: 3,
                name: "Polished Gold".into(),
                material: Material {
                    refraction: 1.33,
                    ..Material::default()
                },
                preview: None,
                textures: Vec::new(),
            },
        );
        a.material.material.diffuse_color.source = vybe_formats::material::Source::Column(1);
        a.material.material.bump.textures[2] =
            Some(vybe_formats::material::TextureRef::Picture(44));
        a.material.preview_color = Some([0.8, 0.6, 0.1]);
        a.locked = true;
        a.cuts_ground = true;
        a.cut_from = Some(Primitive::Cube);
        let mut b = Object::new("Tree", Primitive::Cone.mesh(), 10.0);
        b.id = ObjectId(8);
        b.source = Source::Library("cd/OBJ Models/oldtree.obj".into());
        b.visible = false;
        let mut c = Object::new("Mine", tri.clone(), 2.0);
        c.id = ObjectId(9);
        let mut d = Object::new("Mine copy", tri, 2.0);
        d.id = ObjectId(10);
        vec![a, b, c, d]
    }

    fn sky() -> SceneSky {
        let mut sky = Sky {
            name: "current sky".into(),
            haze_amount: 1.5,
            channels: vec![0; 43],
            ..Default::default()
        };
        sky.set_mode(vybe_formats::sky::SkyMode::Custom);
        SceneSky::new(
            Some(PresetRef {
                library: "Sky 3".into(),
                name: "Arctic Horizon".into(),
                id: Some(7),
            }),
            sky,
            Some(SunLight {
                direction: [0.0, 1.0, 0.0],
                ..Default::default()
            }),
        )
    }

    fn scene(objects: &[Object]) -> Scene {
        let mut s = Scene::with_objects(objects.to_vec());
        s.sky = Some(sky());
        s
    }

    fn write(objects: &[Object], thumb: Option<&Thumbnail>) -> Vec<u8> {
        let p = Project {
            scene: &scene(objects),
            camera: Some(CameraDoc {
                yaw: 0.5,
                pitch: 0.1,
                distance: 80.0,
                target: [1.0, 2.0, 3.0],
                fov_deg: 50.0,
                shift: [0.0; 2],
                roll: 0.0,
            }),
            thumbnail: thumb,
        };
        write_zip(Cursor::new(Vec::new()), &p).unwrap().into_inner()
    }

    #[test]
    fn planes_round_trip_by_name() {
        let mut cloud = Object::plane(crate::plane::PlaneKind::Cloud);
        cloud.position.y = 222.0;
        let bytes = write(&[cloud], None);
        let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let json = String::from_utf8(read_entry(&mut zip, SCENE, MAX_JSON).unwrap()).unwrap();
        assert!(
            json.contains(r#""kind": "plane""#) && json.contains("Cloud plane"),
            "{json}"
        );
        let l = read_zip(Cursor::new(&bytes), &mut TestAssets { known: vec![] }).unwrap();
        let o = &l.scene.objects[0];
        assert_eq!(o.plane_kind(), Some(crate::plane::PlaneKind::Cloud));
        assert_eq!(o.position.y, 222.0);
        assert!(Arc::ptr_eq(&o.mesh, &crate::plane::plane_mesh()));
        // An unknown kind of plane is a clear error, not a panic.
        let bad = with_scene_json(
            3,
            r#"{"id":1,"name":"P","source":{"kind":"plane","name":"Lava plane"},
            "position":[0,0,0],"rotation":[0,0,0],"scale":[1,1,1],"material":{"material":{}}}"#,
        );
        let Err(e) = read_zip(Cursor::new(&bad), &mut TestAssets { known: vec![] }) else {
            panic!("an unknown plane loaded");
        };
        assert!(e.chain().contains("Lava plane"), "{}", e.chain());
    }

    #[test]
    fn round_trip() {
        let objects = sample();
        let thumb = Thumbnail {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
        };
        let bytes = write(&objects, Some(&thumb));
        let mut assets = TestAssets {
            known: vec!["cd/OBJ Models/oldtree.obj"],
        };
        let l = read_zip(Cursor::new(&bytes), &mut assets).unwrap();
        assert!(l.missing.is_empty());
        assert_eq!(l.scene.objects.len(), 4);
        assert_eq!(l.scene.selected, None);
        for (a, b) in objects.iter().zip(&l.scene.objects) {
            assert_eq!((a.id, &a.name, &a.source), (b.id, &b.name, &b.source));
            assert_eq!(
                (a.position, a.rotation, a.scale),
                (b.position, b.rotation, b.scale)
            );
            assert_eq!(
                (&a.material, a.visible, a.locked, a.cuts_ground, a.cut_from),
                (&b.material, b.visible, b.locked, b.cuts_ground, b.cut_from)
            );
        }
        // Embedded geometry survives exactly, and one stored mesh serves both users.
        let lo = &l.scene.objects;
        assert_eq!(lo[2].mesh.positions, objects[2].mesh.positions);
        assert_eq!(lo[2].mesh.indices, [0, 1, 2]);
        assert_eq!(lo[2].mesh.colors[0], [1.0, 0.0, 0.0]);
        assert!(Arc::ptr_eq(&lo[2].mesh, &lo[3].mesh));
        assert_eq!(l.scene.sky, Some(sky()));
        assert_eq!(l.camera.unwrap().distance, 80.0);

        let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let names: Vec<String> = zip.file_names().flatten().map(|n| n.into_owned()).collect();
        assert_eq!(names.iter().filter(|n| n.ends_with(".mesh")).count(), 1);
        let png = read_entry(&mut zip, THUMBNAIL, MAX_THUMBNAIL).unwrap();
        assert_eq!(decode_png(&png).unwrap().rgba, thumb.rgba);
    }

    #[test]
    fn skew_and_the_ground_setting_round_trip() {
        let mut objects = sample();
        objects[0].skew = glam::Mat3::from_cols(Vec3::X, Vec3::new(0.5, 1.0, 0.0), Vec3::Z);
        let mut sc = scene(&objects);
        sc.default_ground = false;
        let p = Project {
            scene: &sc,
            camera: None,
            thumbnail: None,
        };
        let bytes = write_zip(Cursor::new(Vec::new()), &p).unwrap().into_inner();
        let assets = &mut TestAssets {
            known: vec!["cd/OBJ Models/oldtree.obj"],
        };
        let l = read_zip(Cursor::new(&bytes), assets).unwrap();
        assert_eq!(l.scene.objects[0].skew, objects[0].skew);
        assert_eq!(l.scene.objects[1].skew, glam::Mat3::IDENTITY);
        assert!(!l.scene.default_ground);
        // Plain objects and the usual ground aren't written at all.
        let plain = write(&sample(), None);
        let mut zip = zip::ZipArchive::new(Cursor::new(&plain)).unwrap();
        let scene_json = String::from_utf8(read_entry(&mut zip, SCENE, MAX_JSON).unwrap()).unwrap();
        assert!(!scene_json.contains("skew") && !scene_json.contains("\"ground\""));
        let l = read_zip(Cursor::new(&plain), assets).unwrap();
        assert!(l.scene.default_ground, "absent means the usual ground");
        // A skew that isn't finite is refused.
        let bad = with_scene_json(
            4,
            &format!(r#"{{{BALL},"skew":[[1,0,0],[0,1e999,0],[0,0,1]]}}"#),
        );
        assert!(read_zip(Cursor::new(&bad), &mut TestAssets { known: vec![] }).is_err());
    }

    #[test]
    fn lights_round_trip_and_bad_ones_are_refused() {
        let mut sc = scene(&sample());
        let spot = Light {
            name: "Spotlight 1".into(),
            kind: LightKind::Spot { falloff: 1.5 },
            color: [1.0, 0.9, 0.5],
            intensity: 20.0,
            matrix: glam::Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0)),
            visible: true,
            dimming: Dimming::Linear,
            casts_shadows: true,
            glow: Some(Box::new(Material {
                flags: 0x2004,
                ..Default::default()
            })),
            gel: None,
        };
        let point = Light {
            name: "Radial".into(),
            kind: LightKind::Point,
            visible: false,
            dimming: Dimming::Squared,
            casts_shadows: false,
            glow: None,
            gel: Some(Box::new(ObjectMaterial {
                material: Material {
                    flags: 0x40,
                    ..Default::default()
                },
                textures: vec![(3, Default::default())],
                ..Default::default()
            })),
            ..spot.clone()
        };
        sc.lights = vec![spot, point];
        let p = Project {
            scene: &sc,
            camera: None,
            thumbnail: None,
        };
        let bytes = write_zip(Cursor::new(Vec::new()), &p).unwrap().into_inner();
        let assets = &mut TestAssets {
            known: vec!["cd/OBJ Models/oldtree.obj"],
        };
        let l = read_zip(Cursor::new(&bytes), assets).unwrap();
        assert_eq!(l.scene.lights, sc.lights);
        // No lights: none written, none read.
        let plain = write(&sample(), None);
        assert!(
            read_zip(Cursor::new(&plain), assets)
                .unwrap()
                .scene
                .lights
                .is_empty()
        );

        let with_light = |light: &str| {
            let mut buf = Cursor::new(Vec::new());
            {
                let mut z = zip::ZipWriter::new(&mut buf);
                z.start_file(MANIFEST, SimpleFileOptions::default())
                    .unwrap();
                write!(
                    z,
                    r#"{{"format":"vybe3d project","version":4,"generator":"test"}}"#
                )
                .unwrap();
                z.start_file(SCENE, SimpleFileOptions::default()).unwrap();
                write!(z, r#"{{"objects":[],"lights":[{light}]}}"#).unwrap();
                z.finish().unwrap();
            }
            buf.into_inner()
        };
        let m = "[[1,0,0,0],[0,1,0,0],[0,0,1,0],[0,0,0,1]]";
        let ok = with_light(&format!(
            r#"{{"name":"a","kind":"point","color":[1,1,1],"intensity":5,"matrix":{m}}}"#
        ));
        let l = read_zip(Cursor::new(&ok), &mut TestAssets { known: vec![] }).unwrap();
        assert!(
            l.scene.lights[0].visible,
            "visible unless it says otherwise"
        );
        let first = &l.scene.lights[0];
        assert_eq!(
            (first.dimming, first.casts_shadows),
            (Dimming::Linear, true)
        );
        let odd = with_light(&format!(
            r#"{{"name":"a","kind":"point","color":[1,1,1],"intensity":5,"matrix":{m},"dimming":"cubed"}}"#
        ));
        assert!(read_zip(Cursor::new(&odd), &mut TestAssets { known: vec![] }).is_err());
        let odd = with_light(&format!(
            r#"{{"name":"a","kind":"laser","color":[1,1,1],"intensity":5,"matrix":{m}}}"#
        ));
        assert!(read_zip(Cursor::new(&odd), &mut TestAssets { known: vec![] }).is_err());
        let huge = with_light(&format!(
            r#"{{"name":"a","kind":"point","color":[1,1,1],"intensity":1e999,"matrix":{m}}}"#
        ));
        assert!(read_zip(Cursor::new(&huge), &mut TestAssets { known: vec![] }).is_err());
    }

    #[test]
    fn the_users_pictures_are_stored_and_bryces_are_not() {
        let image = Arc::new(Preview {
            width: 2,
            height: 1,
            rgb: vec![[9, 8, 7], [6, 5, 4]],
            mask: vec![255, 0],
        });
        let picture = Picture {
            texture: PictureTexture {
                name: "label".into(),
                mapping: 2,
                mirrored: false,
                scale: [0.08, 0.04, 0.08],
                offset: [0.25, 0.0, 0.0],
                image: 0,
            },
            image: image.clone(),
        };
        let mut sc = scene(&sample());
        sc.objects[0].material.set_picture(picture.clone());
        sc.objects[0].material.set_picture_see_through(true);
        // One that came from a scene file, on another object.
        sc.objects[1].material.pictures = vec![(7, picture.clone())];
        let p = Project {
            scene: &sc,
            camera: None,
            thumbnail: None,
        };
        let bytes = write_zip(Cursor::new(Vec::new()), &p).unwrap().into_inner();
        let z = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let stored: Vec<String> = z
            .file_names()
            .filter_map(|n| n.ok())
            .map(|n| n.into_owned())
            .filter(|n| n.starts_with("pictures/"))
            .collect();
        assert_eq!(stored, ["pictures/0.png"], "only the user's own");
        let assets = &mut TestAssets {
            known: vec!["cd/OBJ Models/oldtree.obj"],
        };
        let l = read_zip(Cursor::new(&bytes), assets).unwrap();
        let m = &l.scene.objects[0].material;
        assert_eq!(m.own_picture(), Some(&picture));
        assert!(m.picture_sees_through());
        assert_eq!(l.scene.objects[1].material.pictures.len(), 1);

        assert!(decode_picture(b"junk").is_err());
        let png = encode_picture(&image).unwrap();
        assert!(decode_picture(&png[..png.len() / 2]).is_err());
    }

    /// Writes a scene.json by hand, as an older or damaged file would have it.
    fn with_scene_json(version: u32, objects: &str) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file(MANIFEST, SimpleFileOptions::default())
                .unwrap();
            write!(
                z,
                r#"{{"format":"vybe3d project","version":{version},"generator":"test"}}"#
            )
            .unwrap();
            z.start_file(SCENE, SimpleFileOptions::default()).unwrap();
            write!(z, r#"{{"objects":[{objects}]}}"#).unwrap();
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    const BALL: &str = r#""id":1,"name":"Ball","source":{"kind":"primitive","name":"Sphere"},
        "position":[0,0,0],"rotation":[0,0,0],"scale":[1,1,1]"#;

    #[test]
    fn version_1_colours_become_materials() {
        let old = with_scene_json(1, &format!(r#"{{{BALL},"color":[0.2,0.4,0.6]}}"#));
        let l = read_zip(Cursor::new(&old), &mut TestAssets { known: vec![] }).unwrap();
        let m = &l.scene.objects[0].material;
        assert_eq!(m.base_color(), [0.2, 0.4, 0.6]);
        assert_eq!(m.preset, None);
        assert_eq!(
            m.material.diffusion.value, 1.0,
            "the rest is Bryce's default"
        );
        // Out-of-range colours are clamped, as version 1 did.
        let old = with_scene_json(1, &format!(r#"{{{BALL},"color":[2,-1,0.5]}}"#));
        let l = read_zip(Cursor::new(&old), &mut TestAssets { known: vec![] }).unwrap();
        assert_eq!(l.scene.objects[0].material.base_color(), [1.0, 0.0, 0.5]);
        // No colour and no material: what a new object of that shape gets.
        let bare = with_scene_json(2, &format!("{{{BALL}}}"));
        let l = read_zip(Cursor::new(&bare), &mut TestAssets { known: vec![] }).unwrap();
        assert_eq!(l.scene.objects[0].material, ObjectMaterial::default());
    }

    #[test]
    fn materials_are_written_in_full_and_colours_no_longer() {
        let bytes = write(&sample(), None);
        let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let json = String::from_utf8(read_entry(&mut zip, SCENE, MAX_JSON).unwrap()).unwrap();
        assert!(json.contains(r#""name": "Polished Gold""#));
        assert!(json.contains(r#""refraction": 1.33"#));
        let doc: serde_json::Value = serde_json::from_str(&json).unwrap();
        let ball = &doc["objects"][0];
        assert!(ball.get("color").is_none(), "no version 1 colour field");
        assert_eq!(ball["material"]["preset"]["library"], "Metals");
        // The preset's resource id too: names repeat within a library.
        assert_eq!(ball["material"]["preset"]["id"], 3);
        let m: Manifest =
            serde_json::from_slice(&read_entry(&mut zip, MANIFEST, MAX_JSON).unwrap()).unwrap();
        assert_eq!(m.version, 10);
    }

    #[test]
    fn presets_saved_without_an_id_still_load() {
        let doc =
            r#""material":{"preset":{"library":"Metals","name":"Polished Gold"},"material":{}}"#;
        let f = with_scene_json(2, &format!("{{{BALL},{doc}}}"));
        let l = read_zip(Cursor::new(&f), &mut TestAssets { known: vec![] }).unwrap();
        let p = l.scene.objects[0].material.preset.clone().unwrap();
        assert_eq!(
            (p.library.as_str(), p.name.as_str(), p.id),
            ("Metals", "Polished Gold", None)
        );
        // And no id means none written back.
        let json = serde_json::to_string(&p).unwrap();
        assert!(!json.contains("id"), "{json}");
    }

    #[test]
    fn partial_or_damaged_materials_load_safely() {
        // Missing fields take the defaults; huge numbers become infinite and are reset.
        let doc = r#""material":{"preset":null,"material":{"diffuse_color":{"color":[1e60,0.5,0.5]},
            "specularity":{"value":0.75}}}"#;
        let f = with_scene_json(2, &format!("{{{BALL},{doc}}}"));
        let l = read_zip(Cursor::new(&f), &mut TestAssets { known: vec![] }).unwrap();
        let m = &l.scene.objects[0].material.material;
        assert_eq!(m.specularity.value, 0.75);
        assert_eq!(m.diffusion.value, 1.0);
        assert_eq!(m.diffuse_color.color.0, [0.5, 0.5, 0.5]);
        // A material of the wrong shape is a damaged file, not a panic.
        let f = with_scene_json(2, &format!(r#"{{{BALL},"material":{{"material":7}}}}"#));
        assert!(read_zip(Cursor::new(&f), &mut TestAssets { known: vec![] }).is_err());
    }

    #[test]
    fn a_sky_without_a_sun_direction_gets_the_default_sun() {
        let mut sc = scene(&sample());
        sc.sky.as_mut().unwrap().sun.direction = [0.0; 3];
        let p = Project {
            scene: &sc,
            camera: None,
            thumbnail: None,
        };
        let bytes = write_zip(Cursor::new(Vec::new()), &p).unwrap().into_inner();
        let l = read_zip(Cursor::new(&bytes), &mut TestAssets { known: vec![] }).unwrap();
        assert_eq!(l.scene.sky.unwrap().sun, crate::scene::default_sun());
    }

    #[test]
    fn missing_library_assets_keep_their_reference() {
        let bytes = write(&sample(), None);
        let l = read_zip(Cursor::new(&bytes), &mut TestAssets { known: vec![] }).unwrap();
        assert_eq!(l.missing, ["cd/OBJ Models/oldtree.obj"]);
        assert_eq!(
            l.scene.objects[1].source,
            Source::Library("cd/OBJ Models/oldtree.obj".into())
        );
    }

    #[test]
    fn rejects_bad_files() {
        let mut assets = TestAssets { known: vec![] };
        let err = |b: &[u8]| {
            read_zip(Cursor::new(b), &mut TestAssets { known: vec![] })
                .err()
                .unwrap()
                .to_string()
        };
        assert!(err(b"hello").contains("not a zip"));

        // A newer format version is refused with a clear message.
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file(MANIFEST, SimpleFileOptions::default())
                .unwrap();
            z.write_all(br#"{"format":"vybe3d project","version":99,"generator":"vybe3d 9"}"#)
                .unwrap();
            z.finish().unwrap();
        }
        assert!(err(buf.get_ref()).contains("newer vybe3d"));

        // Truncated archive.
        let good = write(&sample(), None);
        assert!(read_zip(Cursor::new(&good[..good.len() / 2]), &mut assets).is_err());

        // Mesh data that lies about its size or indexes past its vertices.
        let tri = Mesh::new(
            vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            None,
            None,
            vec![0, 1, 2],
        );
        let enc = encode_mesh(&tri);
        assert!(decode_mesh(&enc).is_ok());
        assert!(decode_mesh(&enc[..enc.len() - 1]).is_err());
        let mut bad = enc.clone();
        let last = bad.len() - 4;
        bad[last..].copy_from_slice(&3u32.to_le_bytes());
        assert!(decode_mesh(&bad).is_err());
        let mut huge = enc.clone();
        huge[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_mesh(&huge).is_err());
    }

    #[test]
    fn save_is_atomic_and_overwrites() {
        let dir = std::env::temp_dir().join(format!("vybe-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("scene.vybe");
        let scene = Scene::with_objects(sample());
        let p = Project {
            scene: &scene,
            camera: None,
            thumbnail: None,
        };
        save(&path, &p).unwrap();
        save(&path, &p).unwrap();
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, ["scene.vybe"], "no temporary file left behind");
        let l = load(&path, &mut TestAssets { known: vec![] }).unwrap();
        assert_eq!(l.scene.objects.len(), 4);
        assert!(l.scene.sky.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn groups_round_trip_and_older_files_have_none() {
        let mut sc = Scene::default();
        let parts = vec![
            Object::new("a", Primitive::Cube.mesh(), 1.0),
            Object::new("b", Primitive::Cube.mesh(), 1.0),
        ];
        let mut parts = parts;
        parts
            .iter_mut()
            .for_each(|o| o.source = Source::Primitive(Primitive::Cube));
        let first = sc.add_group("Chair", parts).unwrap();
        let bytes = save_bytes(&sc);
        let mut none = TestAssets { known: Vec::new() };
        let mut loaded = read_zip(Cursor::new(&bytes), &mut none).unwrap().scene;
        let groups = |s: &Scene| {
            s.objects
                .iter()
                .map(|o| o.group.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(groups(&loaded), groups(&sc));
        assert_eq!(loaded.members(first).len(), 2);
        // A new group doesn't take a loaded one's id.
        let more = vec![
            Object::new("c", Primitive::Cube.mesh(), 1.0),
            Object::new("d", Primitive::Cube.mesh(), 1.0),
        ];
        let second = loaded.add_group("Chair", more).unwrap();
        assert_eq!(loaded.members(second).len(), 2);
        assert_eq!(loaded.members(first).len(), 2);

        let old = with_scene_json(
            6,
            r#"{"id":1,"name":"P","source":{"kind":"primitive","name":"Cube"},
            "position":[0,0,0],"rotation":[0,0,0],"scale":[1,1,1],"material":{"material":{}}}"#,
        );
        let l = read_zip(Cursor::new(&old), &mut none).unwrap();
        assert_eq!(l.scene.objects[0].group, None);
    }

    #[test]
    fn cloud_textures_are_stored_only_when_no_library_file_has_them() {
        let (textures, _) = scene_extras();
        let mut sc = scene(&[]);
        let sky = sc.sky.as_mut().unwrap();
        sky.preset = None;
        sky.sky.cloud_textures = [5, 0];
        sky.clouds = [Some(textures[0].1.clone()), None];
        let mut none = TestAssets { known: Vec::new() };
        let mut load = |sc: &Scene| {
            let bytes = save_bytes(sc);
            read_zip(Cursor::new(&bytes), &mut none)
                .unwrap()
                .scene
                .sky
                .unwrap()
        };
        // From nowhere in the library: the project carries it.
        assert_eq!(load(&sc).clouds, sc.sky.as_ref().unwrap().clouds);
        // From a library scene: only the reference, filled back in from that file.
        sc.sky.as_mut().unwrap().origin = Some("cd/s.br3".into());
        assert_eq!(load(&sc).clouds, [None, None]);
        let bytes = save_bytes(&sc);
        let mut assets = TestAssets {
            known: vec!["cd/s.br3"],
        };
        let loaded = read_zip(Cursor::new(&bytes), &mut assets).unwrap();
        assert_eq!(
            loaded.scene.sky.unwrap().clouds,
            sc.sky.as_ref().unwrap().clouds
        );
    }

    #[test]
    fn edited_terrains_are_saved_as_their_heights() {
        let mut t = Terrain::random(16, 4);
        t.clip = [100, 60000];
        t.lattice = true;
        let mut o = Object::new("hill", t.mesh(), 1.0);
        o.source = Source::Terrain(Arc::new(t.clone()));
        let mut scene = Scene::default();
        scene.add(o);
        let bytes = save_bytes(&scene);
        let mut none = TestAssets { known: Vec::new() };
        let back = read_zip(Cursor::new(&bytes), &mut none).unwrap().scene;
        assert_eq!(back.objects[0].source, Source::Terrain(Arc::new(t.clone())));
        assert_eq!(back.objects[0].mesh.positions, t.mesh().positions);
    }
}
