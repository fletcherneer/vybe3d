//! Library thumbnails for models and terrains: each file is loaded and drawn with
//! [`mesh::thumbnail`] on a background thread, so the tabs fill in without stalling the UI.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use eframe::egui;

use crate::import;
use crate::mesh::{self, Mesh};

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
pub fn render(path: &Path, size: usize) -> anyhow::Result<(Arc<Mesh>, Vec<[u8; 4]>)> {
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

/// Renders `paths` in order, sending each result. Stops early once the receiver is gone (the
/// library was reloaded or the app is closing). `notify` runs after every send.
pub fn run(paths: Vec<PathBuf>, size: usize, tx: Sender<Rendered>, notify: impl Fn()) {
    for path in paths {
        let result = render(&path, size).map_err(|e| format!("{e:#}"));
        if tx.send(Rendered { path, result }).is_err() {
            return;
        }
        notify();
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
    rx: Option<Receiver<Rendered>>,
    /// Hover previews, rendered one at a time on request and kept.
    large: HashMap<PathBuf, Option<egui::TextureHandle>>,
    large_pending: HashSet<PathBuf>,
    large_chan: Option<(Sender<Rendered>, Receiver<Rendered>)>,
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
        if self.rx.is_some() || !self.textures.is_empty() {
            return;
        }
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || run(paths, SIZE, tx, || repaint.request_repaint()));
        self.rx = Some(rx);
    }

    /// Turns finished pictures into textures. Returns the loaded meshes so the caller can cache
    /// them: adding a model whose thumbnail is showing is then instant.
    pub fn poll(&mut self, ctx: &egui::Context) -> Vec<(PathBuf, Arc<Mesh>)> {
        let mut meshes = Vec::new();
        while let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(r) => {
                    let tex = match r.result {
                        Ok((m, px)) => {
                            meshes.push((r.path.clone(), m));
                            Some(to_texture(ctx, &r.path, px, SIZE))
                        }
                        Err(_) => None,
                    };
                    self.textures.insert(r.path, tex);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.rx = None,
            }
        }
        if let Some((_, rx)) = &self.large_chan {
            while let Ok(r) = rx.try_recv() {
                self.large_pending.remove(&r.path);
                let tex = r
                    .result
                    .ok()
                    .map(|(_, px)| to_texture(ctx, &r.path, px, LARGE));
                self.large.insert(r.path, tex);
            }
        }
        meshes
    }

    /// The hover preview for `path`. The first call starts rendering it in the background;
    /// until it's ready this is [`Thumb::Loading`] (show the small picture meanwhile).
    pub fn large(&mut self, ctx: &egui::Context, path: &Path) -> Thumb<'_> {
        if !self.large.contains_key(path) && self.large_pending.insert(path.to_path_buf()) {
            let (tx, _) = self.large_chan.get_or_insert_with(channel);
            let (tx, path, repaint) = (tx.clone(), path.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                let result = render(&path, LARGE).map_err(|e| format!("{e:#}"));
                let _ = tx.send(Rendered { path, result });
                repaint.request_repaint();
            });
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
        let (tx, rx) = channel();
        let notified = std::cell::Cell::new(0);
        run(vec![good.clone(), bad.clone()], 16, tx, || {
            notified.set(notified.get() + 1)
        });
        let got: Vec<Rendered> = rx.iter().collect();
        assert_eq!(got.len(), 2);
        assert_eq!(notified.get(), 2);
        assert!(got[0].path == good && got[0].result.is_ok());
        assert!(got[1].path == bad && got[1].result.is_err());

        // With nobody listening the worker gives up after the first file.
        let (tx, rx) = channel();
        drop(rx);
        let notified = std::cell::Cell::new(0);
        run(vec![good.clone(), good], 16, tx, || {
            notified.set(notified.get() + 1)
        });
        assert_eq!(notified.get(), 0);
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
            if t.rx.is_none() {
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
        assert!(t.rx.is_none());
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
