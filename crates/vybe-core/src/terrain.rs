//! Editable terrains: a square grid of heights, the brushes and effects that shape it, and the
//! mesh it makes. The effects are vybe3d's own, after what Bryce's Terrain Editor offers; they
//! don't reproduce its arithmetic.

use std::path::Path;
use std::sync::Arc;

use glam::Vec3;
use vybe_formats::tiff;

use crate::error::{Context, Result};
use crate::import::{fit_to_grid, terrain_mesh_where};
use crate::mesh::Mesh;

/// The grid sizes the editor offers (Bryce's).
pub const SIZES: [usize; 7] = [16, 32, 64, 128, 256, 512, 1024];
/// The largest grid accepted from a mesh or a file.
pub const MAX_SIZE: usize = 4096;
const TOP: f32 = u16::MAX as f32;

/// A terrain's heights: `size` × `size` samples, row by row (x across, z down), 0 the lowest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terrain {
    pub size: usize,
    pub heights: Vec<u16>,
    /// Ground outside these heights isn't there.
    pub clip: [u16; 2],
    /// Mirrored below its base (Bryce's symmetrical lattice).
    pub lattice: bool,
}

/// A one-click change to the whole terrain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Fractal,
    Ridges,
    Mounds,
    Spikes,
    Erode,
    Raise,
    Lower,
    Smooth,
    Sharpen,
    Invert,
    Equalize,
    Terrace,
    Noise,
    SlopeNoise,
    SoftEdges,
    RoundEdges,
    SquareEdges,
}

impl Effect {
    pub fn name(self) -> &'static str {
        match self {
            Self::Fractal => "Fractal",
            Self::Ridges => "Ridges",
            Self::Mounds => "Mounds",
            Self::Spikes => "Spikes",
            Self::Erode => "Erode",
            Self::Raise => "Raise",
            Self::Lower => "Lower",
            Self::Smooth => "Smooth",
            Self::Sharpen => "Sharpen",
            Self::Invert => "Invert",
            Self::Equalize => "Equalize",
            Self::Terrace => "Terrace",
            Self::Noise => "Noise",
            Self::SlopeNoise => "Slope noise",
            Self::SoftEdges => "Soft edges",
            Self::RoundEdges => "Round edges",
            Self::SquareEdges => "Square edges",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Fractal => "Mix in rolling fractal hills",
            Self::Ridges => "Mix in sharp mountain ridges",
            Self::Mounds => "Add rounded lumps",
            Self::Spikes => "Add thin peaks",
            Self::Erode => "Let rain carve gullies",
            Self::Raise => "Lift everything",
            Self::Lower => "Sink everything",
            Self::Smooth => "Blur away detail",
            Self::Sharpen => "Exaggerate detail",
            Self::Invert => "Turn mountains into valleys",
            Self::Equalize => "Spread the heights evenly",
            Self::Terrace => "Cut into flat steps",
            Self::Noise => "Roughen the surface",
            Self::SlopeNoise => "Roughen only the slopes",
            Self::SoftEdges => "Ease the rim down to the ground",
            Self::RoundEdges => "Cut to a circle",
            Self::SquareEdges => "Level the rim",
        }
    }
}

/// How a brush changes what it passes over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushMode {
    /// Towards [`Brush::level`].
    Paint,
    Raise,
    Lower,
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    pub mode: BrushMode,
    /// As a fraction of the terrain's width, so it feels the same at any resolution.
    pub radius: f32,
    /// How much of the radius is at full strength, 0..1.
    pub hardness: f32,
    /// How much one dab does, 0..1.
    pub flow: f32,
    /// The height painted, 0..1.
    pub level: f32,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            mode: BrushMode::Raise,
            radius: 0.08,
            hardness: 0.3,
            flow: 0.25,
            level: 0.7,
        }
    }
}

/// How much a full-flow dab of Raise or Lower moves the ground.
const DAB_RISE: f32 = 0.1;

fn quantize(h: f32) -> u16 {
    // A NaN casts to 0.
    (h.clamp(0.0, 1.0) * TOP).round() as u16
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hash(seed: u64, x: i64, z: i64) -> f32 {
    let mut h = seed ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^= (z as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((h ^ (h >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

/// Smooth value noise, 0..1.
fn noise(seed: u64, x: f32, z: f32) -> f32 {
    let (ix, iz) = (x.floor() as i64, z.floor() as i64);
    let (tx, tz) = (smoothstep(x - x.floor()), smoothstep(z - z.floor()));
    let at = |dx, dz| hash(seed, ix + dx, iz + dz);
    let a = at(0, 0) + (at(1, 0) - at(0, 0)) * tx;
    let b = at(0, 1) + (at(1, 1) - at(0, 1)) * tx;
    a + (b - a) * tz
}

/// Octaves of noise, 0..1; `shape` bends each one.
fn fbm(seed: u64, x: f32, z: f32, octaves: u32, shape: impl Fn(f32) -> f32) -> f32 {
    let (mut sum, mut total, mut weight, mut scale) = (0.0, 0.0, 1.0, 1.0);
    for o in 0..octaves {
        sum += weight * shape(noise(seed.wrapping_add(o.into()), x * scale, z * scale));
        total += weight;
        weight *= 0.5;
        scale *= 2.03;
    }
    sum / total.max(f32::EPSILON)
}

impl Terrain {
    pub fn flat(size: usize) -> Self {
        let size = size.clamp(2, MAX_SIZE);
        Self {
            size,
            heights: vec![0; size * size],
            clip: [0, u16::MAX],
            lattice: false,
        }
    }

    /// A new hill country, the same for the same `seed`.
    pub fn random(size: usize, seed: u64) -> Self {
        let mut t = Self::flat(size);
        t.apply(Effect::Fractal, 1.0, seed);
        t.apply(Effect::SoftEdges, 1.0, seed);
        // Tall enough to read as hills, whatever the noise gave.
        const PEAK: f32 = 0.9;
        let top = t.heights.iter().copied().max().unwrap_or(0);
        if top > 0 {
            let levels: Vec<f32> = t.levels();
            let k = PEAK * TOP / f32::from(top);
            t.set_levels(&levels.iter().map(|h| h * k).collect::<Vec<_>>());
        }
        t
    }

    /// The terrain `mesh` was made from, if it's a terrain's mesh: a square grid over −1..1,
    /// possibly mirrored below (a lattice), possibly with triangles clipped away.
    pub fn from_mesh(mesh: &Mesh) -> Option<Self> {
        let (size, lattice) = Self::grid_of(mesh)?;
        let count = size * size;
        let fits = mesh.positions[..count].iter().enumerate().all(|(i, p)| {
            let at = |k: usize| k as f32 / (size - 1) as f32 * 2.0 - 1.0;
            (p.x - at(i % size)).abs() < 1e-3 && (p.z - at(i / size)).abs() < 1e-3
        });
        if !fits {
            return None;
        }
        let heights: Vec<u16> = mesh.positions[..count]
            .iter()
            .map(|p| quantize((p.y + 1.0) * 0.5))
            .collect();
        let mut used = vec![false; count];
        for &i in &mesh.indices {
            if let Some(u) = used.get_mut(i as usize) {
                *u = true;
            }
        }
        let clip = if used.iter().all(|&u| u) {
            [0, u16::MAX]
        } else {
            heights
                .iter()
                .zip(&used)
                .filter(|(_, u)| **u)
                .fold([u16::MAX, 0], |[lo, hi], (&h, _)| [lo.min(h), hi.max(h)])
        };
        Some(Self {
            size,
            heights,
            clip,
            lattice,
        })
    }

    /// Whether `mesh` looks like a terrain's: cheap enough to ask every frame.
    pub fn is_grid(mesh: &Mesh) -> bool {
        Self::grid_of(mesh).is_some()
    }

    fn grid_of(mesh: &Mesh) -> Option<(usize, bool)> {
        let n = mesh.positions.len();
        let square = |n: usize| {
            let side = n.isqrt();
            (side * side == n && (2..=MAX_SIZE).contains(&side)).then_some(side)
        };
        let (size, lattice) = match square(n) {
            Some(s) => (s, false),
            None => (square(n / 2).filter(|_| n.is_multiple_of(2))?, true),
        };
        let corner = |i: usize, x: f32, z: f32| {
            let p = mesh.positions[i];
            (p.x - x).abs() < 1e-3 && (p.z - z).abs() < 1e-3
        };
        (corner(0, -1.0, -1.0) && corner(size - 1, 1.0, -1.0) && corner(size * size - 1, 1.0, 1.0))
            .then_some((size, lattice))
    }

    pub fn levels(&self) -> Vec<f32> {
        self.heights.iter().map(|&h| f32::from(h) / TOP).collect()
    }

    fn set_levels(&mut self, levels: &[f32]) {
        self.heights = levels.iter().map(|&h| quantize(h)).collect();
    }

    pub fn resize(&mut self, size: usize) {
        let size = size.clamp(2, MAX_SIZE);
        let levels = fit_to_grid(&self.levels(), self.size, self.size, size);
        self.size = size;
        self.set_levels(&levels);
    }

    /// Takes a `w` × `h` picture (0..1, black low) as the heights, at this resolution.
    pub fn set_picture(&mut self, map: &[f32], w: usize, h: usize) {
        let levels = fit_to_grid(map, w, h, self.size);
        self.set_levels(&levels);
    }

    /// The mesh over [−1, 1]³.
    pub fn mesh(&self) -> Arc<Mesh> {
        let [lo, hi] = self.clip.map(|c| f32::from(c) / TOP);
        // Half a step of slack, so the bracket's own heights stay.
        let slack = 0.5 / TOP;
        let top = terrain_mesh_where(&self.levels(), self.size, |h| {
            h >= lo - slack && h <= hi + slack
        });
        if self.lattice { mirrored(&top) } else { top }
    }

    /// One dab of `brush` centred at `at` (0..1 across and down).
    pub fn paint(&mut self, brush: &Brush, at: [f32; 2]) {
        let n = self.size;
        let span = (n - 1) as f32;
        let (cx, cz) = (at[0] * span, at[1] * span);
        let radius = (brush.radius * span).max(0.5);
        if !(cx.is_finite() && cz.is_finite()) {
            return;
        }
        let range = |c: f32| {
            let lo = (c - radius).floor().max(0.0) as usize;
            let hi = (c + radius).ceil().min(span);
            lo..(hi + 1.0).max(0.0) as usize
        };
        let before = (brush.mode == BrushMode::Smooth).then(|| self.levels());
        let hard = brush.hardness.clamp(0.0, 0.99);
        for z in range(cz) {
            for x in range(cx) {
                let d = (x as f32 - cx).hypot(z as f32 - cz) / radius;
                if d > 1.0 {
                    continue;
                }
                let w = smoothstep((1.0 - d) / (1.0 - hard)) * brush.flow.clamp(0.0, 1.0);
                let i = z * n + x;
                let h = f32::from(self.heights[i]) / TOP;
                let new = match brush.mode {
                    BrushMode::Paint => h + (brush.level - h) * w,
                    BrushMode::Raise => h + DAB_RISE * w,
                    BrushMode::Lower => h - DAB_RISE * w,
                    BrushMode::Smooth => match &before {
                        Some(b) => h + (neighbourhood(b, n, x, z) - h) * w,
                        None => h,
                    },
                };
                self.heights[i] = quantize(new);
            }
        }
    }

    /// Applies `effect` at `strength` (0..1); `seed` varies the random ones.
    pub fn apply(&mut self, effect: Effect, strength: f32, seed: u64) {
        let s = strength.clamp(0.0, 1.0);
        let n = self.size;
        let span = (n - 1) as f32;
        let mut h = self.levels();
        // Position 0..1 across and down.
        let uv = |i: usize| ((i % n) as f32 / span, (i / n) as f32 / span);
        match effect {
            Effect::Fractal | Effect::Ridges => {
                let ridged = effect == Effect::Ridges;
                let flat = h.iter().all(|&v| v == h[0]);
                let mix = if flat { 1.0 } else { 0.5 * s };
                for (i, v) in h.iter_mut().enumerate() {
                    let (x, z) = uv(i);
                    let f = if ridged {
                        fbm(seed, x * 4.0, z * 4.0, 7, |v| 1.0 - (2.0 * v - 1.0).abs()).powi(3)
                    } else {
                        // Averaged octaves crowd the middle: stretch them out.
                        (fbm(seed, x * 4.0, z * 4.0, 7, |v| v) - 0.5) * 1.8 + 0.5
                    };
                    let target = if flat { f * s } else { f };
                    *v += (target - *v) * mix;
                }
            }
            Effect::Mounds | Effect::Spikes => {
                let spikes = effect == Effect::Spikes;
                let cells = if spikes { 24.0 } else { 8.0 };
                for (i, v) in h.iter_mut().enumerate() {
                    let (x, z) = uv(i);
                    let (x, z) = (x * cells, z * cells);
                    let (cx, cz) = (x.floor() as i64, z.floor() as i64);
                    let mut top = 0.0f32;
                    for dz in -1..=1 {
                        for dx in -1..=1 {
                            let (gx, gz) = (cx + dx, cz + dz);
                            let px = gx as f32 + hash(seed ^ 1, gx, gz);
                            let pz = gz as f32 + hash(seed ^ 2, gx, gz);
                            let size = hash(seed ^ 3, gx, gz);
                            let radius = if spikes { 0.5 } else { 0.4 + 0.5 * size };
                            let d = (x - px).hypot(z - pz) / radius;
                            if d < 1.0 {
                                let bump = if spikes {
                                    (1.0 - d).powi(3) * size
                                } else {
                                    (1.0 - d * d).sqrt() * size * 0.6
                                };
                                top = top.max(bump);
                            }
                        }
                    }
                    *v += top * s * 0.4;
                }
            }
            Effect::Erode => erode(&mut h, n, s, seed),
            Effect::Raise => h.iter_mut().for_each(|v| *v += 0.2 * s),
            Effect::Lower => h.iter_mut().for_each(|v| *v -= 0.2 * s),
            Effect::Smooth | Effect::Sharpen => {
                let sign = if effect == Effect::Smooth { 1.0 } else { -1.0 };
                // More passes on finer grids, so the effect has the same reach.
                for _ in 0..(n / 128).max(1) {
                    let b = h.clone();
                    for (i, v) in h.iter_mut().enumerate() {
                        *v += (neighbourhood(&b, n, i % n, i / n) - *v) * s * sign;
                        *v = v.clamp(0.0, 1.0);
                    }
                }
            }
            Effect::Invert => h.iter_mut().for_each(|v| *v += (1.0 - 2.0 * *v) * s),
            Effect::Equalize => {
                let mut sorted = h.clone();
                sorted.sort_by(f32::total_cmp);
                let last = (sorted.len() - 1).max(1) as f32;
                let (lo, hi) = (sorted[0], sorted[sorted.len() - 1]);
                if hi > lo {
                    for v in &mut h {
                        let rank = sorted.partition_point(|x| *x < *v) as f32 / last;
                        *v += (lo + rank * (hi - lo) - *v) * s;
                    }
                }
            }
            Effect::Terrace => {
                const STEPS: f32 = 8.0;
                for v in &mut h {
                    let t = *v * STEPS;
                    let step = (t.floor() + smoothstep((t.fract() - 0.7) / 0.3)) / STEPS;
                    *v += (step - *v) * s;
                }
            }
            Effect::Noise | Effect::SlopeNoise => {
                let b = h.clone();
                for (i, v) in h.iter_mut().enumerate() {
                    let (x, z) = uv(i);
                    let r = fbm(seed, x * 48.0, z * 48.0, 3, |v| v) - 0.5;
                    let amount = if effect == Effect::Noise {
                        1.0
                    } else {
                        // Height change across the whole terrain's width at this slope.
                        let (cx, cz) = (i % n, i / n);
                        let dx = b[cz * n + (cx + 1).min(n - 1)] - b[cz * n + cx.saturating_sub(1)];
                        let dz = b[(cz + 1).min(n - 1) * n + cx] - b[cz.saturating_sub(1) * n + cx];
                        (dx.hypot(dz) * span / 4.0).min(1.0)
                    };
                    *v += r * amount * 0.15 * s;
                }
            }
            Effect::SoftEdges => {
                for (i, v) in h.iter_mut().enumerate() {
                    let (x, z) = uv(i);
                    let rim = x.min(1.0 - x).min(z.min(1.0 - z));
                    *v *= 1.0 - s * (1.0 - smoothstep(rim / 0.25));
                }
            }
            Effect::RoundEdges => {
                for (i, v) in h.iter_mut().enumerate() {
                    let (x, z) = uv(i);
                    if (x - 0.5).hypot(z - 0.5) > 0.5 {
                        *v *= 1.0 - s;
                    }
                }
            }
            Effect::SquareEdges => {
                for (i, v) in h.iter_mut().enumerate() {
                    let (x, z) = (i % n, i / n);
                    if x == 0 || z == 0 || x == n - 1 || z == n - 1 {
                        *v *= 1.0 - s;
                    }
                }
            }
        }
        self.set_levels(&h);
    }
}

/// A picture file as heights: its brightness, 0..1, row by row, and its width and height.
pub fn read_picture(path: &Path) -> Result<(Vec<f32>, usize, usize)> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    // The CD's height maps are palette TIFFs, which the image crate doesn't read.
    if let Ok(img) = tiff::decode(&data) {
        let (w, h) = (img.width as usize, img.height as usize);
        return Ok((img.luminance(), w, h));
    }
    let img = image::load_from_memory(&data)
        .with_context(|| format!("decoding {}", path.display()))?
        .into_luma16();
    let (w, h) = (img.width() as usize, img.height() as usize);
    let map = img.into_raw().iter().map(|&v| f32::from(v) / TOP).collect();
    Ok((map, w, h))
}

/// The mean of a sample and its eight neighbours, edges repeated.
fn neighbourhood(h: &[f32], n: usize, x: usize, z: usize) -> f32 {
    let mut sum = 0.0;
    for dz in [z.saturating_sub(1), z, (z + 1).min(n - 1)] {
        for dx in [x.saturating_sub(1), x, (x + 1).min(n - 1)] {
            sum += h[dz * n + dx];
        }
    }
    sum / 9.0
}

/// Droplet erosion: each drop runs downhill, picking soil up while it speeds up and dropping
/// it where it slows.
fn erode(h: &mut [f32], n: usize, strength: f32, seed: u64) {
    const LIFE: usize = 48;
    const INERTIA: f32 = 0.1;
    const CAPACITY: f32 = 6.0;
    const PICK_UP: f32 = 0.3;
    const SETTLE: f32 = 0.3;
    const EVAPORATE: f32 = 0.03;
    // Heights in cells, so slopes mean the same at any resolution.
    let relief = (n - 1) as f32 * 0.2;
    let drops = ((n * n) as f32 * 0.6 * strength) as usize;
    let span = (n - 1) as f32;
    for drop in 0..drops {
        let mut x = hash(seed, drop as i64, 0) * span;
        let mut z = hash(seed, drop as i64, 1) * span;
        let (mut vx, mut vz, mut speed, mut water, mut soil) = (0.0f32, 0.0f32, 1.0f32, 1.0, 0.0);
        for _ in 0..LIFE {
            let (ix, iz) = ((x as usize).min(n - 2), (z as usize).min(n - 2));
            let (tx, tz) = (x - ix as f32, z - iz as f32);
            let i = iz * n + ix;
            let corners = [i, i + 1, i + n, i + n + 1];
            let weights = [
                (1.0 - tx) * (1.0 - tz),
                tx * (1.0 - tz),
                (1.0 - tx) * tz,
                tx * tz,
            ];
            let [a, b, c, d] = corners.map(|k| h[k] * relief);
            let here = a * weights[0] + b * weights[1] + c * weights[2] + d * weights[3];
            let gx = (b - a) * (1.0 - tz) + (d - c) * tz;
            let gz = (c - a) * (1.0 - tx) + (d - b) * tx;
            vx = vx * INERTIA - gx * (1.0 - INERTIA);
            vz = vz * INERTIA - gz * (1.0 - INERTIA);
            let len = vx.hypot(vz);
            if len < 1e-6 {
                break;
            }
            (vx, vz) = (vx / len, vz / len);
            (x, z) = (x + vx, z + vz);
            if !(0.0..span).contains(&x) || !(0.0..span).contains(&z) {
                break;
            }
            let (jx, jz) = ((x as usize).min(n - 2), (z as usize).min(n - 2));
            let (ux, uz) = (x - jx as f32, z - jz as f32);
            let j = jz * n + jx;
            let there = ((h[j] * (1.0 - ux) + h[j + 1] * ux) * (1.0 - uz)
                + (h[j + n] * (1.0 - ux) + h[j + n + 1] * ux) * uz)
                * relief;
            let fall = here - there;
            let carry = fall.max(0.01) * speed * water * CAPACITY;
            let change = if fall < 0.0 {
                // Uphill: fill the hollow behind.
                (-fall).min(soil)
            } else if soil > carry {
                (soil - carry) * SETTLE
            } else {
                -((carry - soil) * PICK_UP).min(fall)
            };
            soil -= change;
            for (k, w) in corners.into_iter().zip(weights) {
                h[k] = (h[k] + change * w / relief).clamp(0.0, 1.0);
            }
            speed = (speed * speed + fall.max(0.0)).sqrt().min(4.0);
            water *= 1.0 - EVAPORATE;
        }
    }
}

/// A lattice: the surface with its reflection through y = −1 (the mesh's base), facing down.
pub(crate) fn mirrored(top: &Mesh) -> Arc<Mesh> {
    let mut pos = top.positions.clone();
    let mut nrm = top.normals.clone();
    let mut col = top.colors.clone();
    let mut idx = top.indices.clone();
    let base = pos.len() as u32;
    pos.extend(
        top.positions
            .iter()
            .map(|p| Vec3::new(p.x, -2.0 - p.y, p.z)),
    );
    nrm.extend(top.normals.iter().map(|v| Vec3::new(v.x, -v.y, v.z)));
    col.extend(top.colors.iter().copied());
    idx.extend(
        top.indices
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[a, b, c]| [a + base, c + base, b + base]),
    );
    Mesh::new(pos, Some(nrm), Some(col), idx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Primitive;

    const ALL: [Effect; 17] = [
        Effect::Fractal,
        Effect::Ridges,
        Effect::Mounds,
        Effect::Spikes,
        Effect::Erode,
        Effect::Raise,
        Effect::Lower,
        Effect::Smooth,
        Effect::Sharpen,
        Effect::Invert,
        Effect::Equalize,
        Effect::Terrace,
        Effect::Noise,
        Effect::SlopeNoise,
        Effect::SoftEdges,
        Effect::RoundEdges,
        Effect::SquareEdges,
    ];

    fn mean(t: &Terrain) -> f32 {
        t.levels().iter().sum::<f32>() / t.heights.len() as f32
    }

    #[test]
    fn every_effect_changes_hills_repeatably_and_copes_with_tiny_grids() {
        // Lifted, so the edges have something to lower.
        let mut hills = Terrain::random(64, 3);
        hills.apply(Effect::Raise, 1.0, 0);
        for e in ALL {
            let mut a = hills.clone();
            a.apply(e, 0.8, 7);
            assert_ne!(a, hills, "{e:?} does nothing");
            let mut b = hills.clone();
            b.apply(e, 0.8, 7);
            assert_eq!(a, b, "{e:?} isn't repeatable");
            let mut none = hills.clone();
            none.apply(e, 0.0, 7);
            assert_eq!(none, hills, "{e:?} at no strength");
            for size in [2, 3] {
                Terrain::flat(size).apply(e, 1.0, 1);
            }
        }
    }

    #[test]
    fn effects_do_what_their_names_say() {
        let hills = Terrain::random(64, 3);
        let after = |e| {
            let mut t = hills.clone();
            t.apply(e, 1.0, 5);
            t
        };
        assert!(mean(&after(Effect::Raise)) > mean(&hills) + 0.15);
        assert!(mean(&after(Effect::Lower)) < mean(&hills));
        assert!((mean(&after(Effect::Invert)) + mean(&hills) - 1.0).abs() < 1e-3);
        let rough = |t: &Terrain| -> u64 {
            t.heights
                .windows(2)
                .map(|w| u64::from(w[0].abs_diff(w[1])))
                .sum()
        };
        assert!(rough(&after(Effect::Smooth)) < rough(&hills));
        assert!(rough(&after(Effect::Sharpen)) > rough(&hills));
        let rim = after(Effect::SquareEdges);
        assert!(rim.heights[..64].iter().all(|&h| h == 0));
        // Erosion moves soil about without making much of it.
        assert!((mean(&after(Effect::Erode)) - mean(&hills)).abs() < 0.05);
    }

    #[test]
    fn brushes_work_where_they_are_and_nowhere_else() {
        let brush = Brush {
            radius: 0.2,
            flow: 1.0,
            level: 0.5,
            mode: BrushMode::Paint,
            ..Brush::default()
        };
        let mut t = Terrain::flat(33);
        t.paint(&brush, [0.5, 0.5]);
        assert_eq!(t.heights[16 * 33 + 16], quantize(0.5));
        assert_eq!(t.heights[0], 0);
        let mut up = t.clone();
        up.paint(
            &Brush {
                mode: BrushMode::Raise,
                ..brush
            },
            [0.5, 0.5],
        );
        assert!(up.heights[16 * 33 + 16] > t.heights[16 * 33 + 16]);
        let mut soft = t.clone();
        soft.paint(
            &Brush {
                mode: BrushMode::Smooth,
                radius: 0.5,
                ..brush
            },
            [0.5, 0.5],
        );
        assert_ne!(soft, t);
        // Off the canvas, or nonsense: nothing, and no panic.
        for at in [[-3.0, 0.5], [0.5, 9.0], [f32::NAN, 0.5]] {
            let mut x = t.clone();
            x.paint(&brush, at);
            assert_eq!(x, t, "{at:?}");
        }
    }

    #[test]
    fn a_terrain_comes_back_from_its_mesh() {
        let mut t = Terrain::random(32, 9);
        assert_eq!(Terrain::from_mesh(&t.mesh()).as_ref(), Some(&t));
        t.lattice = true;
        assert!(Terrain::is_grid(&t.mesh()));
        assert_eq!(Terrain::from_mesh(&t.mesh()).as_ref(), Some(&t));
        t.lattice = false;
        t.clip = [quantize(0.2), quantize(0.6)];
        let clipped = t.mesh();
        assert!(clipped.triangle_count() < 31 * 31 * 2);
        let back = Terrain::from_mesh(&clipped).unwrap();
        assert_eq!(back.heights, t.heights);
        assert_eq!(back.mesh().indices, clipped.indices);
        for p in Primitive::ALL {
            assert!(Terrain::from_mesh(&p.mesh()).is_none(), "{p:?}");
        }
    }

    #[test]
    fn changing_resolution_and_loading_pictures_keep_the_shape() {
        let mut t = Terrain::random(64, 2);
        let before = mean(&t);
        t.resize(128);
        assert_eq!((t.size, t.heights.len()), (128, 128 * 128));
        assert!((mean(&t) - before).abs() < 0.01);
        t.set_picture(&[0.0, 1.0, 0.0, 1.0], 2, 2);
        assert_eq!((t.heights[0], t.heights[127]), (0, u16::MAX));
        t.resize(0);
        assert_eq!(t.size, 2);
    }

    #[test]
    fn pictures_become_heights_and_bad_files_are_errors() {
        let dir = std::env::temp_dir().join(format!("vybe-heights-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("h.png");
        image::GrayImage::from_raw(2, 1, vec![0, 255])
            .unwrap()
            .save(&good)
            .unwrap();
        assert_eq!(read_picture(&good).unwrap(), (vec![0.0, 1.0], 2, 1));
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not a picture").unwrap();
        assert!(read_picture(&bad).is_err());
        assert!(read_picture(&dir.join("missing.png")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
