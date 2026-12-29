//! Turns files into meshes: OBJ (+MTL colours), DXF 3DFACE models, and greyscale TIFF terrain maps.
//! Also scans the extracted CD for importable assets.

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vybe_formats::picture::{Picture, PictureTexture};
use vybe_formats::preview::Preview;

use crate::material::{PICTURE_WRAP, picture_scale};

use crate::error::{Context, Result, bail, ensure};
use glam::Vec3;
use vybe_formats::{dxf, tiff};

use crate::mesh::Mesh;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AssetKind {
    Model,
    Terrain,
}

pub struct Asset {
    pub name: String,
    /// Folder it came from, for grouping in the browser.
    pub group: String,
    pub path: PathBuf,
    pub kind: AssetKind,
}

pub fn kind_of(path: &Path) -> Option<AssetKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "obj" | "dxf" => Some(AssetKind::Model),
        "tif" | "tiff" => Some(AssetKind::Terrain),
        _ => None,
    }
}

/// Where the CD keeps its sample scenes and its tutorial scenes.
const SAMPLE_SCENES: &str = "Sample Scenes With Animation";
const TUTORIAL_SCENES: &str = "BryceTutorial";
/// The heading the tutorial scenes go under.
pub const TUTORIALS: &str = "Tutorials";

/// Scenes to start from, under one heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExampleGroup {
    pub title: String,
    /// What to call each, and its file.
    pub scenes: Vec<(String, PathBuf)>,
}

/// The CD's scenes: the samples under the folder each is in (its author's), then the
/// tutorials together. Empty without a CD.
pub fn example_scenes(cd_root: &Path) -> Vec<ExampleGroup> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if crate::br3::is_scene(&p) {
                out.push(p);
            }
        }
    }
    let named = |path: PathBuf| {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().trim().to_owned())
            .unwrap_or_default();
        let name = match crate::names::tidy_file_name(&stem) {
            t if t.is_empty() => stem,
            t => t,
        };
        (name, path)
    };

    let mut groups = std::collections::BTreeMap::<String, Vec<_>>::new();
    let mut samples = Vec::new();
    walk(&cd_root.join(SAMPLE_SCENES), &mut samples);
    for path in samples {
        let folder = path
            .parent()
            .and_then(Path::file_name)
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        groups.entry(folder).or_default().push(named(path));
    }
    let mut tutorials = Vec::new();
    walk(&cd_root.join(TUTORIAL_SCENES), &mut tutorials);

    let mut out: Vec<ExampleGroup> = groups
        .into_iter()
        .map(|(title, scenes)| ExampleGroup { title, scenes })
        .collect();
    if !tutorials.is_empty() {
        out.push(ExampleGroup {
            title: TUTORIALS.into(),
            scenes: tutorials.into_iter().map(named).collect(),
        });
    }
    for g in &mut out {
        g.scenes
            .sort_by_key(|(name, path)| (name.to_lowercase(), path.clone()));
    }
    out
}

/// Models anywhere on the CD, plus the terrain maps (other TIFFs are textures and gels).
pub fn scan(cd_root: &Path) -> Vec<Asset> {
    fn walk(dir: &Path, out: &mut Vec<Asset>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
                continue;
            }
            let Some(kind) = kind_of(&p) else { continue };
            let group = p
                .parent()
                .and_then(|d| d.file_name())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if kind == AssetKind::Terrain && !group.to_lowercase().contains("terrain") {
                continue;
            }
            // Readable where we can; a placeholder keeps its file name, for layers to use.
            let stem = p
                .file_stem()
                .map(|s| s.to_string_lossy().trim().to_owned())
                .unwrap_or_default();
            let name = match crate::names::tidy_file_name(&stem) {
                t if t.is_empty() => stem,
                t => t,
            };
            out.push(Asset {
                name,
                group,
                path: p,
                kind,
            });
        }
    }
    let mut out = Vec::new();
    walk(cd_root, &mut out);
    out.sort_by(|a, b| (&a.group, a.name.to_lowercase()).cmp(&(&b.group, b.name.to_lowercase())));
    out
}

pub fn load(path: &Path) -> Result<Arc<Mesh>> {
    match kind_of(path) {
        Some(AssetKind::Terrain) => load_terrain(path),
        Some(AssetKind::Model) if is_ext(path, "dxf") => load_dxf(path),
        Some(AssetKind::Model) => load_obj(path),
        None => bail!("unsupported file type: {}", path.display()),
    }
}

/// The image files [`load_picture`] reads.
pub const PICTURE_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "bmp"];

/// Larger pictures are scaled down to fit this many pixels on a side.
pub const MAX_PICTURE_SIDE: u32 = 2048;
/// Images with a side longer than this aren't read at all.
const MAX_PICTURE_SOURCE: u32 = 16_384;
/// How many times a new picture repeats across an object, along each axis.
const NEW_PICTURE_REPEATS: f64 = 1.0;

/// Reads an image file as a picture to put on an object: wrapped around it, shown once.
pub fn load_picture(path: &Path) -> Result<Picture> {
    let what = || format!("can't read the picture {}", path.display());
    let mut reader = image::ImageReader::open(path)
        .with_context(what)?
        .with_guessed_format()
        .with_context(what)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_PICTURE_SOURCE);
    limits.max_image_height = Some(MAX_PICTURE_SOURCE);
    reader.limits(limits);
    let mut decoded = reader.decode().with_context(what)?;
    if decoded.width().max(decoded.height()) > MAX_PICTURE_SIDE {
        decoded = decoded.thumbnail(MAX_PICTURE_SIDE, MAX_PICTURE_SIDE);
    }
    let rgba = decoded.into_rgba8();
    let (width, height) = (rgba.width() as usize, rgba.height() as usize);
    ensure!(width > 0 && height > 0, "{} is empty", path.display());
    let scale = picture_scale(NEW_PICTURE_REPEATS);
    Ok(Picture {
        texture: PictureTexture {
            name: path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            mapping: PICTURE_WRAP,
            mirrored: false,
            scale: [scale; 3],
            offset: [0.0; 3],
            image: 0,
        },
        image: Arc::new(Preview {
            width,
            height,
            rgb: rgba.pixels().map(|p| [p[0], p[1], p[2]]).collect(),
            mask: rgba.pixels().map(|p| p[3]).collect(),
        }),
    })
}

fn is_ext(p: &Path, e: &str) -> bool {
    p.extension().is_some_and(|x| x.eq_ignore_ascii_case(e))
}

/// Old Mac files use bare CR line endings, which line-based parsers can't see.
fn normalized_text(path: &Path) -> Result<Vec<u8>> {
    let d = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let mut out = Vec::with_capacity(d.len());
    let mut i = 0;
    while i < d.len() {
        if d[i] == b'\r' {
            out.push(b'\n');
            if d.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
        } else {
            out.push(d[i]);
        }
        i += 1;
    }
    Ok(out)
}

fn load_obj(path: &Path) -> Result<Arc<Mesh>> {
    let text = normalized_text(path)?;
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let opts = tobj::LoadOptions {
        triangulate: true,
        single_index: true,
        ..Default::default()
    };
    let (models, mats) = tobj::load_obj_buf(&mut BufReader::new(&text[..]), &opts, |mtl| {
        // Resolve case-insensitively next to the OBJ; a missing MTL just means no colours.
        let wanted = mtl.file_name().map(|s| s.to_string_lossy().to_lowercase());
        let found = std::fs::read_dir(&dir).ok().and_then(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .find(|p| p.file_name().map(|s| s.to_string_lossy().to_lowercase()) == wanted)
        });
        let Some(p) = found else {
            return Err(tobj::LoadError::OpenFileFailed);
        };
        let t = normalized_text(&p).map_err(|_| tobj::LoadError::ReadError)?;
        tobj::load_mtl_buf(&mut BufReader::new(&t[..]))
    })
    .with_context(|| format!("parsing {}", path.display()))?;
    let mats = mats.unwrap_or_default();
    let (mut pos, mut nrm, mut col, mut idx) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut all_normals = true;
    for m in &models {
        let m = &m.mesh;
        let base = pos.len() as u32;
        let n = m.positions.len() / 3;
        let c = m
            .material_id
            .and_then(|i| mats.get(i))
            .and_then(|mt| mt.diffuse)
            .unwrap_or([0.8; 3]);
        for v in 0..n {
            pos.push(Vec3::from_slice(&m.positions[v * 3..v * 3 + 3]));
            col.push(c);
        }
        if m.normals.len() == m.positions.len() {
            nrm.extend(
                m.normals
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|c| Vec3::from_array(*c)),
            );
        } else {
            all_normals = false;
        }
        idx.extend(m.indices.iter().map(|&i| base + i));
    }
    finish_model(pos, all_normals.then_some(nrm), Some(col), idx)
}

fn load_dxf(path: &Path) -> Result<Arc<Mesh>> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let m = dxf::parse(&data).with_context(|| format!("parsing {}", path.display()))?;
    // Unshared vertices: flat shading suits these faceted models. Colour by ACI, else by layer.
    let pos: Vec<Vec3> = m.positions.iter().map(|&p| Vec3::from(p)).collect();
    let layer_tint = |l: u32| {
        let h = (l as f32 * 0.618_034).fract();
        hsv(h, 0.25, 0.85)
    };
    let col: Vec<[f32; 3]> = (0..pos.len())
        .map(|v| {
            let t = v / 3;
            match m.colors[t] {
                0 | 7 | 256 if m.layers.len() > 1 => layer_tint(m.layer[t]),
                c => dxf::aci_rgb(c),
            }
        })
        .collect();
    let nrm: Vec<Vec3> = pos
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|t| {
            let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or(Vec3::Y);
            [n; 3]
        })
        .collect();
    let idx = (0..pos.len() as u32).collect();
    finish_model(pos, Some(nrm), Some(col), idx)
}

/// Centre the model and scale it uniformly into the unit cube [-1, 1]³, like Bryce does on import.
fn finish_model(
    mut pos: Vec<Vec3>,
    nrm: Option<Vec<Vec3>>,
    col: Option<Vec<[f32; 3]>>,
    idx: Vec<u32>,
) -> Result<Arc<Mesh>> {
    if pos.is_empty() || idx.is_empty() {
        bail!("the file contains no geometry");
    }
    if idx.iter().any(|&i| i as usize >= pos.len()) {
        bail!("face refers to a missing vertex");
    }
    let (min, max) = pos.iter().fold(
        (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
        |(a, b), p| (a.min(*p), b.max(*p)),
    );
    let centre = (min + max) * 0.5;
    let half = ((max - min) * 0.5).max_element().max(1e-9);
    for p in &mut pos {
        *p = (*p - centre) / half;
    }
    Ok(Mesh::new(pos, nrm, col, idx))
}

/// The grid a picture becomes when imported as a terrain: 128 × 128, the resolution Bryce gives
/// a new terrain (docs/formats/terrain.md). Pictures of another size are resampled to it.
pub const TERRAIN_GRID: usize = 128;

/// How a terrain is sized when placed in the scene. Its mesh spans [-1, 1]³, so this makes it
/// 120 units across and 12 high: a tenth of its width, the median proportion of the terrains in
/// Bryce's own Terrain Libraries (their object scales put height at 4–26% of width, mostly
/// 7.5–12.6%). Taller terrains turn every slope into a cliff.
pub const TERRAIN_SCALE: Vec3 = Vec3::new(60.0, 6.0, 60.0);

/// How a height picture becomes a terrain surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerrainSurface {
    /// Exactly as Bryce builds it: the picture averaged into a 128² grid, flat triangles.
    /// Faithful, but coarse pictures of sharp shapes come out jagged.
    Bryce,
    /// vybe3d's default: the full picture, rebuilt at twice its resolution as a smooth
    /// surface ([`smooth_grid`]). Sharp crests lose their pixel-to-pixel ripple.
    Smooth,
}

/// The surface terrains get when they're loaded.
pub const TERRAIN_SURFACE: TerrainSurface = TerrainSurface::Smooth;

/// The densest grid a smoothed terrain gets, per side: 512² is about half a million triangles.
pub const SMOOTH_GRID_MAX: usize = 512;

fn load_terrain(path: &Path) -> Result<Arc<Mesh>> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let img = tiff::decode(&data).with_context(|| format!("decoding {}", path.display()))?;
    let (w, h) = (img.width as usize, img.height as usize);
    Ok(picture_terrain(&img.luminance(), w, h, TERRAIN_SURFACE))
}

/// A terrain mesh from a `w` × `h` height picture (row-major, 0..1, black = low).
pub fn picture_terrain(map: &[f32], w: usize, h: usize, surface: TerrainSurface) -> Arc<Mesh> {
    match surface {
        TerrainSurface::Bryce => terrain_mesh(&fit_to_grid(map, w, h, TERRAIN_GRID), TERRAIN_GRID),
        TerrainSurface::Smooth => {
            let n = (2 * w.max(h)).clamp(2, SMOOTH_GRID_MAX);
            terrain_mesh(&smooth_grid(map, w, h, n), n)
        }
    }
}

/// Evaluates a `w` × `h` height map as a uniform cubic B-spline surface on an `n` × `n` grid
/// spanning it end to end. A B-spline doesn't pass through each sample but blends every point
/// from its 4 × 4 neighbours with smooth weights, so detail finer than about two pixels (the
/// ripple along a sharp crest drawn on a coarse grid) is filtered out while broad shapes stay.
/// Edges are clamped. Missing values read as 0.
pub fn smooth_grid(map: &[f32], w: usize, h: usize, n: usize) -> Vec<f32> {
    let (w, h, n) = (w.max(1), h.max(1), n.max(2));
    let px = |x: usize, z: usize| map.get(z * w + x).copied().unwrap_or(0.0);
    // For grid point i along an axis of `len` samples: the four sample indices and weights.
    let taps = |i: usize, len: usize| -> ([usize; 4], [f32; 4]) {
        let u = i as f32 / (n - 1) as f32 * (len - 1) as f32;
        let k = (u.floor() as usize).min(len.saturating_sub(2));
        let t = (u - k as f32).clamp(0.0, 1.0);
        let idx = [-1isize, 0, 1, 2].map(|d| (k as isize + d).clamp(0, len as isize - 1) as usize);
        let (t2, t3) = (t * t, t * t * t);
        let weights = [
            (1.0 - t).powi(3) / 6.0,
            (3.0 * t3 - 6.0 * t2 + 4.0) / 6.0,
            (-3.0 * t3 + 3.0 * t2 + 3.0 * t + 1.0) / 6.0,
            t3 / 6.0,
        ];
        (idx, weights)
    };
    // Separable: across x for every picture row, then across z.
    let xs: Vec<_> = (0..n).map(|x| taps(x, w)).collect();
    let rows: Vec<f32> = (0..h)
        .flat_map(|z| {
            xs.iter()
                .map(move |(i, wt)| (0..4).map(|k| wt[k] * px(i[k], z)).sum::<f32>())
        })
        .collect();
    let mut out = vec![0.0; n * n];
    for z in 0..n {
        let (i, wt) = taps(z, h);
        for x in 0..n {
            out[z * n + x] = (0..4).map(|k| wt[k] * rows[i[k] * n + x]).sum();
        }
    }
    out
}

/// Resamples a `w` × `h` height map (row-major) to an `n` × `n` grid the way Bryce applies a
/// picture to a terrain (docs/formats/terrain.md): copied as is when the sizes match, averaged
/// over blocks when shrinking (so a 256² picture in a 128² grid takes the mean of each 2 × 2),
/// and interpolated bilinearly when enlarging. A map with missing values reads them as 0.
pub fn fit_to_grid(map: &[f32], w: usize, h: usize, n: usize) -> Vec<f32> {
    let (w, h, n) = (w.max(1), h.max(1), n.max(1));
    let px = |x: usize, z: usize| map.get(z * w + x).copied().unwrap_or(0.0);
    if w == n && h == n {
        return (0..n * n).map(|i| px(i % n, i / n)).collect();
    }
    // Each grid point's span of the map along one axis: [start, end) for averaging.
    let span = |i: usize, len: usize| (i * len / n, ((i + 1) * len / n).max(i * len / n + 1));
    // Where a grid point falls on the map, ends to ends, for interpolation.
    let at = |i: usize, len: usize| i as f32 / (n.max(2) - 1) as f32 * (len - 1) as f32;
    let mut out = Vec::with_capacity(n * n);
    for z in 0..n {
        for x in 0..n {
            let v = if w >= n && h >= n {
                let ((x0, x1), (z0, z1)) = (span(x, w), span(z, h));
                let sum: f32 = (z0..z1)
                    .flat_map(|z| (x0..x1).map(move |x| (x, z)))
                    .map(|(x, z)| px(x, z))
                    .sum();
                sum / ((x1 - x0) * (z1 - z0)) as f32
            } else {
                let (fx, fz) = (at(x, w), at(z, h));
                let (x0, z0) = (fx as usize, fz as usize);
                let (x1, z1) = ((x0 + 1).min(w - 1), (z0 + 1).min(h - 1));
                let (tx, tz) = (fx - x0 as f32, fz - z0 as f32);
                let a = px(x0, z0) + (px(x1, z0) - px(x0, z0)) * tx;
                let b = px(x0, z1) + (px(x1, z1) - px(x0, z1)) * tx;
                a + (b - a) * tz
            };
            out.push(v);
        }
    }
    out
}

/// A terrain mesh from an `n` × `n` height grid (row-major, heights 0..1, black = low) over
/// [-1, 1]², heights mapped to y = -1..1. Built the way Bryce renders terrains
/// (docs/formats/terrain.md): two flat triangles per cell, always split along the same diagonal,
/// with smooth shading normals taken from the height grid. Missing values read as 0.
pub fn terrain_mesh(grid: &[f32], n: usize) -> Arc<Mesh> {
    terrain_mesh_where(grid, n, |_| true)
}

/// [`terrain_mesh`] without the triangles that have a corner whose height fails `keep`: how a
/// terrain's clipping bracket cuts parts of it away.
pub fn terrain_mesh_where(grid: &[f32], n: usize, keep: impl Fn(f32) -> bool) -> Arc<Mesh> {
    let n = n.max(2);
    let sample = |x: usize, z: usize| grid.get(z * n + x).copied().unwrap_or(0.0);
    let (mut pos, mut col) = (Vec::with_capacity(n * n), Vec::with_capacity(n * n));
    for z in 0..n {
        for x in 0..n {
            let y = sample(x, z);
            pos.push(Vec3::new(
                x as f32 / (n - 1) as f32 * 2.0 - 1.0,
                y * 2.0 - 1.0,
                z as f32 / (n - 1) as f32 * 2.0 - 1.0,
            ));
            col.push(terrain_color(y));
        }
    }
    let normals = grid_normals(&pos, n);
    let mut triangles = grid_triangles(n);
    let kept: Vec<bool> = (0..n * n).map(|i| keep(sample(i % n, i / n))).collect();
    if kept.contains(&false) {
        triangles = triangles
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|t| t.iter().all(|&i| kept[i as usize]))
            .flatten()
            .copied()
            .collect();
    }
    Mesh::new(pos, Some(normals), Some(col), triangles)
}

/// Triangles for an `n` × `n` grid of vertices (row-major, x across, z down), two per cell.
/// Like Bryce, every cell is split along the same diagonal, from (x+1, z) to (x, z+1).
fn grid_triangles(n: usize) -> Vec<u32> {
    let mut idx = Vec::with_capacity(n.saturating_sub(1).pow(2) * 6);
    for z in 0..n.saturating_sub(1) {
        for x in 0..n - 1 {
            // a ─ a+1
            // │ ╱  │
            // b ─ b+1
            let (a, b) = ((z * n + x) as u32, ((z + 1) * n + x) as u32);
            idx.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    idx
}

/// Bryce's terrain shading normals: at each vertex, the central difference of its neighbours'
/// heights across x and across z, with indices clamped at the edges. They come from the height
/// grid rather than the triangles, so shading stays smooth whichever way a cell is split.
fn grid_normals(pos: &[Vec3], n: usize) -> Vec<Vec3> {
    let at = |x: usize, z: usize| pos[z * n + x];
    let mut normals = Vec::with_capacity(n * n);
    for z in 0..n {
        for x in 0..n {
            let (l, r) = (at(x.saturating_sub(1), z), at((x + 1).min(n - 1), z));
            let (u, d) = (at(x, z.saturating_sub(1)), at(x, (z + 1).min(n - 1)));
            // The slope across each axis, over however far apart the two samples are.
            let dx = (r.y - l.y) / (r.x - l.x);
            let dz = (d.y - u.y) / (d.z - u.z);
            normals.push(Vec3::new(-dx, 1.0, -dz).normalize());
        }
    }
    normals
}

/// An earthy height ramp: sand → grass → rock → snow.
fn terrain_color(h: f32) -> [f32; 3] {
    const STOPS: [(f32, [f32; 3]); 5] = [
        (0.0, [0.55, 0.5, 0.38]),
        (0.15, [0.42, 0.48, 0.3]),
        (0.5, [0.47, 0.42, 0.36]),
        (0.8, [0.6, 0.58, 0.55]),
        (1.0, [0.95, 0.95, 0.97]),
    ];
    for w in STOPS.windows(2) {
        let ((h0, c0), (h1, c1)) = (w[0], w[1]);
        if h <= h1 {
            let t = ((h - h0) / (h1 - h0)).clamp(0.0, 1.0);
            return [
                c0[0] + (c1[0] - c0[0]) * t,
                c0[1] + (c1[1] - c0[1]) * t,
                c0[2] + (c1[2] - c0[2]) * t,
            ];
        }
    }
    STOPS[4].1
}

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let k = |n: f32| {
        let k = (n + h * 6.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [k(5.0), k(3.0), k(1.0)]
}

#[cfg(test)]
mod picture_tests {
    use super::*;

    #[test]
    fn pictures_load_with_their_alpha_and_big_ones_shrink() {
        let dir = std::env::temp_dir().join(format!("vybe-picture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("Label.png");
        image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba([x as u8, 2, 3, x as u8 * 255]))
            .save(&small)
            .unwrap();
        let p = load_picture(&small).unwrap();
        assert_eq!((p.image.width, p.image.height), (2, 1));
        assert_eq!(p.image.rgb, [[0, 2, 3], [1, 2, 3]]);
        assert_eq!(p.image.mask, [0, 255]);
        assert_eq!(p.texture.name, "Label");
        assert_eq!(p.texture.mapping, PICTURE_WRAP);

        // A JPEG, too wide: scaled to fit, keeping its shape; no alpha means solid.
        let wide = dir.join("wide.jpg");
        image::RgbImage::new(4096, 64).save(&wide).unwrap();
        let p = load_picture(&wide).unwrap();
        assert_eq!((p.image.width, p.image.height), (2048, 32));
        assert!(p.image.mask.iter().all(|&a| a == 255));

        let junk = dir.join("junk.png");
        std::fs::write(&junk, b"not an image").unwrap();
        assert!(load_picture(&junk).is_err());
        assert!(load_picture(&dir.join("missing.png")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_scenes_are_grouped_by_folder_with_tutorials_last() {
        let root = std::env::temp_dir().join(format!("vybe-examples-{}", std::process::id()));
        for file in [
            "Sample Scenes With Animation/Bea/zebra.br3",
            "Sample Scenes With Animation/Bea/apple_tree.BR3",
            "Sample Scenes With Animation/Movies/Al/wave.br3",
            "Sample Scenes With Animation/Bea/notes.txt",
            "BryceTutorial/Lights/Completed/Light_Completed.br3",
            "Elsewhere/other.br3",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"").unwrap();
        }
        let found = example_scenes(&root);
        let shown: Vec<_> = found
            .iter()
            .map(|g| {
                let names: Vec<&str> = g.scenes.iter().map(|s| s.0.as_str()).collect();
                (g.title.as_str(), names)
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("Al", vec!["Wave"]),
                ("Bea", vec!["Apple tree", "Zebra"]),
                (TUTORIALS, vec!["Light Completed"]),
            ]
        );
        assert!(found[0].scenes[0].1.ends_with("Movies/Al/wave.br3"));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(example_scenes(&root).is_empty());
    }

    /// A tent-shaped ridge along `ridge(x, z) == 0`, peaking at 1.
    fn ridge_map(n: usize, ridge: impl Fn(f32, f32) -> f32) -> Vec<f32> {
        (0..n * n)
            .map(|i| (1.0 - 0.3 * ridge((i % n) as f32, (i / n) as f32).abs()).max(0.0))
            .collect()
    }

    #[test]
    fn every_cell_is_split_along_bryces_fixed_diagonal() {
        let n = 9;
        // However the terrain runs, the split stays the same (docs/formats/terrain.md).
        for map in [ridge_map(n, |x, z| x - z), ridge_map(n, |x, z| x + z - 8.0)] {
            let mesh = terrain_mesh(&map, n);
            for (cell, t) in mesh.indices.chunks(6).enumerate() {
                let (x, z) = (cell % (n - 1), cell / (n - 1));
                let a = (z * n + x) as u32;
                let b = a + n as u32;
                // Both triangles hold the (x+1, z) ─ (x, z+1) diagonal; neither reaches across.
                for tri in [&t[..3], &t[3..]] {
                    assert!(
                        tri.contains(&(a + 1)) && tri.contains(&b),
                        "cell ({x}, {z})"
                    );
                }
                assert!(!(t[..3].contains(&(b + 1)) || t[3..].contains(&a)));
            }
        }
    }

    #[test]
    fn shading_normals_are_central_differences_of_the_heights() {
        // On a plane every normal, edges included, is the plane's own normal.
        let n = 6;
        let plane: Vec<f32> = (0..n * n)
            .map(|i| 0.1 * (i % n) as f32 + 0.05 * (i / n) as f32)
            .collect();
        let mesh = terrain_mesh(&plane, n);
        let (p0, px, pz) = (mesh.positions[0], mesh.positions[1], mesh.positions[n]);
        let expected = (pz - p0).cross(px - p0).normalize();
        for (i, nrm) in mesh.normals.iter().enumerate() {
            assert!(
                (*nrm - expected).length() < 1e-5,
                "vertex {i}: {nrm} vs {expected}"
            );
        }
        // On a curved slope they are exact: central differences have no error on a parabola,
        // where averaging the triangles' normals would be off. Here y = u² + 0.6·v - 1 over
        // u, v ∈ [0, 1], so the slope is u across x and 0.3 across z.
        let n = 11;
        let bowl: Vec<f32> = (0..n * n)
            .map(|i| {
                let (u, v) = (
                    (i % n) as f32 / (n - 1) as f32,
                    (i / n) as f32 / (n - 1) as f32,
                );
                0.5 * u * u + 0.3 * v
            })
            .collect();
        let mesh = terrain_mesh(&bowl, n);
        for z in 1..n - 1 {
            for x in 1..n - 1 {
                let u = x as f32 / (n - 1) as f32;
                let expected = Vec3::new(-u, 1.0, -0.3).normalize();
                let nrm = mesh.normals[z * n + x];
                assert!(
                    (nrm - expected).length() < 1e-5,
                    "({x}, {z}): {nrm} vs {expected}"
                );
            }
        }
        // At sharp features they differ from the triangles' normals: beside a lone spike the
        // neighbours across z are flat, so the normal leans only along x, and by exactly the
        // central difference. (Triangles around that vertex are lopsided, being split one
        // way only, so their averaged normal would lean along z too.)
        let n = 9;
        let c = n / 2;
        let mut spike = vec![0.0; n * n];
        spike[c * n + c] = 1.0;
        let mesh = terrain_mesh(&spike, n);
        let (left, peak) = (mesh.positions[c * n + c - 1], mesh.positions[c * n + c]);
        let slope = (peak.y - (-1.0)) / (2.0 * (peak.x - left.x));
        let expected = Vec3::new(-slope, 1.0, 0.0).normalize();
        let nrm = mesh.normals[c * n + c - 1];
        assert!(
            (nrm - expected).length() < 1e-5,
            "beside the spike: {nrm} vs {expected}"
        );
    }

    #[test]
    fn terrain_triangles_all_face_up_and_cover_every_square() {
        // Rough terrain, so a winding mistake anywhere would show.
        let n = 17;
        let h: Vec<f32> = (0..n * n)
            .map(|i| ((i * 7919 % 101) as f32 / 101.0) * 0.2)
            .collect();
        let mesh = terrain_mesh(&h, n);
        assert_eq!(mesh.indices.len(), (n - 1) * (n - 1) * 6);
        for t in mesh.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|k| mesh.positions[t[k] as usize]);
            assert!((b - a).cross(c - a).y > 0.0, "triangle {t:?} faces down");
        }
    }

    #[test]
    fn clipped_corners_take_their_triangles_away() {
        // A 3 × 3 grid with one low corner: only the one triangle that has it goes (the fixed
        // diagonal leaves the cell's other triangle clear of it).
        let mut h = vec![0.5; 9];
        h[0] = 0.0;
        let mesh = terrain_mesh_where(&h, 3, |v| v > 0.1);
        assert_eq!(mesh.indices.len(), 7 * 3);
        assert!(!mesh.indices.contains(&0));
        // Nothing clipped: every triangle stays.
        assert_eq!(terrain_mesh_where(&h, 3, |_| true).indices.len(), 4 * 6);
        assert_eq!(terrain_mesh_where(&h, 3, |_| false).indices.len(), 0);
    }

    #[test]
    fn a_picture_of_the_grids_size_is_copied_unchanged() {
        let map: Vec<f32> = (0..16).map(|i| (i * 7 % 5) as f32 / 4.0).collect();
        assert_eq!(fit_to_grid(&map, 4, 4, 4), map);
    }

    #[test]
    fn a_larger_picture_is_averaged_over_blocks() {
        // 4 × 4 into 2 × 2: each grid point is the mean of one 2 × 2 block.
        #[rustfmt::skip]
        let map = [
            0.0, 0.2,   1.0, 1.0,
            0.4, 0.6,   1.0, 0.0,

            0.0, 0.0,   0.5, 0.5,
            0.0, 0.8,   0.5, 0.5,
        ];
        let g = fit_to_grid(&map, 4, 4, 2);
        for (got, want) in g.iter().zip([0.3, 0.75, 0.2, 0.5]) {
            assert!((got - want).abs() < 1e-6, "{g:?}");
        }
        // 256 × 256 into Bryce's 128 grid: still exact 2 × 2 means, and a non-square picture
        // still yields a square grid.
        let big: Vec<f32> = (0..256 * 256).map(|i| (i % 256) as f32 / 255.0).collect();
        let g = fit_to_grid(&big, 256, 256, TERRAIN_GRID);
        assert_eq!(g.len(), TERRAIN_GRID * TERRAIN_GRID);
        assert!((g[0] - 0.5 / 255.0).abs() < 1e-6);
        assert_eq!(
            fit_to_grid(&big[..319 * 200], 319, 200, 128).len(),
            128 * 128
        );
    }

    #[test]
    fn a_smaller_picture_is_interpolated_end_to_end() {
        let g = fit_to_grid(&[0.0, 1.0, 0.0, 1.0], 2, 2, 5);
        assert_eq!(g[..5], [0.0, 0.25, 0.5, 0.75, 1.0]);
    }

    #[test]
    fn short_or_empty_maps_do_not_panic() {
        assert_eq!(fit_to_grid(&[], 0, 0, 3), vec![0.0; 9]);
        assert_eq!(fit_to_grid(&[1.0], 4, 4, 2).len(), 4);
        let m = terrain_mesh(&[], 0);
        assert_eq!(m.positions.len(), 4);
    }

    #[test]
    fn smoothing_keeps_broad_shapes() {
        // Flat stays flat, and a straight slope stays straight away from the clamped edges.
        assert!(
            smooth_grid(&[0.4; 64], 8, 8, 16)
                .iter()
                .all(|v| (v - 0.4).abs() < 1e-6)
        );
        let ramp: Vec<f32> = (0..64).map(|i| (i % 8) as f32 / 7.0).collect();
        let g = smooth_grid(&ramp, 8, 8, 15);
        for z in 0..15 {
            for x in 4..11 {
                let want = x as f32 / 14.0;
                assert!(
                    (g[z * 15 + x] - want).abs() < 1e-5,
                    "({x}, {z}) {}",
                    g[z * 15 + x]
                );
            }
        }
    }

    #[test]
    fn smoothing_filters_pixel_to_pixel_ripple() {
        // Columns alternating 0, 1, 0, 1 is the finest ripple a picture can hold, the kind a
        // sharp crest leaves on a coarse grid. Smoothing keeps at most a third of it.
        let n = 16;
        let stripes: Vec<f32> = (0..n * n).map(|i| (i % 2) as f32).collect();
        // (The outermost columns see themselves twice through the clamped edge, so they keep a
        // little more; the check covers the rest.)
        let m = 2 * n;
        let g = smooth_grid(&stripes, n, n, m);
        let inner = (0..m * m)
            .filter(|i| (4..m - 4).contains(&(i % m)))
            .map(|i| g[i]);
        let (lo, hi) = inner.fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
        assert!(hi - lo <= 1.0 / 3.0 + 1e-5, "ripple {lo}..{hi}");
    }

    #[test]
    fn terrains_are_smoothed_by_default_at_twice_the_pictures_resolution() {
        assert_eq!(TERRAIN_SURFACE, TerrainSurface::Smooth);
        let map = vec![0.5; 100 * 60];
        let smooth = picture_terrain(&map, 100, 60, TerrainSurface::Smooth);
        assert_eq!(smooth.positions.len(), 200 * 200);
        let big = vec![0.5; 400 * 400];
        let capped = picture_terrain(&big, 400, 400, TerrainSurface::Smooth);
        assert_eq!(capped.positions.len(), SMOOTH_GRID_MAX * SMOOTH_GRID_MAX);
        // Bryce's own build is still there: the picture in a 128² grid.
        let bryce = picture_terrain(&big, 400, 400, TerrainSurface::Bryce);
        assert_eq!(bryce.positions.len(), TERRAIN_GRID * TERRAIN_GRID);
        // And nothing breaks on an empty picture.
        assert_eq!(
            picture_terrain(&[], 0, 0, TerrainSurface::Smooth)
                .positions
                .len(),
            4
        );
        assert!(smooth_grid(&[], 0, 0, 3).iter().all(|v| *v == 0.0));
    }

    #[test]
    fn terrains_are_placed_with_bryces_proportions() {
        let height_over_width = TERRAIN_SCALE.y / TERRAIN_SCALE.x;
        assert!((0.075..=0.126).contains(&height_over_width));
        assert_eq!(TERRAIN_SCALE.x, TERRAIN_SCALE.z, "terrains are square");
    }

    #[test]
    fn terrain_spans_unit_cube() {
        let h: Vec<f32> = (0..16).map(|i| i as f32 / 15.0).collect();
        let m = terrain_mesh(&h, 4);
        assert_eq!(m.positions.len(), 16);
        assert!((m.min - Vec3::new(-1.0, -1.0, -1.0)).length() < 1e-5);
        assert!((m.max - Vec3::ONE).length() < 1e-5);
    }

    #[test]
    fn every_cd_asset_imports() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted/cd");
        if !root.is_dir() {
            return eprintln!("skipped: no extracted CD");
        }
        let assets = scan(&root);
        // File names are shown tidied: "wheelbarl" as "Wheelbarl", "river 3 " as "River 3".
        assert!(assets.iter().any(|a| a.name == "Wheelbarl"));
        assert!(
            assets
                .iter()
                .all(|a| a.name == a.name.trim() && !a.name.is_empty())
        );
        let models = assets.iter().filter(|a| a.kind == AssetKind::Model).count();
        let terrains = assets
            .iter()
            .filter(|a| a.kind == AssetKind::Terrain)
            .count();
        assert!(
            models >= 42 && terrains >= 54,
            "{models} models, {terrains} terrains"
        );
        for a in &assets {
            let m = load(&a.path).unwrap_or_else(|e| panic!("{}: {}", a.path.display(), e.chain()));
            assert!(
                m.min.min_element() >= -1.0001 && m.max.max_element() <= 1.0001,
                "{}",
                a.name
            );
        }
    }
}
