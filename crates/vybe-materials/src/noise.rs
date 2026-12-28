//! The noise kernels and octave modes of the Deep Texture Editor.
//!
//! Every kernel maps a point (and a dimension count: 0 = 1D, 1 = 2D, 2 = 3D) to a value that
//! is nominally 0..1. The octave modes run a kernel several times at changing scales.

use std::f64::consts::{PI, TAU};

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

/// The sine of 60°, as Bryce's kernels write it.
const SIN_60: f64 = 0.866025;
/// How far a unit of jitter noise (0..255) moves RND Saw's wave: 8 / 255.
const SAW_JITTER: f64 = 8.0 / 255.0;
/// Where Leopard's layers of dots are read, relative to the point.
const LEOPARD_SHIFTS: [[f64; 3]; 4] = [
    [0.0, 0.0, 0.0],
    [9.0, 120.0, 332.0],
    [822.5, 821.5, 441.0],
    [321.5, 555.5, 842.5],
];

/// The table's two-step hash of a whole number, 0..255.
fn hash(t: &Tables, i: i32) -> i32 {
    t.p(t.p(i).wrapping_add(i >> 8))
}

/// Smooth one-dimensional value noise, 0..255, as several kernels inline it: unlike the
/// lattice kernels it truncates towards zero rather than flooring.
fn line(t: &Tables, x: f64) -> f64 {
    let i = x as i32;
    let f = x - f64::from(i);
    let (a, b) = (hash(t, i), hash(t, i.wrapping_add(1)));
    lerp(f64::from(a), f64::from(b), smooth(f))
}

/// `x` wrapped into one turn as Bryce does it: negative values count down from a whole turn.
fn turn(x: f64) -> f64 {
    let part = |v: f64| v - (v / TAU).trunc() * TAU;
    if x > 0.0 { part(x) } else { TAU - part(-x) }
}

/// The point's projections on three axes 60° apart in the x, y plane.
fn three_ways(x: f64, y: f64) -> [f64; 3] {
    [x, x * 0.5 + y * SIN_60, x * 0.5 - y * SIN_60]
}

/// Triangles (@0x5aabd0): square waves along three axes 60° apart, on where an odd number of
/// them are high; in 1D, one square wave.
fn triangles(_: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let high = |x: f64| u8::from(turn(x) < PI);
    if dims == 0 {
        return f64::from(high(p[0]));
    }
    f64::from(three_ways(p[0], p[1]).map(high).iter().sum::<u8>() % 2)
}

/// RND Discrete (@0x5aaaa0): one hashed level per cube of side π.
fn rnd_discrete(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    // Truncated, not floored; z (and in 2D, y) runs the other way.
    let cell = |v: f64| (v / PI) as i32;
    let i = cell(p[0]);
    let h = match dims {
        0 => hash(t, i),
        1 => t.p(t.p(i).wrapping_sub(cell(-p[1])).wrapping_add(i >> 8)),
        _ => {
            let j = cell(p[1]);
            let a = t.p(t.p(i).wrapping_add(i >> 8).wrapping_add(j));
            t.p(a.wrapping_sub(cell(-p[2])).wrapping_add(j >> 8))
        }
    };
    f64::from(h) / 255.0
}

/// RND Saw (@0x5ab8b0): a triangle wave along x + y + z, jittered by noise on each axis.
fn rnd_saw(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let axes = usize::from(dims.min(2)) + 1;
    let jitter: f64 = p[..axes].iter().map(|&v| line(t, v)).sum();
    let along: f64 = p[..axes].iter().sum();
    let w = turn(along + jitter * SAW_JITTER);
    let v = w / PI;
    (if w > PI { 2.0 - v } else { v }).clamp(0.0, 1.0)
}

/// Fract Stone (@0x5ad940): RND Discrete, split into finer cubes where the level is high.
fn stone(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let mut q = p.map(|v| (v + 1.0) * 0.5);
    for split_above in [0.1, 0.6, 0.9] {
        if rnd_discrete(t, q, dims) <= split_above {
            break;
        }
        q = q.map(|v| v * 2.0);
    }
    let axes = usize::from(dims.min(2)) + 1;
    q[..axes].iter().map(|v| v.sin()).product::<f64>().abs()
}

/// Stripes (@0x5aaed0): the mean of three sets of hashed bands 60° apart; in 1D, one set.
fn stripes(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let band = |x: f64| f64::from(hash(t, (x / PI) as i32)) / 255.0;
    if dims == 0 {
        return band(p[0]);
    }
    three_ways(p[0], p[1]).map(band).iter().sum::<f64>() / 3.0
}

/// A dark line where `v` (noise, 0..255) is near zero.
fn crease(v: f64) -> f64 {
    let v = v * 3.0 / 255.0;
    1.0 - (-v * v).exp()
}

/// Lines (@0x5ab5d0): creases across each axis.
fn lines(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let axes = usize::from(dims.min(2)) + 1;
    crease(
        p[..axes]
            .iter()
            .map(|&v| line(t, v))
            .fold(f64::MAX, f64::min),
    )
}

/// Triangular lines (@0x5abde0): creases across three axes 60° apart, and in 3D three more
/// in the x, z plane.
fn triangle_lines(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let low = |values: &[f64]| values.iter().map(|&v| line(t, v)).fold(f64::MAX, f64::min);
    let [x, y, z] = p;
    crease(match dims {
        0 => line(t, x),
        1 => low(&three_ways(x, y)),
        _ => low(&three_ways(x, y)).min(low(&[z, z * 0.5 + y * SIN_60, z * 0.5 - y * SIN_60])),
    })
}

/// Coarse noise plus a little fine noise, steepened into patches (@0x5ac310, @0x5aaff0).
fn patches(t: &Tables, p: [f64; 3], dims: u8, fine_weight: f64) -> f64 {
    let coarse = rnd_continuous(t, p.map(|v| v * 0.25), dims);
    let fine = rnd_continuous(t, p, dims);
    let v = (1.5 * coarse + fine_weight * fine - 0.5).clamp(0.0, 1.0);
    smooth(smooth(smooth(v)))
}

/// Techno's veins (@0x5ac310): the edges of those patches.
fn veins(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let v = ((patches(t, p, dims, 0.4) - 0.5) * 2.3)
        .abs()
        .clamp(0.0, 1.0);
    smooth(smooth(v))
}

/// Blotches (@0x5aaff0).
fn blotches(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    patches(t, p, dims, 0.5)
}

/// Bands of noise (@0x5ad120): one-dimensional noise read at the sum of two noises.
fn contours(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let [x, y, z] = p;
    let turned = [-0.25 * x + CONTOUR_SIN * y, -0.25 * y - CONTOUR_SIN * x, z];
    let v = (rnd_continuous(t, p, dims) + rnd_continuous(t, turned, dims)) * 12.0;
    (line(t, v) / 255.0).clamp(0.0, 1.0)
}

/// Contours' rounded `sin 60° / 2`, as the original has it.
const CONTOUR_SIN: f64 = 0.433018;

/// Distance Origin (@0x5aa7d0): how far the point is from the origin, up to 1.
fn origin_distance(_: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let axes = usize::from(dims.min(2)) + 1;
    p[..axes].iter().map(|v| v * v).sum::<f64>().sqrt().min(1.0)
}

/// Leopard spots' warp (@0x5ae4f0): two steps along noise-chosen directions.
fn swirl(t: &Tables, p: [f64; 3]) -> [f64; 3] {
    let [x, y, z] = p;
    let a = rnd_continuous(t, p.map(|v| v * 0.125), 2) * TAU;
    let (x, y) = (x + a.cos(), y - a.sin());
    let b = rnd_continuous(t, [x, y, z].map(|v| v * 0.06), 2) * TAU;
    [x + b.cos(), y - b.sin(), z]
}

/// One layer of round dots, one to every other cell of side 2 (@0x5adf40), shifted and
/// weighted by the table.
fn dots(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let axes = usize::from(dims.min(2)) + 1;
    let cell = |v: f64| (v.floor() as i64) as i32;
    let at = |i: usize| if i < axes { cell(p[i] * 0.5) } else { 0 };
    let (i, j, k) = (at(0), at(1), at(2));
    let offset = f64::from(match dims {
        0 => hash(t, i),
        1 => t.p((i ^ j).wrapping_mul(42)),
        _ => t.p((i ^ j)
            .wrapping_mul(42)
            .wrapping_add((i ^ k).wrapping_mul(-107))),
    }) / 256.0;
    let q = p.map(|v| v - offset);
    let cells = q.map(cell);
    if cells[..axes].iter().any(|c| c & 1 != 0) {
        return 0.0;
    }
    let [a, b, c] = cells;
    let h = match dims {
        0 => hash(t, a),
        1 => t.p(t.p(a).wrapping_add(a >> 8).wrapping_add(b)),
        _ => {
            let ab = t.p(t.p(a).wrapping_add(a >> 8).wrapping_add(b));
            t.p(ab.wrapping_add(b >> 8).wrapping_add(c))
        }
    };
    let d: f64 = q[..axes]
        .iter()
        .map(|&v| {
            let w = (v + 0.5) - (v + 0.5).floor();
            let w = if w > 0.5 { 1.0 - w } else { w };
            4.0 * w * w
        })
        .sum();
    if d >= 1.0 {
        return 0.0;
    }
    let s = (1.0 - d).sqrt();
    let s = if s < 0.5 { (s + 0.5) * s } else { s };
    s * (0.5 + f64::from(h) / 512.0)
}

/// Leopard (@0x5ae5d0): swirled dots, two layers of them, four in 3D.
fn leopard(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let layers = if dims > 1 { 4 } else { 2 };
    LEOPARD_SHIFTS[..layers]
        .iter()
        .map(|shift| {
            let moved = std::array::from_fn(|i| p[i] + shift[i]);
            dots(t, swirl(t, moved), dims)
        })
        .fold(0.0, f64::max)
}

/// A noise kernel.
pub type Kernel = fn(&Tables, [f64; 3], u8) -> f64;

/// The kernel for a noise index, or `None` for "Nothing". An index past the last one uses
/// RND Continuous.
pub fn kernel(index: u8) -> Option<Kernel> {
    Some(match index {
        0 => return None,
        1 => sine,
        2 => square,
        3 => triangles,
        4 => rnd_discrete,
        5 => rnd_linear,
        7 => rnd_saw,
        8 => vortex,
        9 => fractal,
        10 => turbulence,
        11 => spots,
        12 => stone,
        13 => stripes,
        14 => lines,
        15 => veins,
        16 => triangle_lines,
        17 => waves,
        18 => contours,
        19 => linear_sine,
        20 => blotches,
        21 => webbing,
        22 => tangle,
        23 => leopard,
        24 => blocks,
        25 => origin_distance,
        _ => rnd_continuous,
    })
}

/// True when `kernel(index)` reproduces Bryce's kernel (rather than standing in for it).
pub fn is_exact(index: u8) -> bool {
    index <= 26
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

/// A web of thin ridges (@0x5ab0d0): the gaps between noise-bent rows of bumps, roughened by
/// a finer noise.
fn webbing(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let [x, y, z] = p;
    // Two offsets that bend the rows, from noise at half and a tenth of the point.
    let base = rnd_continuous(t, [x * 0.5, z * 0.5, y * 0.5], 1);
    let a = base + 8.0 * rnd_continuous(t, [z * 0.1, x * 0.1, y * 0.1], 2);
    let b = base + 7.0 * rnd_continuous(t, [x * 0.1, z * 0.1, y * 0.1 + 12.7], 2);
    // One bump every `period` units along a line, its height from the lattice hash.
    let bumps = |v: f64, period: i32| {
        let i = v as i32;
        let height = |i: i32| {
            if i & (period - 1) == 0 {
                f64::from(t.p(t.p(i).wrapping_add(i >> 8)))
            } else {
                0.0
            }
        };
        let (lo, hi) = (height(i), height(i.wrapping_add(1)));
        lo + (hi - lo) * smooth(v - f64::from(i))
    };
    let mut best = bumps(b + y * 0.5, 4).max(bumps(a + y * 0.5 + 2.5, 8));
    if dims > 0 {
        best = best.max(bumps(x * 0.5 + b, 4));
    }
    if dims >= 2 {
        best = best.max(bumps(z * 0.5 + a, 4));
    }
    let gap = (255.0 - best) * 4.0 / 255.0;
    let ridge = 1.0 - (-gap * gap).exp();
    let fine = ridge - 0.2 * rnd_continuous(t, p, 2);
    let grain = bumps((a + x) * 0.2, 4) / 255.0;
    (fine - rnd_continuous(t, [x * 0.75, z * 0.75, y * 0.75], 2) * grain).max(0.0)
}

/// Fractal noise seen through whirlpools (@0x5aed40).
fn vortex(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let [x, mut y, z] = p;
    let mut moved = [0.0; 2];
    if dims == 0 {
        for (size, turn) in &VORTICES[..4] {
            whirl(t, [x, y], *size, *turn, &mut moved);
        }
        // In 1D the value comes from the lattice hash along the moved y.
        let v = y + moved[1];
        let step = |v: f64| {
            let i = v as i32;
            let h = |i: i32| f64::from(t.p(t.p(i).wrapping_add(i >> 8)));
            let (lo, hi) = (h(i), h(i.wrapping_add(1)));
            lo + (hi - lo) * smooth(v - f64::from(i))
        };
        return (step(v * 0.5) + 2.0 * step(v * 0.25)) / 765.0;
    }
    let mut lift = 0.0;
    if dims >= 2 {
        // A twist about the y axis, then whirlpools in the (z, y) plane.
        let (sin, cos) = ((x * x + z * z).sqrt() * 0.2 + 2.0).sin_cos();
        moved[0] = (cos * x - sin * z) * 0.2;
        lift = (cos * z + sin * x) * 0.2;
        y += 40.0;
        for (size, turn) in [VORTICES[0], VORTICES[1], (VORTICES[3].0, -VORTICES[3].1)] {
            whirl(t, [z, y], size, turn, &mut moved);
        }
        y -= 40.0;
    }
    for (size, turn) in VORTICES {
        whirl(t, [x, y], size, turn, &mut moved);
    }
    fractal(t, [x + moved[0], y + moved[1], z + lift], dims)
}

/// Vortex's whirlpool grids: cell size and the most each turns, in radians.
const VORTICES: [(i32, f64); 5] = [(80, 8.0), (170, 6.0), (280, 7.0), (120, -9.0), (320, 12.0)];

/// One grid of whirlpools (@0x5aea80): adds to `moved` how far the whirlpool in `p`'s cell
/// turns `p` about its hashed centre.
fn whirl(t: &Tables, p: [f64; 2], size: i32, turn: f64, moved: &mut [f64; 2]) {
    let (half, quarter) = (size / 2, size / 4);
    let n = f64::from(size);
    // Where in its cell the point is, and which cell. Negative coordinates count down.
    let local = |x: f64| {
        if x > 0.0 {
            x - f64::from((x / n) as i32 * size)
        } else {
            n - (-x - f64::from((-x / n) as i32 * size))
        }
    };
    let cell = |x: f64| lattice_floor(x / n);
    let (i, j) = (cell(p[0]), cell(p[1]));
    let hash = t.p(t.p(i).wrapping_add(i >> 8).wrapping_add(j));
    let cx = hash % half + quarter;
    let cy = t.p(hash + 1) % half + quarter;
    // It reaches as far as it can without leaving its cell.
    let off_middle = f64::from((half - cx).pow(2) + (half - cy).pow(2)).sqrt();
    let reach = f64::from((f64::from(half) - off_middle) as i32);
    let (dx, dy) = (local(p[0]) - f64::from(cx), local(p[1]) - f64::from(cy));
    let d = (dx * dx + dy * dy).sqrt();
    if d <= reach && reach > 0.0 {
        let (sin, cos) = (((reach - d) / reach).powi(4) * turn).sin_cos();
        moved[0] += cos * dx - sin * dy - dx;
        moved[1] += dy * cos + sin * dx - dy;
    }
}

/// Noise read where other noise points it (@0x5ae810): two readings blended by a third.
fn tangle(t: &Tables, p: [f64; 3], dims: u8) -> f64 {
    let [x, y, z] = p;
    let n = |q: [f64; 3]| rnd_continuous(t, q, dims);
    let (a, b, blend) = if dims == 0 {
        let a = n(p);
        let b = n([x * 1.2 + 77.33, y, z]);
        (a, b, n([x * 0.075 + 177.66, y, z]))
    } else {
        let turned = |s: f64| [(0.5 * x - s * y), (s * x + 0.5 * y), z];
        let q = turned(-SIN_60).map(|v| v * 0.0333);
        let near = (n(q) + 1.0) * 0.5;
        let far = (n(q.map(|v| v + 123.15)) + 2.0) * 0.5;
        let a = n(p.map(|v| v * far));
        let b = n(turned(SIN_60).map(|v| v * near));
        let blend = n([SIN_60 * y + 0.5 * x, 0.5 * x - SIN_60 * y, z].map(|v| v * 0.33));
        (a, b, blend)
    };
    (b - a) * blend + a
}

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
    // Difference and Auto-phased change the value even without octaves.
    if d == 0 && mode != 8 && mode != 11 {
        return first;
    }
    let half = |q: [f64; 3]| q.map(|v| v * 0.5);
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
                q = widen(q);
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
        9 | 10 => {
            // 9 keeps the largest of each set, 10 the smallest.
            let keep: fn(f64, f64) -> f64 = if mode == 9 { f64::max } else { f64::min };
            let turn1 = |q: [f64; 3]| [-q[2], q[1], q[0]];
            let turn2 = |q: [f64; 3]| {
                if dims == 0 {
                    [-q[1], q[0], q[2]]
                } else {
                    [q[0], q[2], q[1]]
                }
            };
            let mut m = keep(first, n(turn1(p)));
            if d == 1 {
                return m;
            }
            m = keep(m, n(turn2(p)));
            if d == 2 {
                return m;
            }
            let h = half(p);
            let mut m2 = n(h);
            if d >= 4 {
                m2 = keep(m2, n(turn1(h)));
            }
            if d >= 5 {
                m2 = keep(m2, n(turn2(h)));
            }
            (m + m2) * 0.5
        }
        12 => {
            let (mut q, mut best) = (p, first);
            for _ in 0..d {
                q = displaced(q);
                best = best.max(n(q));
            }
            best
        }
        // The octaves start from a point pushed 12 units in a direction noise picks.
        11 => {
            let (s, c) = swirl_angle(t, p).sin_cos();
            let mut q = half([p[0] + SWIRL_REACH * c, p[1] + SWIRL_REACH * s, p[2]]);
            let (mut w, mut sum, mut total) = (1.0, n(q), 1.0);
            for _ in 0..d {
                q = half(q);
                w *= 1.8;
                sum += n(q) * w;
                total += w;
            }
            sum / total
        }
        _ => mean(2.0, &half),
    }
}

/// The affine step several modes take between octaves, scaled by `f`.
fn step(q: [f64; 3], f: f64) -> [f64; 3] {
    [
        (425.0 + 0.984 * q[0] - 0.173 * q[1]) * f,
        (0.173 * q[0] + 0.984 * q[1] + 733.0) * f,
        (q[2] + 523.0) * f,
    ]
}

/// Maximum mode's step.
fn widen(q: [f64; 3]) -> [f64; 3] {
    [
        425.0 + 0.656 * q[0] - 0.115_333_333_33 * q[1],
        0.656 * q[1] + 0.115_333_333_33 * q[0] + 733.0,
        523.0 + 0.6666 * q[2],
    ]
}

/// Displaced Max's step.
fn displaced(q: [f64; 3]) -> [f64; 3] {
    q.map(|v| v * 0.95 + 331.33)
}

/// Where `octaves` leaves the point it was given. Bryce's modes work on the caller's point,
/// and whatever reads it afterwards (the phase's next axis, the noise colour maps) sees this.
pub fn left_at(k: Option<Kernel>, p: [f64; 3], mode: u8, detail: u8) -> [f64; 3] {
    if k.is_none() {
        return p;
    }
    let repeat = |f: &dyn Fn([f64; 3]) -> [f64; 3]| (0..detail).fold(p, |q, _| f(q));
    match mode {
        3 => repeat(&widen),
        4 | 5 | 6 | 9 | 10 | 11 => p,
        7 => repeat(&|q| step(q, 0.6)),
        // Displaced Max never writes x back.
        12 => {
            let q = repeat(&displaced);
            [p[0], q[1], q[2]]
        }
        _ => repeat(&|q| q.map(|v| v * 0.5)),
    }
}

/// How far Auto-phased moves the point.
const SWIRL_REACH: f64 = 12.0;

/// Auto-phased's direction (@0x5b0280): two warped reads of RND Continuous at a quarter of the
/// point, turned different ways, as an angle.
fn swirl_angle(t: &Tables, p: [f64; 3]) -> f64 {
    let [x, y, z] = p.map(|v| v * 0.25);
    let (mut ax, mut ay) = (x * 0.5 + SIN_60 * y, y * 0.5 - SIN_60 * x);
    warp(t, &mut ax, &mut ay, 1.2, 2.0);
    let (mut bx, mut by) = (0.17675 * (x - y), -0.17675 * (x + y));
    warp(t, &mut bx, &mut by, 1.2, 3.0);
    let a = rnd_continuous(t, [ax, ay, z], 2);
    let b = rnd_continuous(t, [by, bx, z * 0.25], 2);
    TAU * (a / 3.0 + b * 2.0 / 3.0)
}

/// True when `octaves` reproduces Bryce's mode (rather than standing in for it).
pub fn mode_is_exact(mode: u8) -> bool {
    mode <= 12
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
    fn every_decoded_kernel_stays_in_range_and_finite() {
        let t = tables();
        for index in 1..=26 {
            let k = kernel(index).unwrap();
            for dims in 0..3 {
                for i in 0..300 {
                    let x = f64::from(i) * 0.73 - 110.0;
                    let v = k(&t, [x, x * -0.61, x * 1.7 + 3.0], dims);
                    let limit = if matches!(index, 8 | 21) {
                        6.0 * 255.0
                    } else {
                        1.5
                    };
                    assert!(v.abs() <= limit, "kernel {index}: {v}");
                }
            }
            for x in [f64::INFINITY, f64::NAN, -1e300] {
                k(&t, [x; 3], 2);
            }
        }
    }

    #[test]
    fn one_dimensional_kernels_ignore_the_other_axes() {
        let t = tables();
        for index in [3, 4, 7, 12, 13, 14, 16, 25] {
            let k = kernel(index).unwrap();
            for i in 0..50 {
                let x = f64::from(i) * 0.91 - 20.0;
                assert_eq!(k(&t, [x, 0.0, 0.0], 0), k(&t, [x, 5.5, -9.0], 0), "{index}");
            }
        }
    }

    #[test]
    fn the_stone_and_line_kernels_follow_their_shapes() {
        let t = tables();
        assert_eq!(triangles(&t, [1.0, 0.0, 0.0], 0), 1.0);
        assert_eq!(triangles(&t, [4.0, 0.0, 0.0], 0), 0.0);
        // Negative values count down from a whole turn.
        assert_eq!(triangles(&t, [-1.0, 0.0, 0.0], 0), 0.0);
        assert_eq!(origin_distance(&t, [0.3, 0.4, 9.0], 1), 0.5);
        assert_eq!(origin_distance(&t, [3.0, 0.0, 0.0], 0), 1.0);
        // RND Discrete is constant across a cell of side π.
        assert_eq!(
            rnd_discrete(&t, [0.1, 0.2, 0.3], 2),
            rnd_discrete(&t, [3.0, 2.9, 0.4], 2)
        );
        // Lines are dark where the noise is zero.
        assert_eq!(crease(0.0), 0.0);
        assert!(crease(255.0) > 0.99);
    }

    #[test]
    fn leopard_dots_are_dark_between_them() {
        let t = tables();
        let dark = (0..2000)
            .filter(|&i| leopard(&t, [f64::from(i) * 0.317, 1.3, 0.2], 2) == 0.0)
            .count();
        assert!((200..1900).contains(&dark), "{dark}");
    }

    #[test]
    fn maximum90_keeps_the_smallest_where_minimum90_keeps_the_largest() {
        let t = tables();
        let k = kernel(6);
        for i in 0..40 {
            let p = [f64::from(i) * 0.37, 1.1, -0.4];
            for detail in [1, 2, 4] {
                let low = octaves(&t, k, p, 2, 10, detail);
                assert!(low <= octaves(&t, k, p, 2, 9, detail));
            }
        }
    }

    #[test]
    fn every_kernel_and_mode_of_the_originals_is_decoded() {
        assert!((0..=26).all(is_exact) && !is_exact(27));
        assert!((0..=12).all(mode_is_exact) && !mode_is_exact(13));
    }

    #[test]
    fn difference_and_auto_phased_act_without_octaves() {
        let t = tables();
        let k = kernel(6);
        let differs = |mode: u8| {
            (0..50).any(|i| {
                let p = [f64::from(i) * 0.37, 1.1, -0.4];
                (octaves(&t, k, p, 2, mode, 0) - rnd_continuous(&t, p, 2)).abs() > 0.05
            })
        };
        assert!(differs(8) && differs(11));
        assert!(!differs(0) && !differs(5));
    }

    #[test]
    fn a_whirlpool_stays_in_its_cell() {
        let t = tables();
        for i in 0..2000 {
            let p = [f64::from(i) * 0.731 - 700.0, f64::from(i) * -1.93 + 500.0];
            let mut moved = [0.0; 2];
            whirl(&t, p, 80, 8.0, &mut moved);
            // It turns a point about a centre at most half a cell away.
            assert!(moved[0].hypot(moved[1]) <= 80.0, "{p:?}: {moved:?}");
            // Nothing moves on the cell's edge.
            let mut edge = [0.0; 2];
            whirl(&t, [160.0, p[1]], 80, 8.0, &mut edge);
            assert_eq!(edge, [0.0; 2]);
        }
    }

    #[test]
    fn webbing_and_tangle_are_in_range_and_vary() {
        let t = tables();
        for k in [webbing, tangle, vortex] {
            for dims in 0..3 {
                let values: Vec<f64> = (0..500)
                    .map(|i| {
                        let x = f64::from(i) * 0.83 - 200.0;
                        k(&t, [x, x * 0.31, 7.0 - x], dims)
                    })
                    .collect();
                assert!(values.iter().all(|v| v.is_finite()));
                assert!(values.iter().any(|v| (v - values[0]).abs() > 0.05));
            }
        }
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
                    // Vortex and Webbing read their table without stepping down for negative
                    // numbers, as the original does, so they overshoot there.
                    if matches!(index, 8 | 21) {
                        assert!(v.is_finite());
                        continue;
                    }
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
            assert_eq!(octaves(&t, None, p, 2, mode, 3), NO_KERNEL);
            // Difference and Auto-phased change the value even so.
            if matches!(mode, 8 | 11) {
                continue;
            }
            assert_eq!(octaves(&t, k, p, 2, mode, 0), rnd_continuous(&t, p, 2));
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

    #[test]
    fn modes_leave_the_point_where_their_last_octave_was() {
        let k = kernel(6);
        let p = [8.0, 16.0, 32.0];
        for mode in [0, 1, 2, 8] {
            assert_eq!(left_at(k, p, mode, 3), [1.0, 2.0, 4.0]);
        }
        for mode in [4, 5, 6, 9, 10, 11] {
            assert_eq!(left_at(k, p, mode, 3), p);
        }
        assert_eq!(left_at(k, p, 3, 1), widen(p));
        assert_eq!(left_at(k, p, 7, 2), step(step(p, 0.6), 0.6));
        assert_eq!(
            left_at(k, p, 12, 1),
            [8.0, displaced(p)[1], displaced(p)[2]]
        );
        assert_eq!(left_at(None, p, 0, 3), p);
        assert_eq!(left_at(k, p, 0, 0), p);
    }
}
