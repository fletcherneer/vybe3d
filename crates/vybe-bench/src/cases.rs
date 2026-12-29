//! What gets rendered and compared: every scene in the reference library, and every material
//! and texture preset on the CD that carries Bryce's own thumbnail of it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use vybe_ccmf::CcmfFile;
use vybe_core::camera::Camera;
use vybe_core::material::ObjectMaterial;
use vybe_formats::material::MaterialPreset;
use vybe_formats::preview::Preview;
use vybe_formats::texture::TexturePreset;
use vybe_materials::texture::{preview_color, preview_point};
use vybe_materials::{Tables, TextureEval};
use vybe_render::preview::{PreviewScene, SIZE};
use vybe_render::scene::RenderScene;
use vybe_render::{Image, Progress, Settings, render_tiles};

use crate::library::Library;
use crate::{Paths, picture};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Suite {
    /// The original's renders of whole scenes, from the reference library.
    Scenes,
    /// Bryce's thumbnails of material presets.
    Materials,
    /// Bryce's thumbnails of texture presets.
    Textures,
}

impl Suite {
    pub const ALL: [Self; 3] = [Self::Scenes, Self::Materials, Self::Textures];

    pub fn name(self) -> &'static str {
        match self {
            Self::Scenes => "scenes",
            Self::Materials => "materials",
            Self::Textures => "textures",
        }
    }
}

enum Source {
    Scene,
    Material {
        library: String,
        preset: Box<MaterialPreset>,
    },
    Texture(Box<TexturePreset>),
}

pub struct Case {
    /// Unique and stable: what baselines and flags go by.
    pub id: String,
    pub suite: Suite,
    pub name: String,
    /// The folder or preset library it's in.
    pub group: String,
    source: Source,
}

/// A finished render and what it's compared with.
pub struct Pair {
    pub ours: Image,
    pub theirs: Image,
    /// The pixels that count, if not all do.
    pub mask: Option<Vec<bool>>,
    /// How many of the scene's objects vybe3d can't open yet.
    pub skipped: usize,
}

/// What's needed from the user's CD to render.
pub struct Assets {
    tables: Arc<Tables>,
    moon: Option<Arc<Preview>>,
}

/// Every file below `dir`, sorted.
pub fn files(dir: &Path) -> Vec<PathBuf> {
    let (mut out, mut dirs) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            // By the entry's own type, so links can't send us round in circles.
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(e.path()),
                _ => out.push(e.path()),
            }
        }
    }
    out.sort();
    out
}

impl Assets {
    /// `None` if the CD hasn't been extracted.
    pub fn load(paths: &Paths) -> Result<Option<Self>> {
        let Ok(exe) = std::fs::read(paths.data.join("prog/Bryce 3D.exe")) else {
            return Ok(None);
        };
        let tables = vybe_formats::pe::bryce_texture_tables(&exe)
            .context("reading the noise tables from Bryce 3D.exe")?;
        let moon = std::fs::read(paths.data.join("prog/Data/moonimage.dat"))
            .ok()
            .and_then(|d| CcmfFile::parse(d).ok())
            .and_then(|f| vybe_formats::picture::moon_image(&f).ok())
            .map(Arc::new);
        Ok(Some(Self {
            tables: Arc::new(Tables::from_bryce(&tables)),
            moon,
        }))
    }
}

/// All the cases of the given suites, in the order they run.
pub fn find(paths: &Paths, library: &Library, suites: &[Suite]) -> Result<Vec<Case>> {
    let mut out = Vec::new();
    if suites.contains(&Suite::Scenes) {
        for (id, _) in library.references() {
            let (group, name) = id.rsplit_once("__").unwrap_or(("", id));
            out.push(Case {
                id: id.to_owned(),
                suite: Suite::Scenes,
                name: name.to_owned(),
                group: group.replace("__", " / "),
                source: Source::Scene,
            });
        }
    }
    if suites.contains(&Suite::Materials) {
        for (library, f) in containers(&paths.cd(), "mat")? {
            let presets = vybe_formats::material::read_library(&f)
                .with_context(|| format!("in {library}"))?;
            for (i, preset) in presets.into_iter().enumerate() {
                if standard_scene(&preset) {
                    out.push(Case {
                        id: format!("material/{library}/{i:02} {}", preset.name),
                        suite: Suite::Materials,
                        name: preset.name.clone(),
                        group: library.clone(),
                        source: Source::Material {
                            library: library.clone(),
                            preset: Box::new(preset),
                        },
                    });
                }
            }
        }
    }
    if suites.contains(&Suite::Textures) {
        for (library, f) in containers(&paths.data.join("prog/Presets"), "brt")? {
            let presets =
                vybe_formats::texture::read_library(&f).with_context(|| format!("in {library}"))?;
            for (i, preset) in presets.into_iter().enumerate() {
                if preset.preview.is_some() {
                    out.push(Case {
                        id: format!("texture/{library}/{i:02} {}", preset.name),
                        suite: Suite::Textures,
                        name: preset.name.clone(),
                        group: library.clone(),
                        source: Source::Texture(Box::new(preset)),
                    });
                }
            }
        }
    }
    make_unique(&mut out);
    Ok(out)
}

/// Two libraries can share a file name; the later one's ids get a number.
fn make_unique(cases: &mut [Case]) {
    let mut seen = HashSet::new();
    for c in cases {
        let base = c.id.clone();
        let mut n = 2;
        while !seen.insert(c.id.clone()) {
            c.id = format!("{base} ({n})");
            n += 1;
        }
    }
}

/// The Bryce files with this extension below `dir`, by name.
fn containers(dir: &Path, extension: &str) -> Result<Vec<(String, CcmfFile)>> {
    let wanted = |p: &PathBuf| {
        p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(extension))
    };
    files(dir)
        .into_iter()
        .filter(wanted)
        .map(|p| {
            let f = CcmfFile::parse(std::fs::read(&p)?)
                .with_context(|| format!("in {}", p.display()))?;
            let name = p.file_stem().unwrap_or_default().to_string_lossy();
            Ok((name.into_owned(), f))
        })
        .collect()
}

/// Thumbnails of Bryce's standard material scene (a sphere on grey ground under a blue sky)
/// have its sky colour at the top left and its ground below. Others show close-ups, cylinders
/// or terrains, which we can't set up.
fn standard_scene(p: &MaterialPreset) -> bool {
    p.preview
        .as_ref()
        .is_some_and(|pv| pv.pixel(2, 0) == [57, 90, 239] && pv.pixel(2, 60)[0].abs_diff(214) < 10)
}

/// Inside the sphere, as measured on the thumbnails (centre 48.5, 45.5; radius 33.5), less a
/// margin for its antialiased edge.
fn sphere_mask() -> Vec<bool> {
    (0..SIZE * SIZE)
        .map(|i| {
            let (x, y) = ((i % SIZE) as f32 + 0.5, (i / SIZE) as f32 + 0.5);
            (x - 48.5).hypot(y - 45.5) < 31.0
        })
        .collect()
}

/// Progress of a render: the reference first, then our picture each time it grows.
pub trait Watch: Sync {
    fn reference(&self, _picture: &Image) {}
    fn drawn(&self, _so_far: &Image) {}
}

/// Watches nothing.
impl Watch for () {}

/// A case that's ready to draw: the slow, one-core part is behind it.
pub struct Prepared<'a> {
    theirs: Image,
    mask: Option<Vec<bool>>,
    skipped: usize,
    work: Work<'a>,
    /// How long preparing took, in seconds.
    pub seconds: f64,
}

enum Work<'a> {
    Trace {
        scene: Box<RenderScene>,
        camera: Camera,
        settings: Settings,
    },
    Texture(&'a TexturePreset, &'a Tables),
}

impl Case {
    /// Gets the case ready. `quick` renders scenes at half size without anti-aliasing.
    pub fn prepare<'a>(
        &'a self,
        library: &Library,
        assets: &'a Assets,
        quick: bool,
    ) -> Result<Prepared<'a>> {
        let start = Instant::now();
        let once = Settings {
            samples: 1,
            ..Default::default()
        };
        let mut p = match &self.source {
            Source::Scene => self.prepare_scene(library, assets, quick)?,
            Source::Material { library, preset } => {
                let (scene, camera) = PreviewScene::default().build(
                    &ObjectMaterial::from_preset(library, preset),
                    &|_, id| preset.texture(id).cloned(),
                    assets.tables.clone(),
                );
                Prepared {
                    theirs: thumbnail(preset.preview.as_ref())?,
                    mask: Some(sphere_mask()),
                    skipped: 0,
                    work: Work::Trace {
                        scene: Box::new(scene),
                        camera,
                        settings: once,
                    },
                    seconds: 0.0,
                }
            }
            Source::Texture(preset) => Prepared {
                theirs: thumbnail(preset.preview.as_ref())?,
                mask: None,
                skipped: 0,
                work: Work::Texture(preset, &assets.tables),
                seconds: 0.0,
            },
        };
        p.seconds = start.elapsed().as_secs_f64();
        Ok(p)
    }

    fn prepare_scene<'a>(
        &self,
        library: &Library,
        assets: &Assets,
        quick: bool,
    ) -> Result<Prepared<'a>> {
        let reference = library
            .get(&self.id)
            .context("it's no longer in the reference library")?;
        let mut theirs = library.picture(&self.id, reference)?;
        if quick {
            theirs = picture::halve(&theirs);
        }
        let opened = vybe_core::br3::read_file(&library.scene_path(reference)?)
            .map_err(|e| anyhow!(e.chain()))?;
        let camera = opened.camera.context("the scene has no camera")?;
        let textures = |m: &ObjectMaterial, id: u32| m.texture(id).cloned();
        let scene = RenderScene::new(&opened.scene, &textures, assets.tables.clone())
            .with_moon(assets.moon.clone());
        Ok(Prepared {
            theirs,
            mask: None,
            skipped: opened.skipped.len(),
            work: Work::Trace {
                scene: Box::new(scene),
                camera,
                settings: Settings {
                    samples: if quick { 1 } else { 2 },
                    ..Default::default()
                },
            },
            seconds: 0.0,
        })
    }
}

impl Prepared<'_> {
    pub fn draw(self, watch: &dyn Watch) -> Pair {
        watch.reference(&self.theirs);
        let size = (self.theirs.width, self.theirs.height);
        let ours = match &self.work {
            Work::Trace {
                scene,
                camera,
                settings,
            } => {
                let ours = Mutex::new(Image::new(size.0, size.1));
                render_tiles(scene, camera, size, settings, |news| {
                    if let Progress::Done(tile, rgb) = news {
                        let mut img = ours.lock().unwrap_or_else(|e| e.into_inner());
                        img.put_tile(tile, &rgb);
                        watch.drawn(&img);
                    }
                    true
                });
                ours.into_inner().unwrap_or_else(|e| e.into_inner())
            }
            Work::Texture(preset, tables) => {
                let ours = render_texture(preset, tables, size.0);
                watch.drawn(&ours);
                ours
            }
        };
        Pair {
            ours,
            theirs: self.theirs,
            mask: self.mask,
            skipped: self.skipped,
        }
    }
}

/// How many cases are prepared at once, and how many wait to be drawn. Scenes can be big, so
/// not many.
const PREPARING: usize = 4;
const READY: usize = 2;

/// Gives `draw` every case (by its place in `cases`) as it's ready. The rest are prepared
/// meanwhile, on other threads, so the order can vary a little.
pub fn each<'a>(
    cases: &'a [Case],
    library: &Library,
    assets: &'a Assets,
    quick: bool,
    mut draw: impl FnMut(usize, Result<Prepared<'a>>),
) {
    let next = AtomicUsize::new(0);
    let (send, ready) = std::sync::mpsc::sync_channel(READY);
    std::thread::scope(|s| {
        for _ in 0..PREPARING {
            let (send, next) = (send.clone(), &next);
            s.spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(case) = cases.get(i) else { return };
                    if send
                        .send((i, case.prepare(library, assets, quick)))
                        .is_err()
                    {
                        return;
                    }
                }
            });
        }
        drop(send);
        for (i, prepared) in ready {
            draw(i, prepared);
        }
    });
}

fn thumbnail(p: Option<&Preview>) -> Result<Image> {
    p.map(picture::from_preview).context("it has no thumbnail")
}

/// The texture laid flat, the way Bryce's thumbnails show it.
fn render_texture(preset: &TexturePreset, tables: &Tables, side: u32) -> Image {
    let eval = TextureEval::new(&preset.texture);
    let mut out = Image::new(side, side);
    for (i, px) in out.rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let side = side as usize;
        let (point, env) = preview_point(i % side, i / side, side);
        px.copy_from_slice(&preview_color(
            &preset.texture,
            &eval.sample(tables, point, &env),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_made_unique_the_same_way_every_time() {
        let case = |id: &str| Case {
            id: id.into(),
            suite: Suite::Scenes,
            name: String::new(),
            group: String::new(),
            source: Source::Scene,
        };
        let mut cases = vec![case("a"), case("b"), case("a"), case("a")];
        make_unique(&mut cases);
        let ids: Vec<_> = cases.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "a (2)", "a (3)"]);
    }

    #[test]
    fn the_mask_covers_the_sphere_only() {
        let m = sphere_mask();
        let at = |x: u32, y: u32| m[(y * SIZE + x) as usize];
        assert!(at(48, 45) && at(48, 16) && !at(48, 10) && !at(0, 0));
    }

    #[test]
    fn missing_folders_have_no_cases() {
        let nowhere = std::env::temp_dir().join("vybe-bench-nowhere");
        assert!(files(&nowhere).is_empty());
        let paths = Paths {
            root: nowhere.clone(),
            data: nowhere.clone(),
            bench: nowhere.clone(),
        };
        let library = Library::open(&nowhere, &nowhere).unwrap();
        assert!(find(&paths, &library, &Suite::ALL).unwrap().is_empty());
        assert!(Assets::load(&paths).unwrap().is_none());
    }
}
