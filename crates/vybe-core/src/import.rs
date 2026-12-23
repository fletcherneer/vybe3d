//! Turns files into meshes: OBJ (+MTL colours), DXF 3DFACE models, and greyscale TIFF terrain maps.
//! Also scans the extracted CD for importable assets.

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::{Context, Result, bail};
use glam::Vec3;
use vybe_formats::{dxf, tiff};

use crate::mesh::Mesh;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
            let name = p
                .file_stem()
                .map(|s| s.to_string_lossy().trim().to_owned())
                .unwrap_or_default();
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

const TERRAIN_RES: usize = 256;

/// How a terrain is sized when placed in the scene: 60 units across and 12 high.
pub const TERRAIN_SCALE: Vec3 = Vec3::new(60.0, 12.0, 60.0);

fn load_terrain(path: &Path) -> Result<Arc<Mesh>> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let img = tiff::decode(&data).with_context(|| format!("decoding {}", path.display()))?;
    let lum = img.luminance();
    Ok(terrain_mesh(&lum, img.width as usize, img.height as usize))
}

/// A heightfield over [-1, 1]² with heights 0..1 mapped to y = -1..1 (black = low).
pub fn terrain_mesh(h: &[f32], w: usize, ht: usize) -> Arc<Mesh> {
    let n = w.max(ht).clamp(2, TERRAIN_RES);
    let sample = |x: usize, z: usize| {
        let (fx, fz) = (
            x as f32 / (n - 1) as f32 * (w - 1) as f32,
            z as f32 / (n - 1) as f32 * (ht - 1) as f32,
        );
        let (x0, z0) = (fx as usize, fz as usize);
        let (x1, z1) = ((x0 + 1).min(w - 1), (z0 + 1).min(ht - 1));
        let (tx, tz) = (fx - x0 as f32, fz - z0 as f32);
        let g = |x: usize, z: usize| h[z * w + x];
        let a = g(x0, z0) + (g(x1, z0) - g(x0, z0)) * tx;
        let b = g(x0, z1) + (g(x1, z1) - g(x0, z1)) * tx;
        a + (b - a) * tz
    };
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
    let mut idx = Vec::with_capacity((n - 1) * (n - 1) * 6);
    for z in 0..n - 1 {
        for x in 0..n - 1 {
            let a = (z * n + x) as u32;
            let b = a + n as u32;
            idx.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    Mesh::new(pos, None, Some(col), idx)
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
mod tests {
    use super::*;

    #[test]
    fn terrain_spans_unit_cube() {
        let h: Vec<f32> = (0..16).map(|i| i as f32 / 15.0).collect();
        let m = terrain_mesh(&h, 4, 4);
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
