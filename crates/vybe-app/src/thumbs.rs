//! Library thumbnails for models and terrains: each file is loaded and drawn with
//! [`mesh::thumbnail`] on a background thread, so the tabs fill in without stalling the UI.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui;

use vybe_core::import;
use vybe_core::mesh::{self, Mesh};

use crate::task::{Status, Task};

/// Thumbnail edge length in pixels.
pub const SIZE: usize = 96;
/// Edge length of the hover preview.
pub const LARGE: usize = 320;

/// One finished file: its mesh and picture, or why it couldn't be loaded.
pub struct Rendered {
    pub path: PathBuf,
    pub result: Result<(Arc<Mesh>, Vec<[u8; 4]>), String>,
}

/// Loads a model or terrain map and draws its thumbnail.
pub fn render(path: &Path, size: usize) -> vybe_core::Result<(Arc<Mesh>, Vec<[u8; 4]>)> {
    let m = import::load(path)?;
    let px = if import::kind_of(path) == Some(import::AssetKind::Terrain) {
        mesh::thumbnail_tilted(&terrain_preview(&m), size, [1.0; 3], TERRAIN_TILT)
    } else {
        mesh::thumbnail(&m, size, [1.0; 3])
    };
    Ok((m, px))
}

/// Terrains are wide and low: a steeper view fills the tile and shows their layout.
const TERRAIN_TILT: f32 = 45.0;

/// A terrain as it looks once placed: flattened to the scene's proportions
/// ([`import::TERRAIN_SCALE`]), keeping the height colours the viewport shows.
fn terrain_preview(m: &Mesh) -> Arc<Mesh> {
    let s = import::TERRAIN_SCALE;
    let flat = s.y / s.x.max(s.z);
    let pos = m
        .positions
        .iter()
        .map(|p| glam::Vec3::new(p.x, p.y * flat, p.z))
        .collect();
    // Normals are recomputed: flattening changes the slopes.
    Mesh::new(pos, None, Some(m.colors.clone()), m.indices.clone())
}

/// Renders `paths` in order, handing each result to `emit`. Stops early when `emit` returns
/// `false` (nobody wants the rest: the library was reloaded or the app is closing).
pub fn run(paths: Vec<PathBuf>, size: usize, mut emit: impl FnMut(Rendered) -> bool) {
    for path in paths {
        let result = render(&path, size).map_err(|e| e.chain());
        if !emit(Rendered { path, result }) {
            return;
        }
    }
}

/// What the Library can show for an asset right now.
pub enum Thumb<'a> {
    Loading,
    Failed,
    Ready(&'a egui::TextureHandle),
}

/// One Library tab's thumbnails: requested once per library, filled in as they arrive.
#[derive(Default)]
pub struct AssetThumbs {
    textures: HashMap<PathBuf, Option<egui::TextureHandle>>,
    worker: Option<Task<Rendered>>,
    /// Hover previews, rendered on request and kept.
    large: HashMap<PathBuf, Option<egui::TextureHandle>>,
    large_pending: HashMap<PathBuf, Task<Rendered>>,
}

fn to_texture(
    ctx: &egui::Context,
    path: &Path,
    px: Vec<[u8; 4]>,
    size: usize,
) -> egui::TextureHandle {
    let rgba: Vec<u8> = px.into_iter().flatten().collect();
    let image = egui::ColorImage::from_rgba_unmultiplied([size, size], &rgba);
    ctx.load_texture(
        format!("asset-{size}-{}", path.display()),
        image,
        egui::TextureOptions::LINEAR,
    )
}

impl AssetThumbs {
    /// Starts rendering `paths` in the background, unless already started.
    pub fn start(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        if self.worker.is_some() || !self.textures.is_empty() {
            return;
        }
        self.worker = Some(Task::spawn(ctx, move |sink| {
            run(paths, SIZE, |r| sink.send(r));
        }));
    }

    /// Turns finished pictures into textures. Returns the loaded meshes so the caller can cache
    /// them: adding a model whose thumbnail is showing is then instant.
    pub fn poll(&mut self, ctx: &egui::Context) -> Vec<(PathBuf, Arc<Mesh>)> {
        let mut meshes = Vec::new();
        if let Some(worker) = &mut self.worker {
            let (done, ended) = worker.drain();
            for r in done {
                let tex = match r.result {
                    Ok((m, px)) => {
                        meshes.push((r.path.clone(), m));
                        Some(to_texture(ctx, &r.path, px, SIZE))
                    }
                    Err(_) => None,
                };
                self.textures.insert(r.path, tex);
            }
            if ended {
                self.worker = None;
            }
        }
        let large = &mut self.large;
        self.large_pending.retain(|path, task| match task.poll() {
            Status::Running => true,
            Status::Sent(r) => {
                let tex = r
                    .result
                    .ok()
                    .map(|(_, px)| to_texture(ctx, &r.path, px, LARGE));
                large.insert(r.path, tex);
                false
            }
            Status::Ended => {
                large.insert(path.clone(), None);
                false
            }
        });
        meshes
    }

    /// The hover preview for `path`. The first call starts rendering it in the background;
    /// until it's ready this is [`Thumb::Loading`] (show the small picture meanwhile).
    pub fn large(&mut self, ctx: &egui::Context, path: &Path) -> Thumb<'_> {
        if !self.large.contains_key(path) && !self.large_pending.contains_key(path) {
            let p = path.to_path_buf();
            let task = Task::run(ctx, move || Rendered {
                result: render(&p, LARGE).map_err(|e| e.chain()),
                path: p,
            });
            self.large_pending.insert(path.to_path_buf(), task);
        }
        match self.large.get(path) {
            None => Thumb::Loading,
            Some(None) => Thumb::Failed,
            Some(Some(t)) => Thumb::Ready(t),
        }
    }

    pub fn get(&self, path: &Path) -> Thumb<'_> {
        match self.textures.get(path) {
            None => Thumb::Loading,
            Some(None) => Thumb::Failed,
            Some(Some(t)) => Thumb::Ready(t),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vybe-thumbs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const TETRA: &str = "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 3 2\nf 1 2 4\nf 1 4 3\nf 2 3 4\n";

    #[test]
    fn renders_a_model_file() {
        let d = temp_dir("ok");
        let p = d.join("tetra.obj");
        std::fs::write(&p, TETRA).unwrap();
        let (m, px) = render(&p, 32).unwrap();
        assert_eq!(m.triangle_count(), 4);
        assert_eq!(px.len(), 32 * 32);
        assert!(px.iter().filter(|p| p[3] == 255).count() > 100);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn bad_files_are_errors() {
        let d = temp_dir("bad");
        let empty = d.join("empty.obj");
        std::fs::write(&empty, "# nothing\n").unwrap();
        assert!(render(&empty, 32).is_err());
        assert!(render(&d.join("missing.dxf"), 32).is_err());
        assert!(render(&d.join("notes.txt"), 32).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn worker_reports_every_file_and_stops_when_dropped() {
        let d = temp_dir("run");
        let good = d.join("a.obj");
        std::fs::write(&good, TETRA).unwrap();
        let bad = d.join("b.obj");
        let mut got = Vec::new();
        run(vec![good.clone(), bad.clone()], 16, |r| {
            got.push(r);
            true
        });
        assert_eq!(got.len(), 2);
        assert!(got[0].path == good && got[0].result.is_ok());
        assert!(got[1].path == bad && got[1].result.is_err());

        // With nobody listening the worker gives up after the first file.
        let mut calls = 0;
        run(vec![good.clone(), good], 16, |_| {
            calls += 1;
            false
        });
        assert_eq!(calls, 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn large_previews_render_once_on_request() {
        let d = temp_dir("large");
        let good = d.join("a.obj");
        std::fs::write(&good, TETRA).unwrap();
        let bad = d.join("b.obj");
        let ctx = egui::Context::default();
        let mut t = AssetThumbs::default();
        assert!(matches!(t.large(&ctx, &good), Thumb::Loading));
        assert!(matches!(t.large(&ctx, &bad), Thumb::Loading));
        // Asking again while it renders doesn't start a second render.
        assert!(matches!(t.large(&ctx, &good), Thumb::Loading));
        assert_eq!(t.large_pending.len(), 2);
        for _ in 0..500 {
            t.poll(&ctx);
            if t.large_pending.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        match t.large(&ctx, &good) {
            Thumb::Ready(tex) => assert_eq!(tex.resolution(), [LARGE, LARGE]),
            _ => panic!("preview not ready"),
        }
        assert!(matches!(t.large(&ctx, &bad), Thumb::Failed));
        // Cached: no new render was queued, and the small thumbnails are untouched.
        assert!(t.large_pending.is_empty());
        assert!(matches!(t.get(&good), Thumb::Loading));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn thumbs_fill_in_as_results_arrive() {
        let d = temp_dir("ui");
        let good = d.join("a.obj");
        std::fs::write(&good, TETRA).unwrap();
        let bad = d.join("b.obj");
        let ctx = egui::Context::default();
        let mut t = AssetThumbs::default();
        assert!(matches!(t.get(&good), Thumb::Loading));
        t.start(&ctx, vec![good.clone(), bad.clone()]);
        let mut meshes = Vec::new();
        for _ in 0..500 {
            meshes.extend(t.poll(&ctx));
            if t.worker.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(matches!(t.get(&good), Thumb::Ready(_)));
        assert!(matches!(t.get(&bad), Thumb::Failed));
        assert_eq!(meshes.len(), 1);
        assert_eq!(meshes[0].0, good);
        // Finished: a second start doesn't render again.
        t.start(&ctx, vec![good.clone()]);
        assert!(t.worker.is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn terrain_thumbnail_is_flattened() {
        // A single central peak on a 32×32 map.
        let n = 32;
        let h: Vec<f32> = (0..n * n)
            .map(|i| {
                let (x, y) = ((i % n) as f32 - 15.5, (i / n) as f32 - 15.5);
                (1.0 - (x * x + y * y).sqrt() / 16.0).max(0.0)
            })
            .collect();
        let m = import::terrain_mesh(&h, n, n);
        let p = terrain_preview(&m);
        let s = import::TERRAIN_SCALE;
        let flat = s.y / s.x;
        assert!(
            (p.max.y - m.max.y * flat).abs() < 1e-4 && (p.min.y - m.min.y * flat).abs() < 1e-4,
            "heights {}..{} not flattened by {flat}",
            p.min.y,
            p.max.y
        );
        assert_eq!((p.min.x, p.max.x), (m.min.x, m.max.x), "width unchanged");
        assert_eq!(p.positions.len(), m.positions.len());
        // Same height colours as the placed terrain; normals redone for the gentler slopes.
        assert_eq!(p.colors, m.colors);
        assert!(
            p.colors[0] != p.colors[n / 2 * n + n / 2],
            "peak and corner look alike"
        );
        let steepest = |m: &Mesh| m.normals.iter().map(|v| v.y).fold(1.0f32, f32::min);
        assert!(
            steepest(&p) > steepest(&m),
            "flattened slopes should be gentler"
        );
        let px = mesh::thumbnail_tilted(&p, 48, [1.0; 3], TERRAIN_TILT);
        assert!(px.iter().filter(|q| q[3] == 255).count() > 48 * 48 / 4);
    }

    #[test]
    fn renders_a_terrain_file() {
        let d = temp_dir("tif");
        let p = d.join("bad.tif");
        std::fs::write(&p, b"II*\0garbage").unwrap();
        assert!(
            render(&p, 32).is_err(),
            "a broken TIFF is an error, not a panic"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn every_cd_asset_gets_a_thumbnail() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted/cd");
        if !root.is_dir() {
            return eprintln!("skipped: no extracted CD");
        }
        let mut sparse = 0;
        for a in import::scan(&root) {
            let (_, px) = render(&a.path, 48).unwrap_or_else(|e| panic!("{}: {e:#}", a.name));
            let lit = px.iter().filter(|p| p[3] == 255).count();
            assert!(lit > 0, "{} drew nothing", a.name);
            if a.kind == import::AssetKind::Terrain {
                assert!(lit > 48 * 48 / 4, "terrain {} covers only {lit}", a.name);
                continue;
            }
            // Wire-thin models (the power lines) cover only a few pixels at this size.
            if lit < 48 * 48 / 50 {
                sparse += 1;
            }
        }
        assert!(sparse <= 1, "{sparse} models barely show");
    }
}
