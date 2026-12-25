//! The noise kernels and octave modes of the Deep Texture Editor.
//!
//! Every kernel maps a point (and a dimension count: 0 = 1D, 1 = 2D, 2 = 3D) to a value that
//! is nominally 0..1. The octave modes run a kernel several times at changing scales.

use vybe_formats::pe::TextureTables;

/// The data tables the kernels need: a lattice permutation and the Waves kernel's centres.
#[derive(Debug, Clone, PartialEq)]
pub struct Tables {
    perm: [i32; 256],
    centres: [[f64; 6]; 3],
}

impl Tables {
    /// Bryce's own tables, read from the user's `Bryce 3D.exe`.
    pub fn from_bryce(t: &TextureTables) -> Self {
        Self {
            perm: t.permutation.map(i32::from),
            centres: t.wave_centres,
        }
    }

    /// Tables from vybe3d's own seed, for users without the CD: the same kind of pattern,
    /// not Bryce's exact one.
    pub fn fallback() -> Self {
        let mut perm: [i32; 256] = std::array::from_fn(|i| i as i32);
        let mut s = 0x2545_f491u32;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s
        };
        for i in (1..256).rev() {
            perm.swap(i, (next() % (i as u32 + 1)) as usize);
        }
        let centres = std::array::from_fn(|_| {
            std::array::from_fn(|_| f64::from(next() % 2000) / 100.0 - 10.0)
        });
        Self { perm, centres }
    }

    #[inline]
    fn p(&self, k: i32) -> i32 {
        self.perm[(k & 0xff) as usize]
    }
}

/// `floor` as Bryce computes it: truncate, then step down for negative inputs.
#[inline]
fn lattice_floor(x: f64) -> i32 {
    x as i32 - i32::from(x < 0.0)
}

/// The smooth blend `3f² − 2f³`.
#[inline]
pub fn smooth(f: f64) -> f64 {
    (3.0 - 2.0 * f) * f * f
}

#[inline]
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Lattice value noise (RND Continuous with `smooth`, RND Linear without), 0..1.
fn lattice(t: &Tables, p: [f64; 3], dims: u8, blend: fn(f64) -> f64) -> f64 {
    let i = lattice_floor(p[0]);
    let sx = blend(p[0] - f64::from(i));
    let a = t.p(i).wrapping_add(i >> 8);
    let b = t.p(i.wrapping_add(1)).wrapping_add(i.wrapping_add(1) >> 8);
    let v = |k: i32| f64::from(t.p(k));
    let n = match dims {
        0 => lerp(v(a), v(b), sx),
        1 => {
            let j = lattice_floor(p[1]);
            let sy = blend(p[1] - f64::from(j));
            let (a, b) = (a.wrapping_add(j), b.wrapping_add(j));
            lerp(lerp(v(a), v(b), sx), lerp(v(a + 1), v(b + 1), sx), sy)
        }
        _ => {
            let j = lattice_floor(p[1]);
            let k = lattice_floor(p[2]);
            let sy = blend(p[1] - f64::from(j));
            let sz = blend(p[2] - f64::from(k));
            let j1 = j.wrapping_add(1);
            let corner = |h: i32, jj: i32| t.p(h.wrapping_add(jj)) + (jj >> 8) + k;
            let (c00, c01) = (corner(a, j), corner(a, j1));
            let (c10, c11) = (corner(b, j), corner(b, j1));
            let layer = |dz: i32| {
                lerp(
                    lerp(v(c00 + dz), v(c10 + dz), sx),
                    lerp(v(c01 + dz), v(c11 + dz), sx),
                    sy,
                )
            };
            lerp(layer(0), layer(1), sz)
        }
    };
    n / 255.0
}

fn linear(f: f64) -> f64 {
    f
}

fn rnd_continuous(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    lattice(t, p, dims, smooth)
}

fn rnd_linear(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    lattice(t, p, dims, linear)
}

/// Spots: one spot per lattice cell of `SPOT_CELL` units, at a hashed position in the cell's
/// middle half, fading as `exp(−SPOT_FALLOFF / (cell/2) · distance)` (@5ad280). Only the
/// spot in the point's own cell counts.
fn spot_cell(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let s = SPOT_CELL;
    let (half, quarter) = (s / 2, s / 4);
    let cell = |x: f64| lattice_floor(x / f64::from(s));
    let local = |x: f64, i: i32| x - f64::from(i.wrapping_mul(s));
    let centre = |h: i32| f64::from(h % half + quarter);
    let i = cell(p[0]);
    let a = t.p(i).wrapping_add(i >> 8);
    let dx = |h: i32| local(p[0], i) - centre(h);
    let d2 = match dims {
        0 => dx(t.p(a)).powi(2),
        1 => {
            let j = cell(p[1]);
            let h = t.p(a.wrapping_add(j));
            let dy = local(p[1], j) - centre(t.p(h + 1));
            dx(h).powi(2) + dy * dy
        }
        2 => {
            let j = cell(p[1]);
            let k = cell(p[2]);
            let c = t.p(t.p(a.wrapping_add(j)) + (j >> 8) + k);
            let hy = t.p(k.wrapping_add(1).wrapping_add(c));
            let dy = local(p[1], j) - centre(hy);
            let dz = local(p[2], k) - centre(t.p(hy + 1));
            dx(c).powi(2) + dy * dy + dz * dz
        }
        _ => return 0.0,
    };
    (-SPOT_FALLOFF / f64::from(half) * d2.sqrt()).exp()
}

/// Spots' lattice cell size, in kernel units.
const SPOT_CELL: i32 = 20;
/// How quickly a spot fades with distance from its centre (relative to half a cell).
const SPOT_FALLOFF: f64 = 9.5;
/// Spots' input scale, and the offset of its second grid of spots.
const SPOT_SCALE: f64 = 2.5;
const SPOT_OFFSET: [f64; 3] = [-210.31, 210.35, -210.37];

/// Spots (@5ad880): two offset grids of spots, added and clipped to 1.
fn spots(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let q = p.map(|v| v * SPOT_SCALE);
    let r = std::array::from_fn(|i| q[i] - SPOT_OFFSET[i]);
    (spot_cell(t, q, dims) + spot_cell(t, r, dims)).min(1.0)
}

/// Sine: `(1 − sin)/2` per axis, multiplied over the dimensions.
fn sine(_: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let s = |x: f64| (1.0 - x.sin()) * 0.5;
    match dims {
        0 => s(p[0]),
        1 => s(p[0]) * s(p[1]),
        _ => s(p[0]) * s(p[1]) * s(p[2]),
    }
}

/// Linear Sine: a triangle wave of period 2π (0 → 1 → 0) per axis, multiplied.
fn linear_sine(_: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let tri = |x: f64| {
        let r = x.rem_euclid(std::f64::consts::TAU);
        let f = r / std::f64::consts::PI;
        if r > std::f64::consts::PI { 2.0 - f } else { f }
    };
    match dims {
        0 => tri(p[0]),
        1 => tri(p[0]) * tri(p[1]),
        _ => tri(p[0]) * tri(p[1]) * tri(p[2]),
    }
}

/// The three rotated, shrinking axes Fractal and Turbulence sample RND Continuous on.
fn axis1(p: [f64; 3]) -> [f64; 3] {
    [
        0.5 * p[0] + 0.866025 * p[1],
        0.5 * p[1] - 0.866025 * p[0],
        p[2],
    ]
}
fn axis2(p: [f64; 3]) -> [f64; 3] {
    [
        -0.25 * p[0] + 0.433 * p[1],
        -0.25 * p[1] - 0.433 * p[0],
        0.5 * p[2],
    ]
}
fn axis3(p: [f64; 3]) -> [f64; 3] {
    let k = 0.17675;
    [-k * p[0] - k * p[1], k * p[0] - k * p[1], 0.25 * p[2]]
}

/// Fractal: four octaves of RND Continuous with weights 1, 2, 4, 8 (/15).
fn fractal(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let n = |q| rnd_continuous(t, q, dims);
    n([2.0 * p[0], 2.0 * p[1], 2.0 * p[2]]) / 15.0
        + n(axis1(p)) * 2.0 / 15.0
        + n(axis2(p)) * 4.0 / 15.0
        + n(axis3(p)) * 8.0 / 15.0
}

/// Moves (x, y) by 2D lattice noise: first x, then y from the moved x (@0x5acc00).
fn warp(t: &Tables, x: &mut f64, y: &mut f64, scale: f64, amplitude: f64) {
    let amp = amplitude / 512.0;
    let n = |u: f64, v: f64| lattice(t, [u * scale, v * scale, 0.0], 1, smooth) * 255.0;
    *x += n(*x, *y) * amp;
    *y += n(*y + 125.37, *x + 205.55) * amp;
}

/// Turbulence: two domain-warped octaves of RND Continuous (1/3 and 2/3).
fn turbulence(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let mut a = axis1(p);
    let [ax, ay, _] = &mut a;
    warp(t, ax, ay, 1.2, 2.0);
    let mut b = axis3(p);
    let [bx, by, _] = &mut b;
    warp(t, by, bx, 1.2, 3.0);
    rnd_continuous(t, a, dims) / 3.0 + rnd_continuous(t, b, dims) * 2.0 / 3.0
}

/// Waves: six radial sine waves around the table's centres, clamped to ≤ 1.
fn waves(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let (mut v, mut freq, mut weight) = (0.0, 0.7, 0.2);
    for k in 0..6 {
        let d = [
            p[0] - t.centres[0][k],
            p[1] - t.centres[1][k],
            p[2] - t.centres[2][k],
        ];
        let dist = match dims {
            0 => d[0].abs(),
            1 => (d[0] * d[0] + d[1] * d[1]).sqrt(),
            _ => (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt(),
        };
        v += ((dist * freq).sin() + 1.0) * weight;
        freq /= 0.7;
        weight *= 0.7;
    }
    v.min(1.0)
}

/// A noise kernel.
pub type Kernel = fn(&Tables, [f64; 3], u8) -> f64;

/// The kernel for a noise index, or `None` for "Nothing". Kernels not decoded yet use
/// RND Continuous; [`is_exact`] says which are Bryce's own.
pub fn kernel(index: u8) -> Option<Kernel> {
    Some(match index {
        0 => return None,
        1 => sine,
        2 => square,
        5 => rnd_linear,
        9 => fractal,
        10 => turbulence,
        11 => spots,
        17 => waves,
        19 => linear_sine,
        24 => blocks,
        _ => rnd_continuous,
    })
}

/// True when `kernel(index)` reproduces Bryce's kernel (rather than standing in for it).
pub fn is_exact(index: u8) -> bool {
    matches!(index, 0 | 1 | 2 | 5 | 6 | 9 | 10 | 11 | 17 | 19 | 24 | 26)
}

/// A checker (@0x5aa910): each axis is a square wave of period about 2π, and the value is 1
/// where an even number of the axes dims uses are high (in 1D, where x is).
fn square(_: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let high = |x: f64| {
        let i = (x * SQUARE_STEPS_PER_UNIT) as i64;
        let phase = if i >= 0 {
            i % SQUARE_PERIOD
        } else {
            SQUARE_PERIOD - 1 + i % SQUARE_PERIOD
        };
        u8::from(phase < SQUARE_HALF)
    };
    match dims {
        0 => f64::from(high(p[0])),
        1 => f64::from(1 - (high(p[0]) + high(p[1])) % 2),
        _ => f64::from(1 - (high(p[0]) + high(p[1]) + high(p[2])) % 2),
    }
}

/// The square wave is measured in whole steps: this many to a unit, and to a period.
const SQUARE_STEPS_PER_UNIT: f64 = 512.0;
const SQUARE_PERIOD: i64 = 3217;
const SQUARE_HALF: i64 = 1608;

/// City blocks (@0x5adee0): unit cells, some split in two along each axis, twice over. The
/// value rises from 0 at a cell's edge to 1 in its middle.
fn blocks(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let mut q = [0.5 + p[0] * 0.25, 0.5 + p[1] * 0.25, 0.875 + p[2] * 0.25];
    let axes = usize::from(dims.min(2)) + 1;
    let mut depth = 1;
    loop {
        let cell: [i32; 3] = std::array::from_fn(|i| lattice_floor(q[i]));
        let row = t.p(cell[0]).wrapping_add(cell[0] >> 8);
        let mut hash = t.p(row);
        if axes > 1 {
            hash = t.p(row.wrapping_add(cell[1]));
            if axes > 2 {
                let layer = hash.wrapping_add(cell[1] >> 8);
                hash = t.p(layer.wrapping_add(cell[2]));
            }
        }
        if hash > BLOCK_SPLITS_ABOVE && depth < BLOCK_DEPTH {
            q = q.map(|v| v * 2.0);
            depth += 1;
            continue;
        }
        let edge = |i: usize| {
            let f = q[i] - f64::from(cell[i]);
            if f > 0.5 { 1.0 - f } else { f }
        };
        return (0..axes).map(edge).fold(0.5, f64::min) * 2.0;
    }
}

/// A block whose hash is above this splits, down to `BLOCK_DEPTH` levels.
const BLOCK_SPLITS_ABOVE: i32 = 128;
const BLOCK_DEPTH: u32 = 3;

/// The value every mode returns when there is no kernel.
const NO_KERNEL: f64 = 0.5;

/// Runs `k` at `p` with octave `mode` and `detail` extra octaves (@0x5b05c0's wrappers).
pub fn octaves(t: &Tables, k: Option<Kernel>, p: [f64; 3], dims: u8, mode: u8, detail: u8) -> f64 {
    let Some(k) = k else { return NO_KERNEL };
    let n = |q: [f64; 3]| k(t, q, dims);
    let d = u32::from(detail);
    let first = n(p);
    if d == 0 {
        return first;
    }
    let half = |q: [f64; 3]| q.map(|v| v * 0.5);
    // The fixed affine step several modes take between octaves.
    let step = |q: [f64; 3], f: f64| {
        [
            (425.0 + 0.984 * q[0] - 0.173 * q[1]) * f,
            (0.173 * q[0] + 0.984 * q[1] + 733.0) * f,
            (q[2] + 523.0) * f,
        ]
    };
    let mean = |growth: f64, next: &dyn Fn([f64; 3]) -> [f64; 3]| {
        let (mut q, mut w, mut sum, mut total) = (p, 1.0, first, 1.0);
        for _ in 0..d {
            q = next(q);
            w *= growth;
            sum += n(q) * w;
            total += w;
        }
        sum / total
    };
    match mode {
        1 => mean(1.8, &half),
        2 => mean(1.5, &half),
        3 => {
            let (mut q, mut w, mut best) = (p, 1.0, first);
            for _ in 0..d {
                q = [
                    425.0 + 0.656 * q[0] - 0.115_333_333_33 * q[1],
                    0.656 * q[1] + 0.115_333_333_33 * q[0] + 733.0,
                    523.0 + 0.6666 * q[2],
                ];
                w *= 1.5;
                best = f64::max(best, n(q) * w);
            }
            best / w
        }
        4 => {
            let s = 0.5f64.powi(d.saturating_sub(1).max(1) as i32);
            let mut q = p.map(|v| v * s);
            let mut term = n(q);
            let (mut sum, mut total, mut w) = (term, 1.0, 1.0);
            for _ in 0..d {
                let (x, y) = (q[0] * 0.9396 - q[1] * 0.342, q[1] * 0.9396 + q[0] * 0.342);
                q = [2.0 * x, 2.0 * y, 2.0 * q[2]];
                w *= 0.65;
                term = (term + 0.1) * n(q) * w;
                sum += term;
                total += w;
            }
            sum / total
        }
        5 => mean(1.8, &|q| step(q, 0.65)),
        6 => {
            let (mut q, mut low) = (p, first);
            for _ in 0..d {
                q = step(q, 0.75);
                low = low.min(n(q));
            }
            low
        }
        7 => {
            let (mut q, mut prod) = (p, first);
            for _ in 0..d {
                q = step(q, 0.6);
                prod *= n(q);
            }
            prod
        }
        8 => {
            let gain = f64::from(d + 8);
            let diff = |a: [f64; 3], b: [f64; 3]| ((n(a) - n(b)) * gain).abs().min(1.0);
            let mut b = p.map(|v| v + 0.15);
            let mut a = p;
            let (mut sum, mut total, mut w) = (diff(a, b), 1.0, 1.0);
            for _ in 0..d {
                a = half(a);
                b = half(b);
                w *= 1.8;
                sum += diff(a, b) * w;
                total += w;
            }
            sum / total
        }
        9 => {
            let turn1 = |q: [f64; 3]| [-q[2], q[1], q[0]];
            let turn2 = |q: [f64; 3]| {
                if dims == 0 {
                    [-q[1], q[0], q[2]]
                } else {
                    [q[0], q[2], q[1]]
                }
            };
            let mut m = first.max(n(turn1(p)));
            if d == 1 {
                return m;
            }
            m = m.max(n(turn2(p)));
            if d == 2 {
                return m;
            }
            let h = half(p);
            let mut m2 = n(h);
            if d >= 4 {
                m2 = m2.max(n(turn1(h)));
            }
            if d >= 5 {
                m2 = m2.max(n(turn2(h)));
            }
            (m + m2) * 0.5
        }
        // 0 is Standard; 10–12 aren't decoded yet and use it too.
        _ => mean(2.0, &half),
    }
}

/// True when `octaves` reproduces Bryce's mode (rather than standing in for it).
pub fn mode_is_exact(mode: u8) -> bool {
    mode <= 9
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables() -> Tables {
        Tables::fallback()
    }

    #[test]
    fn fallback_permutation_is_a_permutation() {
        let t = tables();
        let mut seen = [false; 256];
        for &v in &t.perm {
            seen[v as usize] = true;
        }
        assert!(seen.iter().all(|&s| s));
    }

    #[test]
    fn square_is_a_checker() {
        let t = tables();
        let pi = std::f64::consts::PI;
        let at = |x: f64, y: f64| square(&t, [x, y, 0.0], 1);
        // Neighbouring cells differ, and it repeats every two cells each way, either side of 0.
        for (x, y) in [(1.0, 1.0), (-1.0, 1.0), (-4.0, -7.5)] {
            assert_eq!(at(x, y) + at(x + pi, y), 1.0, "{x} {y}");
            assert_eq!(at(x, y) + at(x, y + pi), 1.0, "{x} {y}");
            assert_eq!(at(x, y), at(x + 2.0 * pi + 0.01, y), "{x} {y}");
        }
        assert_eq!(square(&t, [1.0, 99.0, 99.0], 0), 1.0);
        assert_eq!(square(&t, [4.0, 99.0, 99.0], 0), 0.0);
        assert!([0.0, 1.0].contains(&square(&t, [f64::NAN, 1e300, -1e300], 2)));
    }

    #[test]
    fn city_blocks_are_dark_at_their_edges() {
        let t = tables();
        // A cell edge in x (0.5 + x/4 whole) is 0 whatever the split.
        assert_eq!(blocks(&t, [2.0, 0.3, 0.7], 2), 0.0);
        for dims in 0..3 {
            for i in 0..200 {
                let x = f64::from(i) * 0.137 - 9.0;
                let v = blocks(&t, [x, x * 0.71, -x * 1.3], dims);
                assert!((0.0..=1.0).contains(&v), "{v}");
            }
        }
        // One axis ignores the others.
        assert_eq!(
            blocks(&t, [1.1, 0.0, 0.0], 0),
            blocks(&t, [1.1, 5.0, 9.0], 0)
        );
    }

    #[test]
    fn lattice_noise_hits_the_table_at_integers() {
        let t = tables();
        for i in [-300, -1, 0, 1, 7, 255, 256, 1000] {
            let want = f64::from(t.p(t.p(i) + (i >> 8))) / 255.0;
            let got = rnd_continuous(&t, [f64::from(i), 0.0, 0.0], 0);
            assert!((got - want).abs() < 1e-12, "{i}: {got} vs {want}");
        }
    }

    #[test]
    fn lattice_noise_is_continuous_and_in_range() {
        let t = tables();
        for dims in 0..3 {
            for k in [rnd_continuous as Kernel, rnd_linear] {
                let mut prev = k(&t, [-5.0, -3.0, -2.0], dims);
                for s in 1..4000 {
                    let x = -5.0 + f64::from(s) * 0.0025;
                    let v = k(&t, [x, x * 0.6, x * 0.4], dims);
                    assert!((0.0..=1.0).contains(&v));
                    assert!((v - prev).abs() < 0.05, "jump at {x} (dims {dims})");
                    prev = v;
                }
            }
        }
    }

    #[test]
    fn every_kernel_stays_in_range() {
        let t = tables();
        for index in 0..=26 {
            let Some(k) = kernel(index) else { continue };
            for dims in 0..3 {
                for s in 0..500 {
                    let f = f64::from(s);
                    let p = [f * 0.37 - 90.0, f * 0.11 + 3.0, -f * 0.23];
                    let v = k(&t, p, dims);
                    assert!(
                        (-1e-9..=1.0 + 1e-9).contains(&v),
                        "kernel {index} dims {dims} at {p:?}: {v}"
                    );
                }
            }
        }
    }

    #[test]
    fn spots_peak_at_their_hashed_centres() {
        let t = tables();
        let centre = |h: i32| f64::from(h % 10 + 5);
        // 1D, cell 0: the spot sits at P(P(0)) % 10 + 5.
        let c = centre(t.p(t.p(0)));
        assert!((spot_cell(&t, [c, 0.0, 0.0], 0) - 1.0).abs() < 1e-12);
        assert!((spot_cell(&t, [c + 1.0, 0.0, 0.0], 0) - (-0.95f64).exp()).abs() < 1e-12);
        // 2D, cell (1, -1): centres from P(P(1) + 0 − 1) and the entry after it.
        let h = t.p(t.p(1) - 1);
        let (cx, cy) = (20.0 + centre(h), -20.0 + centre(t.p(h + 1)));
        assert!((spot_cell(&t, [cx, cy, 0.0], 1) - 1.0).abs() < 1e-12);
        assert!((spot_cell(&t, [cx + 3.0, cy + 4.0, 0.0], 1) - (-4.75f64).exp()).abs() < 1e-12);
        // 3D, cell (0, 0, 0).
        let c3 = t.p(t.p(t.p(0)));
        let hy = t.p(1 + c3);
        let p = [centre(c3), centre(hy), centre(t.p(hy + 1))];
        assert!((spot_cell(&t, p, 2) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn spots_are_mostly_dark_with_bright_dots() {
        let t = tables();
        let (mut dark, mut bright, n) = (0, 0, 20_000);
        for s in 0..n {
            let f = f64::from(s);
            let v = spots(&t, [f * 0.0137, (f * 0.0071).sin() * 40.0, 0.0], 1);
            if v < 0.05 {
                dark += 1;
            } else if v > 0.5 {
                bright += 1;
            }
        }
        assert!(
            dark > n / 2,
            "spots leave most of the surface dark ({dark})"
        );
        assert!(bright > 0, "but some points are on a spot");
    }

    #[test]
    fn simple_kernels_follow_their_formulas() {
        let t = tables();
        let half_pi = std::f64::consts::FRAC_PI_2;
        assert!((sine(&t, [half_pi, 0.0, 0.0], 0)).abs() < 1e-12);
        assert!((sine(&t, [-half_pi, -half_pi, 0.0], 1) - 1.0).abs() < 1e-12);
        assert!((linear_sine(&t, [std::f64::consts::PI, 0.0, 0.0], 0) - 1.0).abs() < 1e-12);
        assert!((linear_sine(&t, [std::f64::consts::TAU * 3.0, 0.0, 0.0], 0)).abs() < 1e-9);
        assert!(linear_sine(&t, [-1.0, 0.0, 0.0], 0) > 0.0);
    }

    #[test]
    fn modes_without_detail_are_the_kernel() {
        let t = tables();
        let k = kernel(6);
        let p = [1.3, -2.2, 0.7];
        for mode in 0..=12 {
            assert_eq!(octaves(&t, k, p, 2, mode, 0), rnd_continuous(&t, p, 2));
            assert_eq!(octaves(&t, None, p, 2, mode, 3), NO_KERNEL);
        }
    }

    #[test]
    fn standard_mode_is_a_weighted_mean_of_halving_octaves() {
        let t = tables();
        let p = [3.3, 1.1, -0.4];
        let n = |q: [f64; 3]| rnd_continuous(&t, q, 2);
        let want = (n(p) + 2.0 * n(p.map(|v| v * 0.5)) + 4.0 * n(p.map(|v| v * 0.25))) / 7.0;
        assert!((octaves(&t, kernel(6), p, 2, 0, 2) - want).abs() < 1e-12);
        // Minimum never exceeds the first octave, Maximum's result is bounded by 1.
        for s in 0..200 {
            let q = [f64::from(s) * 0.31, 2.0, 1.0];
            assert!(octaves(&t, kernel(6), q, 2, 6, 4) <= n(q));
            assert!((0.0..=1.0).contains(&octaves(&t, kernel(6), q, 2, 3, 4)));
        }
    }

    #[test]
    fn bryce_tables_are_used_as_given() {
        let tt = TextureTables {
            permutation: std::array::from_fn(|i| 255 - i as u8),
            wave_centres: [[1.0; 6], [2.0; 6], [3.0; 6]],
        };
        let t = Tables::from_bryce(&tt);
        assert_eq!(t.p(0), 255);
        assert_eq!(t.p(256 + 3), 252);
        // At a centre every wave starts at sin(0) = 0, so the sum is Σ 0.2·0.7^k.
        let at_centre = waves(&t, [1.0, 2.0, 3.0], 2);
        let want: f64 = (0..6).map(|k| 0.2 * 0.7f64.powi(k)).sum();
        assert!((at_centre - want).abs() < 1e-12);
    }
}
