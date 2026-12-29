//! Evaluates a decoded `C3dTexture`: components, combination and finishing (@0x5a8170).

use crate::noise::{self, Kernel, Tables, smooth};
use vybe_formats::texture::{
    ColorMap, Combination, Component, Filter, OUT_ALPHA, OUT_BUMP, OUT_COLOR, Texture,
};

/// Surface properties some filters, colour maps and blends read (all 0..1).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Env {
    pub altitude: f64,
    pub slope: f64,
    pub orientation: f64,
    /// The surface normal in Bryce's axes, zero where there's no surface. See
    /// [`TextureEval::sample`].
    pub normal: [f64; 3],
}

/// What a texture gives at a point.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sample {
    pub color: [u8; 3],
    /// The value (alpha channel output), nominally 0..1.
    pub value: f64,
    /// The bump gradient (zero unless a component makes bump).
    pub gradient: [f64; 3],
}

/// A component with its kernels and matrices resolved.
#[derive(Debug, Clone)]
struct Prepared {
    c: Component,
    kernel: Option<Kernel>,
    matrix: [f64; 9],
    phase: Option<(Option<Kernel>, [f64; 9], f64)>,
}

/// A texture ready to evaluate.
#[derive(Debug, Clone)]
pub struct TextureEval {
    texture: Texture,
    components: Vec<Prepared>,
    warp: Option<(Option<Kernel>, [f64; 9], f64)>,
    /// Some component makes a bump: the warp then takes Bryce's other path (@0x5a5970).
    bumped: bool,
    /// A bump with a warp kernel but no amplitude: Bryce never writes its neighbour points,
    /// and reads the texture at the origin instead.
    unplaced: bool,
}

/// Phase amplitudes are stored ×10.
const PHASE_AMPLITUDE: f64 = 0.1;
/// The texture-wide warp's amplitude is stored ×3600.
const WARP_AMPLITUDE: f64 = 1.0 / 3600.0;
/// Bump samples are taken this far back along each noise axis.
const BUMP_STEP: f64 = 0.001;
/// Finishing modes that aren't 1 or 5 blend this much of the final colour map in.
const FINAL_MAP_MIX: f64 = 0.25;

fn mul(m: &[f64; 9], p: [f64; 3]) -> [f64; 3] {
    [
        m[0] * p[0] + m[1] * p[1] + m[2] * p[2],
        m[3] * p[0] + m[4] * p[1] + m[5] * p[2],
        m[6] * p[0] + m[7] * p[1] + m[8] * p[2],
    ]
}

impl TextureEval {
    pub fn new(texture: &Texture) -> Self {
        let components = texture
            .components
            .iter()
            .map(|c| Prepared {
                c: *c,
                kernel: noise::kernel(c.noise.kernel),
                matrix: c.matrix(),
                phase: (c.phase.kernel != 0 && c.phase_amplitude != 0.0).then(|| {
                    (
                        noise::kernel(c.phase.kernel),
                        c.phase_matrix(),
                        f64::from(c.phase_amplitude) * PHASE_AMPLITUDE,
                    )
                }),
            })
            .collect();
        let bumped = texture
            .components
            .iter()
            .any(|c| c.bump_setting != 0 && c.outputs & OUT_BUMP != 0);
        Self {
            texture: texture.clone(),
            components,
            bumped,
            unplaced: bumped && texture.warp.noise.kernel != 0 && texture.warp.amplitude == 0,
            warp: (texture.warp.noise.kernel != 0 && texture.warp.amplitude != 0).then(|| {
                (
                    noise::kernel(texture.warp.noise.kernel),
                    texture.warp.matrix(),
                    f64::from(texture.warp.amplitude) * WARP_AMPLITUDE,
                )
            }),
        }
    }

    /// True when Bryce's bump of this texture reads points it never wrote: what it shows then
    /// depends on the textures Bryce drew before it. We draw it as a fresh session does.
    pub fn history_bound(&self) -> bool {
        self.unplaced
    }

    pub fn texture(&self) -> &Texture {
        &self.texture
    }

    /// True when every kernel, mode and colour map the texture uses is reproduced exactly (the
    /// rest use stand-ins, so the result differs from Bryce's).
    pub fn is_exact(&self) -> bool {
        let t = &self.texture;
        let maps_exact = (t.outputs & OUT_COLOR == 0 || map_is_exact(t.final_map.mode))
            && self.components.iter().all(|p| map_is_exact(p.c.map.mode));
        maps_exact
            && self.components.iter().all(|p| {
                let c = &p.c;
                noise::is_exact(c.noise.kernel)
                    && noise::mode_is_exact(c.noise.mode)
                    && (p.phase.is_none()
                        || (noise::is_exact(c.phase.kernel) && noise::mode_is_exact(c.phase.mode)))
            })
    }

    /// Evaluates the texture at texture-space point `p`.
    pub fn sample(&self, tables: &Tables, p: [f64; 3], env: &Env) -> Sample {
        let t = &self.texture;
        let mut out = Sample::default();
        let Some(a) = self.components.first() else {
            return out;
        };
        // The point and its three bump neighbours, each moved by the texture-wide warp.
        let at: [[f64; 3]; 4] = std::array::from_fn(|i| {
            if i > 0 && self.unplaced {
                return [0.0; 3];
            }
            let mut q = p;
            if i > 0 {
                q[i - 1] += BUMP_STEP;
            }
            match self.warp {
                Some((k, ref m, amp)) => displace(tables, k, m, amp, &t.warp.noise, self.bumped, q),
                None => q,
            }
        });
        // Bryce only writes a component's slope when its bump output setting is on;
        // otherwise it keeps what its memory held, which while rendering is the surface
        // normal. Presets that finish from the slope (mode 4) get their colours from that.
        let stale = if t.finish == 4 && t.components.len() > 1 {
            env.normal
        } else {
            [0.0; 3]
        };
        out.gradient = stale;
        // Component A's point, as its noise leaves it: the noise colour maps read it.
        let pa = eval_component(tables, a, &at, env, &mut out);
        if a.c.outputs & OUT_COLOR != 0 {
            out.color = map_color(&a.c.map, a.c.map.colors[0], out.value, env, tables, pa);
        }
        for (i, comb) in t.combine.iter().enumerate() {
            let Some(next) = self.components.get(i + 1) else {
                break;
            };
            let mut other = Sample {
                gradient: stale,
                ..Sample::default()
            };
            eval_component(tables, next, &at, env, &mut other);
            // The component before this one says which colour space the result is in.
            let before = &self.components[i].c.map;
            combine(
                &mut out,
                &other,
                [before, &next.c.map],
                comb,
                env,
                tables,
                pa,
            );
        }
        if t.finish & 1 != 0 {
            out.value = filter(out.value, &t.final_filter, env);
        }
        finish(&mut out, t, env, tables, pa);
        if t.outputs & OUT_COLOR != 0 {
            match t.color_space {
                1 => out.color = rgb_to_hls(out.color),
                2 => out.color = hls_to_rgb(out.color),
                _ => {}
            }
        }
        out
    }
}

/// One component's value and gradient (@0x5a68a0).
fn eval_component(
    tables: &Tables,
    pc: &Prepared,
    at: &[[f64; 3]; 4],
    env: &Env,
    out: &mut Sample,
) -> [f64; 3] {
    let c = &pc.c;
    let (dims, mode, detail) = (c.noise.dims, c.noise.mode, c.noise.detail);
    let value_at = |q: [f64; 3]| {
        let q = match pc.phase {
            Some((k, ref m, amp)) => displace(tables, k, m, amp, &c.phase, false, q),
            None => q,
        };
        let value = noise::octaves(tables, pc.kernel, q, dims, mode, detail);
        let left = noise::left_at(pc.kernel, q, mode, detail);
        (filter(value, &c.filter, env), left)
    };
    let (value, left) = value_at(mul(&pc.matrix, at[0]));
    out.value = value;
    if c.bump_setting != 0 && c.outputs & OUT_BUMP != 0 {
        let g: [f64; 3] =
            std::array::from_fn(|axis| value_at(mul(&pc.matrix, at[axis + 1])).0 - out.value);
        let len = (0.5 / f64::from(detail + 1) + g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
        out.gradient = g.map(|v| v / len);
    }
    left
}

/// The phase: moves each axis by the phase noise of a rotated copy of the point (@0x5a5830).
fn displace(
    tables: &Tables,
    k: Option<Kernel>,
    m: &[f64; 9],
    amp: f64,
    n: &vybe_formats::texture::Noise,
    // Turn the point itself from axis to axis, not what the noise left of it.
    untouched: bool,
    mut q: [f64; 3],
) -> [f64; 3] {
    if k.is_none() {
        return q;
    }
    let mut r = mul(m, q);
    // Each axis reads the point as the last reading left it, turned one place on.
    for q in q.iter_mut().take(usize::from(n.dims.min(2)) + 1) {
        *q += noise::octaves(tables, k, r, n.dims, n.mode, n.detail) * amp;
        let [x, y, z] = if untouched {
            r
        } else {
            noise::left_at(k, r, n.mode, n.detail)
        };
        r = [y, z, x];
    }
    q
}

fn clamp01(x: f64) -> f64 {
    if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) }
}

/// A value filter (@0x5a41d0).
pub fn filter(x: f64, f: &Filter, env: &Env) -> f64 {
    let (a, b, n) = (f64::from(f.a), f64::from(f.b), f64::from(f.n));
    match f.kind {
        0 => x,
        1 => {
            let y = a * x + b;
            (0..f.n.max(0))
                .map(|i| f64::from(i) / n)
                .find(|&level| y <= level)
                .unwrap_or(1.0)
        }
        2 => {
            let y = a * x + b;
            smooth(y - y.floor())
        }
        3 => clamp01(b + ((a * x).sin() + 1.0) * 0.5),
        4 => {
            let t = clamp01((a * x + b).abs());
            if t < 0.5 { (t + 0.5) * t } else { t }
        }
        5 => {
            let p = if f.a == 2.0 {
                x * x
            } else if f.a == 0.5 {
                x.max(0.0).sqrt()
            } else {
                x.max(0.0).powf(a)
            };
            clamp01(p + b)
        }
        6 => (-((x + b) * a).powi(2)).exp(),
        7 => clamp01(a * x + b),
        8 => {
            let y = b * x + a * (1.2 * env.altitude - 0.5 * n * env.slope);
            let w = (env.altitude - 0.33) * 4.0;
            if w <= 0.0 {
                0.0
            } else if w < 1.0 {
                clamp01(w * y)
            } else {
                clamp01(y)
            }
        }
        9 => clamp01((a * env.slope + b) * x),
        10 => clamp01((a * env.altitude + b) * x),
        11 => clamp01((a * env.orientation + b) * x),
        12 => smooth(smooth(clamp01(a * x + b))),
        13 => {
            let w = (0.9 - n * env.slope).max(0.0);
            smooth(smooth(clamp01((a * x + b + env.altitude) * w)))
        }
        _ => 0.0,
    }
}

/// Blends two colours by `t` per channel, truncating like Bryce.
fn blend(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    // The step is what Bryce truncates, so a falling channel rounds up.
    std::array::from_fn(|i| {
        let step = ((f64::from(b[i]) - f64::from(a[i])) * t) as i32;
        (i32::from(a[i]) + step) as u8
    })
}

/// Three colours across 0..1: c0 → c1 over the first half, c1 → c2 over the second.
fn gradient3(c: &[[u8; 3]; 3], t: f64, ease: fn(f64) -> f64) -> [u8; 3] {
    if t > 1.0 {
        c[2]
    } else if t < 0.0 {
        c[0]
    } else if 2.0 * t > 1.0 {
        blend(c[1], c[2], ease(2.0 * t - 1.0))
    } else {
        blend(c[0], c[1], ease(2.0 * t))
    }
}

/// Maps a value to a colour (@0x5a4d60), `base` standing for the first colour. `p` is
/// component A's noise-space point, which the noise-driven maps read.
fn map_color(
    m: &ColorMap,
    base: [u8; 3],
    t: f64,
    env: &Env,
    tables: &Tables,
    p: [f64; 3],
) -> [u8; 3] {
    let c = &[base, m.colors[1], m.colors[2]];
    // Bryce keeps the low byte of the truncated number, unclamped.
    let low = |v: f64| v as i64 as u8;
    let clamped = |v: f64| v.clamp(0.0, 255.0) as u8;
    // The maps' own fractal noise reads the point with y and z swapped.
    let fractal = || noise::kernel(9).map_or(0.5, |k| k(tables, [p[0], p[2], p[1]], 2));
    let spline = |u: f64| gradient3(c, u, smooth);
    let linear = |u: f64| gradient3(c, u, |v| v);
    match m.mode {
        // A number past the last map leaves the base colour.
        0 | 17.. => base,
        1 => [low(t * 255.0), base[1], base[2]],
        2 => [base[0], low(t * 255.0), base[2]],
        3 => [base[0], base[1], low(t * 255.0)],
        5 => std::array::from_fn(|i| {
            let (a, b) = (f64::from(base[i]), f64::from(c[1][i]));
            low((b - a) * t + a)
        }),
        6 => linear(t),
        // Randomized: each channel moved by its own noise.
        7 => {
            let [r, g, b] = linear(t);
            let shift = |q: [f64; 3]| {
                let n = noise::kernel(6)
                    .map(|k| k(tables, q, 2) + 1.8 * k(tables, q.map(|v| v * 0.5), 2));
                127.0 * (n.map_or(0.5, |v| v / 2.8) - 0.5)
            };
            [
                clamped(f64::from(r) + shift(p)),
                clamped(f64::from(g) + shift([p[2], p[0], p[1]])),
                clamped(f64::from(b) + shift([p[1], p[2], p[0]])),
            ]
        }
        // Earth: sea below 0.2, then the colours with snow where it's high and flat.
        8 if t < 0.2 => {
            let v = 5.0 * t;
            [low(16.0 * v), low(16.0 + 64.0 * v), low(64.0 + 92.0 * v)]
        }
        8 if 1.25 * (t - 0.2) + 0.4 * fractal() + 0.85 - env.slope > 0.96 => WHITE,
        8 => linear(t),
        // Banded: two sine waves pull towards the other colours.
        9 => {
            let a = std::f64::consts::TAU * t;
            let first = blend(base, c[2], (a.sin() + 1.0) * 0.5);
            blend(first, c[1], ((2.0 * a).sin() + 1.0) * 0.5)
        }
        10 => linear(clamp01(fractal() - 0.5 + t)),
        // Interferences: a sine per channel, as fast as the base colour is bright.
        11 => base.map(|v| low((f64::from(v >> 1) * t).sin() * 127.0 + 127.0)),
        12 => {
            let g = linear(t);
            std::array::from_fn(|i| {
                let turns = (4 + 2 * i) as f64 * std::f64::consts::PI;
                clamped(f64::from(g[i]) + 64.0 * (turns * t).sin())
            })
        }
        // Altitude: snow, then rock, grass at the foot and sand below.
        13 => {
            let n = fractal();
            let foot = env.altitude + 0.1 * n;
            if env.altitude + 0.4 * n - env.slope > 0.95 {
                WHITE
            } else if foot <= 0.0 {
                [0xe0, 0xe0, 0x40]
            } else if foot < 0.08 && env.slope < 0.12 {
                [0xff, 0xe0, 0x7f]
            } else {
                spline(t)
            }
        }
        14 if env.altitude + 0.4 * fractal() - 2.0 * env.slope > 0.85 => WHITE,
        15 => spline(clamp01((2.0 * env.slope - 0.25) * t)),
        16 => spline(clamp01((2.0 * env.orientation - 0.25) * t)),
        // 4 Spline, and 14 below its snow line.
        _ => spline(t),
    }
}

const WHITE: [u8; 3] = [255; 3];

/// True when `map_color` reproduces Bryce's colour map `mode`.
fn map_is_exact(mode: u32) -> bool {
    mode <= 16
}

/// Merges two colours by combination mode (@0x5a6ae0).
fn merge_colors(a: [u8; 3], b: [u8; 3], va: f64, vb: f64, mode: u32, factor: f64) -> [u8; 3] {
    let per = |f: &dyn Fn(u8, u8) -> u8| -> [u8; 3] { std::array::from_fn(|i| f(a[i], b[i])) };
    match mode {
        0 | 1 => a,
        2 => per(&|x, y| ((u16::from(x) + u16::from(y)) >> 1) as u8),
        3 => per(&|x, y| ((u16::from(x) * u16::from(y)) >> 8) as u8),
        4 => {
            if vb <= va {
                a
            } else {
                b
            }
        }
        5 => {
            if va <= vb {
                a
            } else {
                b
            }
        }
        6 => per(&|x, y| x.saturating_add(y)),
        7 => per(&|x, y| x.wrapping_sub(y)),
        17 => per(&|x, y| {
            let (x, y) = (u32::from(x), u32::from(y));
            if x < 0x80 {
                ((x * y) >> 7) as u8
            } else {
                255 - (((255 - y) * (255 - x)) >> 7).min(255) as u8
            }
        }),
        18 => per(&|x, y| x.abs_diff(y)),
        _ => blend(a, b, factor),
    }
}

/// Merges B's bump gradient into A's by the combination mode (@0x5a6ea0).
fn merge_gradients(a: &mut [f64; 3], b: [f64; 3], va: f64, vb: f64, mode: u32, factor: f64) {
    let per = |f: &dyn Fn(f64, f64) -> f64| std::array::from_fn(|i| f(a[i], b[i]));
    *a = match mode {
        0 | 1 => *a,
        2 => per(&|x, y| (x + y) * 0.5),
        3 => per(&|x, y| x * y),
        4 if va < vb => b,
        5 if vb < va => b,
        4 | 5 => *a,
        6 => per(&|x, y| (x + y).clamp(-1.0, 1.0)),
        7 | 18 => per(&|x, y| x - y),
        17 => per(&|x, y| {
            if x >= 0.0 {
                1.0 - (1.0 - x) * (1.0 - y)
            } else {
                x * y
            }
        }),
        _ => per(&|x, y| (y - x) * factor + x),
    };
}

/// A slope drawn as a normal map's colour.
fn normal_color(g: [f64; 3]) -> [u8; 3] {
    let len = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2] + 0.005).sqrt();
    g.map(|v| (128 - (-128.0 * v / len) as i32).clamp(0, 255) as u8)
}

/// Merges the next component into the result (@0x5a7180).
fn combine(
    acc: &mut Sample,
    other: &Sample,
    [before, map]: [&ColorMap; 2],
    c: &Combination,
    env: &Env,
    tables: &Tables,
    pa: [f64; 3],
) {
    let (va, vb) = (acc.value, other.value);
    let factor = match c.mode {
        8 => va,
        9 => vb,
        10 => env.slope,
        11 => clamp01(env.altitude),
        12 => env.orientation,
        13 => smooth(clamp01(env.slope * 4.0 - 0.125)),
        14 => {
            let q = [pa[0] * 0.125, pa[1] * 0.25, pa[2] * 0.125];
            let n = noise::kernel(9).map_or(0.5, |k| k(tables, q, 2));
            clamp01(smooth(smooth(n)))
        }
        15 => clamp01((va - vb) * 3.0),
        16 => clamp01((vb - va) * 3.0),
        _ => 0.0,
    };
    // The colour sub-modes: what stands for each side before the mode merges them.
    if (1..=6).contains(&c.color) {
        // When the two maps work in different colour spaces, the result so far is converted
        // into the new component's before anything merges with it (@0x5a73fa). Sub-mode 6
        // replaces it anyway.
        let space = |m: &ColorMap| m.word;
        let into = |colour: [u8; 3]| match (space(before) == space(map), space(map)) {
            (true, _) => colour,
            (false, 0) => hls_to_rgb(colour),
            (false, _) => rgb_to_hls(colour),
        };
        // Sub-mode 3 gives A's side B's value before the merge compares them.
        let va = if c.color == 3 { vb } else { va };
        // Mode 1 ("colour over") maps B's value from A's colour; the others from B's first colour.
        let base = if c.mode == 1 && c.color == 1 {
            into(acc.color)
        } else {
            map.colors[0]
        };
        let mapped = map_color(map, base, vb, env, tables, pa);
        let grey = |v: f64| [(v * 255.0).clamp(0.0, 255.0) as u8; 3];
        let (a, b) = match c.color {
            2 => (into(grey(va)), mapped),
            // B as grey, and its value carries on as A's.
            3 => {
                acc.value = vb;
                (into(acc.color), grey(vb))
            }
            // A's colour is its slope, as a normal map draws it.
            4 => (into(normal_color(acc.gradient)), mapped),
            // B's slope replaces A's and colours B's side.
            5 => {
                acc.gradient = other.gradient;
                (into(acc.color), normal_color(other.gradient))
            }
            _ => (into(acc.color), mapped),
        };
        acc.color = match (c.color, c.mode) {
            (1, 1) | (6, _) => mapped,
            _ => merge_colors(a, b, va, vb, c.mode, factor),
        };
    }
    match c.bump {
        0 => {}
        6 => acc.gradient = other.gradient,
        _ => {
            let (value, other_value) = (acc.value, other.value);
            let mut b = other.gradient;
            if c.bump == 2 {
                acc.gradient = [value; 3];
            } else if c.bump == 3 {
                b = [other_value; 3];
            }
            merge_gradients(&mut acc.gradient, b, value, other_value, c.mode, factor);
        }
    }
    let va = acc.value;
    acc.value = match c.alpha {
        7 => va,
        6 => vb,
        _ => match c.mode {
            0 | 1 => va,
            2 => (va + vb) * 0.5,
            3 => va * vb,
            4 => va.max(vb),
            5 => va.min(vb),
            6 => clamp01(vb - 0.5 + va),
            7 => clamp01(va - vb),
            17 => {
                if va >= 0.5 {
                    1.0 - 2.0 * (1.0 - va) * (1.0 - vb)
                } else {
                    2.0 * va * vb
                }
            }
            18 => (vb - va).abs(),
            _ => va + (vb - va) * factor,
        },
    };
}

/// The finishing step (@0x5a7e50).
fn finish(out: &mut Sample, t: &Texture, env: &Env, tables: &Tables, pa: [f64; 3]) {
    let flags = t.outputs;
    let map = |v: f64| map_color(&t.final_map, t.final_map.colors[0], v, env, tables, pa);
    let from_color = |c: [u8; 3]| c.map(|v| f64::from(i32::from(v) - 0x80) / 256.0);
    match t.finish {
        1 | 5 => {
            if flags & OUT_COLOR != 0 {
                out.color = map(out.value);
            }
            if t.finish == 1 && flags & OUT_BUMP != 0 {
                out.gradient = [out.value; 3];
            }
            return;
        }
        2 => {
            if flags & OUT_ALPHA != 0 {
                let [r, g, b] = out.color.map(f64::from);
                out.value = (r + g + b) / 765.0;
            }
            if flags & OUT_BUMP != 0 {
                out.gradient = from_color(out.color);
            }
        }
        3 => {
            if flags & OUT_BUMP != 0 {
                out.gradient = from_color(out.color);
            }
        }
        4 => {
            let g = out.gradient;
            if flags & OUT_COLOR != 0 {
                out.color = normal_color(g);
            }
            if flags & OUT_ALPHA != 0 {
                out.value = clamp01((g[0] + g[1] + g[2] + 1.5) / 3.0);
            }
        }
        _ => {}
    }
    if flags & OUT_COLOR != 0 && t.final_map.mode != 0 {
        out.color = blend(out.color, map(out.value), FINAL_MAP_MIX);
    }
}

/// HLS (as R = hue, G = lightness, B = saturation bytes) to RGB.
fn hls_to_rgb([h, l, s]: [u8; 3]) -> [u8; 3] {
    let (h, l, s) = (
        f64::from(h) / 255.0 * 6.0,
        f64::from(l) / 255.0,
        f64::from(s) / 255.0,
    );
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r, g, b].map(|v| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// RGB to HLS (as R = hue, G = lightness, B = saturation bytes).
fn rgb_to_hls(c: [u8; 3]) -> [u8; 3] {
    let [r, g, b] = c.map(|v| f64::from(v) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    let (h, s) = if d == 0.0 {
        (0.0, 0.0)
    } else {
        let s = d / (1.0 - (2.0 * l - 1.0).abs());
        let h = if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h / 6.0, s)
    };
    [h, l, s].map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// The colour Bryce's flat preview shows for a sample: textures without a colour output show
/// mid grey (@0x5b0b30).
pub fn preview_color(t: &Texture, s: &Sample) -> [u8; 3] {
    if t.outputs & OUT_COLOR != 0 {
        s.color
    } else {
        [0x7f; 3]
    }
}

/// The point and surface values Bryce's flat texture preview uses for pixel (x, y) of an
/// `n`-pixel square (@0x5b0b30).
pub fn preview_point(x: usize, y: usize, n: usize) -> ([f64; 3], Env) {
    let (u, v) = (x as f64 / n as f64, 1.0 - y as f64 / n as f64);
    let env = Env {
        altitude: v,
        slope: u,
        orientation: 1.0 - u,
        ..Default::default()
    };
    ([u * 0.2, v * 0.2, 0.0], env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_formats::texture::Noise;

    fn flat(kind: u32, a: f32, b: f32) -> Filter {
        Filter { kind, n: 4, a, b }
    }

    #[test]
    fn filters_follow_bryce() {
        let e = Env::default();
        assert_eq!(filter(0.3, &flat(0, 1.0, 0.0), &e), 0.3);
        assert_eq!(filter(0.375, &flat(7, 2.0, -0.25), &e), 0.5);
        assert_eq!(filter(0.9, &flat(7, 2.0, 0.0), &e), 1.0);
        assert_eq!(filter(-0.5, &flat(7, 1.0, 0.0), &e), 0.0);
        // Quantize to quarters: the first level at or above the value.
        assert_eq!(filter(0.3, &flat(1, 1.0, 0.0), &e), 0.5);
        assert_eq!(filter(0.9, &flat(1, 1.0, 0.0), &e), 1.0);
        assert_eq!(filter(0.5, &flat(5, 2.0, 0.0), &e), 0.25);
        assert_eq!(filter(0.25, &flat(5, 0.5, 0.0), &e), 0.5);
        assert!((filter(0.0, &flat(6, 1.0, 0.0), &e) - 1.0).abs() < 1e-12);
        assert_eq!(filter(0.5, &flat(12, 1.0, 0.0), &e), 0.5);
        assert_eq!(filter(0.2, &flat(4, 1.0, 0.0), &e), (0.2 + 0.5) * 0.2);
        let hill = Env {
            altitude: 1.0,
            slope: 0.5,
            orientation: 0.0,
            ..Default::default()
        };
        assert_eq!(filter(0.5, &flat(10, 1.0, 0.0), &hill), 0.5);
        assert_eq!(filter(0.5, &flat(9, 1.0, 0.5), &hill), 0.5);
        assert_eq!(filter(0.5, &flat(8, 1.0, 0.0), &Env::default()), 0.0);
        assert_eq!(filter(0.5, &flat(99, 1.0, 0.0), &e), 0.0);
        assert_eq!(filter(f64::NAN, &flat(7, 1.0, 0.0), &e), 0.0);
    }

    #[test]
    fn colour_maps_follow_bryce() {
        let t = Tables::fallback();
        let e = Env::default();
        let m = |mode| ColorMap {
            mode,
            word: 0,
            colors: [[0, 0, 0], [200, 100, 0], [255, 255, 255]],
        };
        let at = |mode, v| map_color(&m(mode), m(mode).colors[0], v, &e, &t, [0.0; 3]);
        assert_eq!(at(0, 0.7), [0, 0, 0]);
        assert_eq!(at(1, 1.0), [255, 0, 0]);
        assert_eq!(at(4, 0.0), [0, 0, 0]);
        assert_eq!(at(4, 0.5), [200, 100, 0]);
        assert_eq!(at(4, 1.0), [255, 255, 255]);
        assert_eq!(at(4, 2.0), [255, 255, 255]);
        assert_eq!(at(5, 0.5), [100, 50, 0]);
        assert_eq!(at(6, 0.25), [100, 50, 0]);
        // The spline eases in: a quarter of the way is less than half of c1.
        assert!(at(4, 0.125)[0] < 100);
        // The map starts from the base colour it is given, not its own first colour.
        let from = |mode, v| map_color(&m(mode), [0, 90, 0], v, &e, &t, [0.0; 3]);
        assert_eq!(from(4, 0.0), [0, 90, 0]);
        assert_eq!(from(4, 1.0), [255, 255, 255]);
        assert_eq!(from(1, 1.0), [255, 90, 0]);
        assert_eq!(from(5, 0.5), [100, 95, 0]);
    }

    /// "Colour over" (mode 1): where B's value is low A's colour shows through, and B's colours
    /// take over as it rises, like flowers on foliage.
    #[test]
    fn colour_over_keeps_the_colour_underneath() {
        let t = Tables::fallback();
        let green = [0, 107, 0];
        let flowers = ColorMap {
            mode: 4,
            word: 0,
            colors: [[0, 0, 0], [237, 54, 174], [255, 123, 222]],
        };
        let over = Combination {
            mode: 1,
            color: 1,
            bump: 0,
            alpha: 0,
        };
        let mix = |vb: f64| {
            let mut acc = Sample {
                color: green,
                value: 0.5,
                gradient: [0.0; 3],
            };
            let b = Sample {
                color: [9, 9, 9],
                value: vb,
                gradient: [0.0; 3],
            };
            combine(
                &mut acc,
                &b,
                [&flowers, &flowers],
                &over,
                &Env::default(),
                &t,
                [0.0; 3],
            );
            acc.color
        };
        assert_eq!(mix(0.0), green, "no flower: the foliage shows");
        assert_eq!(mix(0.5), [237, 54, 174]);
        assert_eq!(mix(1.0), [255, 123, 222]);
    }

    #[test]
    fn colours_merge_like_bryce() {
        let (a, b) = ([200, 100, 50], [100, 200, 250]);
        assert_eq!(merge_colors(a, b, 0.0, 0.0, 0, 0.0), a);
        assert_eq!(merge_colors(a, b, 0.0, 0.0, 2, 0.0), [150, 150, 150]);
        assert_eq!(merge_colors(a, b, 0.0, 0.0, 6, 0.0), [255, 255, 255]);
        assert_eq!(merge_colors(a, b, 0.0, 0.0, 18, 0.0), [100, 100, 200]);
        assert_eq!(merge_colors(a, b, 0.2, 0.8, 4, 0.0), b);
        assert_eq!(merge_colors(a, b, 0.2, 0.8, 5, 0.0), a);
        assert_eq!(merge_colors(a, b, 0.0, 0.0, 9, 0.5), [150, 150, 150]);
    }

    #[test]
    fn hls_round_trips() {
        for c in [[255, 0, 0], [10, 200, 90], [128, 128, 128], [0, 0, 0]] {
            let back = hls_to_rgb(rgb_to_hls(c));
            assert!(
                c.iter().zip(back).all(|(&x, y)| x.abs_diff(y) <= 3),
                "{c:?} {back:?}"
            );
        }
    }

    /// A one-component texture: RND Continuous through a clip filter and a spline map.
    fn simple() -> Texture {
        let c = Component {
            outputs: OUT_COLOR | OUT_ALPHA,
            noise: Noise {
                kernel: 6,
                dims: 1,
                mode: 0,
                detail: 2,
            },
            scales: [10.0; 3],
            filter: flat(7, 1.0, 0.0),
            map: ColorMap {
                mode: 4,
                word: 0,
                colors: [[0, 0, 0], [255, 0, 0], [255, 255, 255]],
            },
            stored_matrix: [f64::NAN; 9],
            ..Default::default()
        };
        Texture {
            outputs: OUT_COLOR | OUT_ALPHA,
            components: vec![c],
            finish: 6,
            ..Default::default()
        }
    }

    #[test]
    fn a_simple_texture_maps_its_value_to_colour() {
        let t = Tables::fallback();
        let tex = TextureEval::new(&simple());
        assert!(tex.is_exact());
        let e = Env::default();
        for s in 0..100 {
            let p = [f64::from(s) * 0.013, 0.37, 0.0];
            let out = tex.sample(&t, p, &e);
            assert!((0.0..=1.0).contains(&out.value));
            let want = gradient3(&simple().components[0].map.colors, out.value, smooth);
            assert_eq!(out.color, want);
        }
    }

    #[test]
    fn a_later_component_without_a_bump_setting_reads_the_surface_normal() {
        // Two components combined by taking B's slope, finished from the slope (mode 4).
        let mut tex = Texture {
            outputs: OUT_COLOR | OUT_ALPHA,
            finish: 4,
            ..Default::default()
        };
        tex.components = vec![Component::default(), Component::default()];
        tex.combine[0] = Combination {
            mode: 4,
            color: 0,
            bump: 1,
            alpha: 0,
        };
        let env = Env {
            normal: [0.0, 1.0, 0.0],
            ..Default::default()
        };
        let s = TextureEval::new(&tex).sample(&Tables::fallback(), [0.3, 0.2, 0.1], &env);
        assert!((s.value - 2.5 / 3.0).abs() < 1e-9, "{}", s.value);
        // Off a surface there's nothing there.
        let flat =
            TextureEval::new(&tex).sample(&Tables::fallback(), [0.3, 0.2, 0.1], &Env::default());
        assert!((flat.value - 0.5).abs() < 1e-9, "{}", flat.value);
    }

    #[test]
    fn a_warp_moves_the_point_before_the_components_read_it() {
        let t = Tables::fallback();
        let values = |texture: &Texture| -> Vec<f64> {
            let eval = TextureEval::new(texture);
            (0..20)
                .map(|s| {
                    let p = [f64::from(s) * 0.013, 0.37, 0.1];
                    eval.sample(&t, p, &Env::default()).value
                })
                .collect()
        };
        let plain = simple();
        let mut warped = simple();
        warped.warp.noise = Noise {
            kernel: 6,
            dims: 2,
            mode: 0,
            detail: 1,
        };
        warped.warp.scales = [8; 3];
        warped.warp.stored_matrix = warped.warp.matrix();
        assert_eq!(values(&warped), values(&plain), "no amplitude, no warp");
        warped.warp.amplitude = 300;
        assert_ne!(values(&warped), values(&plain));
        let mut no_kernel = warped.clone();
        no_kernel.warp.noise.kernel = 0;
        assert_eq!(values(&no_kernel), values(&plain));
        // A kernel with no amplitude, under a bump: the neighbours are all the origin, so
        // the gradient is the same along every axis.
        let mut unplaced = warped.clone();
        unplaced.warp.amplitude = 0;
        unplaced.components[0].outputs |= OUT_BUMP;
        unplaced.components[0].bump_setting = 1;
        let g = TextureEval::new(&unplaced)
            .sample(&t, [0.11, 0.37, 0.1], &Env::default())
            .gradient;
        assert!(g[0] != 0.0 && g[0] == g[1] && g[1] == g[2], "{g:?}");
        assert!(TextureEval::new(&unplaced).history_bound());
        assert!(!TextureEval::new(&warped).history_bound());
        // With a bump the warp turns the point itself between axes, not what its noise left.
        let mut bumped = warped.clone();
        bumped.components[0].outputs |= OUT_BUMP;
        bumped.components[0].bump_setting = 1;
        assert_ne!(values(&bumped), values(&warped));
    }

    #[test]
    fn colours_change_space_between_maps_that_disagree() {
        let t = Tables::fallback();
        let (green, black) = ([0, 200, 0], [0, 0, 0]);
        let map = |word| ColorMap {
            mode: 0,
            word,
            colors: [black; 3],
        };
        // Averaged with the second map's first colour (black), so the result shows which space
        // the colour so far was in.
        let average = Combination {
            mode: 2,
            color: 1,
            ..Default::default()
        };
        let mix = |before: u32, next: u32| {
            let mut acc = Sample {
                color: green,
                ..Default::default()
            };
            let maps = [&map(before), &map(next)];
            let other = Sample::default();
            combine(
                &mut acc,
                &other,
                maps,
                &average,
                &Env::default(),
                &t,
                [0.0; 3],
            );
            acc.color
        };
        let halved = |c: [u8; 3]| c.map(|v| v / 2);
        assert_eq!(mix(0, 0), halved(green));
        assert_eq!(mix(64, 64), halved(green), "the same space: left alone");
        assert_eq!(mix(0, 64), halved(rgb_to_hls(green)));
        assert_eq!(mix(64, 0), halved(hls_to_rgb(green)));
    }

    #[test]
    fn b_as_grey_gives_both_sides_its_value() {
        let t = Tables::fallback();
        let mut acc = Sample {
            color: [10, 20, 30],
            value: 0.3,
            ..Default::default()
        };
        let other = Sample {
            value: 0.9,
            ..Default::default()
        };
        // Sub-mode 3 gives A the value of B before the comparison, and ties go to A: A's
        // colour shows whether the higher or the lower value is asked for.
        let lower = Combination {
            mode: 5,
            color: 3,
            ..Default::default()
        };
        let higher = Combination { mode: 4, ..lower };
        let m = ColorMap::default();
        for c in [lower, higher] {
            let mut a = acc;
            combine(&mut a, &other, [&m, &m], &c, &Env::default(), &t, [0.0; 3]);
            assert_eq!((a.color, a.value), ([10, 20, 30], 0.9), "mode {}", c.mode);
        }
        // Without it the higher value's side shows.
        let plain = Combination {
            mode: 4,
            color: 2,
            ..Default::default()
        };
        combine(
            &mut acc,
            &other,
            [&m, &m],
            &plain,
            &Env::default(),
            &t,
            [0.0; 3],
        );
        assert_eq!(acc.color, m.colors[0]);
    }

    #[test]
    fn combining_values() {
        let t = Tables::fallback();
        let e = Env::default();
        let mut acc = Sample {
            value: 0.8,
            ..Default::default()
        };
        let other = Sample {
            value: 0.2,
            ..Default::default()
        };
        let m = ColorMap::default();
        let run = |acc: &mut Sample, mode, alpha| {
            let c = Combination {
                mode,
                alpha,
                ..Default::default()
            };
            combine(acc, &other, [&m, &m], &c, &e, &t, [0.0; 3]);
            acc.value
        };
        assert!((run(&mut acc.clone(), 2, 0) - 0.5).abs() < 1e-12);
        assert!((run(&mut acc.clone(), 3, 0) - 0.16).abs() < 1e-12);
        assert_eq!(run(&mut acc.clone(), 5, 0), 0.2);
        assert_eq!(run(&mut acc.clone(), 3, 7), 0.8);
        assert_eq!(run(&mut acc.clone(), 3, 6), 0.2);
        assert!((run(&mut acc, 18, 0) - 0.6).abs() < 1e-12);
    }

    #[test]
    fn finishing_maps_the_value() {
        let t = Tables::fallback();
        let mut tex = simple();
        tex.components[0].outputs = OUT_ALPHA;
        tex.finish = 5;
        tex.final_map = ColorMap {
            mode: 5,
            word: 0,
            colors: [[0, 0, 0], [0, 0, 250], [0, 0, 0]],
        };
        let eval = TextureEval::new(&tex);
        let out = eval.sample(&Tables::fallback(), [0.3, 0.6, 0.0], &Env::default());
        assert_eq!(out.color, [0, 0, (out.value * 250.0) as u8]);
        let _ = t;
    }

    #[test]
    fn preview_points_span_a_fifth() {
        let (p, e) = preview_point(0, 0, 96);
        assert_eq!(p, [0.0, 0.2, 0.0]);
        assert_eq!((e.altitude, e.slope, e.orientation), (1.0, 0.0, 1.0));
        let (p, _) = preview_point(48, 48, 96);
        assert_eq!(p, [0.1, 0.1, 0.0]);
    }

    /// A texture whose colour comes straight from a map of its value.
    fn mapped(mode: u32, t: f64, env: &Env) -> [u8; 3] {
        let m = ColorMap {
            mode,
            word: 0,
            colors: [[0, 0, 0], [100, 110, 120], [200, 210, 220]],
        };
        map_color(
            &m,
            m.colors[0],
            t,
            env,
            &Tables::fallback(),
            [0.3, 0.6, 0.9],
        )
    }

    #[test]
    fn colour_maps_follow_their_shapes() {
        let env = Env::default();
        assert_eq!(mapped(0, 0.7, &env), [0, 0, 0]);
        assert_eq!(mapped(99, 0.7, &env), [0, 0, 0]);
        // Past 255 the channel keeps the low byte.
        assert_eq!(mapped(1, 2.0, &env), [254, 0, 0]);
        assert_eq!(mapped(6, 0.25, &env), [50, 55, 60]);
        // Banded starts halfway to each of the other colours.
        assert_eq!(mapped(9, 0.0, &env), [100, 107, 115]);
        assert_eq!(mapped(11, 0.0, &env), [127, 127, 127]);
        // A quarter in, green's wave is at its trough and the others at zero.
        assert_eq!(mapped(12, 0.25, &env), [50, 0, 59]);
        // Earth's sea, whatever the colours.
        assert_eq!(mapped(8, 0.1, &env), [8, 48, 110]);
        let high = Env {
            altitude: 2.0,
            ..Default::default()
        };
        assert_eq!(mapped(13, 0.5, &high), WHITE);
        assert_eq!(mapped(14, 0.5, &high), WHITE);
        for mode in 0..=16 {
            for t in [-3.0, 0.0, 0.4, 1.0, 7.0, f64::NAN] {
                mapped(mode, t, &env);
            }
        }
    }

    #[test]
    fn a_falling_channel_rounds_towards_its_start() {
        assert_eq!(blend([10, 10, 10], [0, 0, 20], 0.55), [5, 5, 15]);
    }

    #[test]
    fn bumps_merge_by_the_combination_mode() {
        let merge = |mode, va, vb| {
            let mut a = [0.5, -0.5, 0.75];
            merge_gradients(&mut a, [0.25, -0.75, 0.75], va, vb, mode, 0.5);
            a
        };
        assert_eq!(merge(0, 0.0, 1.0), [0.5, -0.5, 0.75]);
        assert_eq!(merge(2, 0.0, 1.0), [0.375, -0.625, 0.75]);
        assert_eq!(merge(4, 0.0, 1.0), [0.25, -0.75, 0.75]);
        assert_eq!(merge(5, 0.0, 1.0), [0.5, -0.5, 0.75]);
        assert_eq!(merge(6, 0.0, 1.0), [0.75, -1.0, 1.0]);
        assert_eq!(merge(7, 0.0, 1.0), [0.25, 0.25, 0.0]);
        assert_eq!(merge(8, 0.0, 1.0), [0.375, -0.625, 0.75]);
    }

    #[test]
    fn a_slope_draws_as_a_normal_colour() {
        assert_eq!(normal_color([0.0; 3]), [128; 3]);
        let [r, g, b] = normal_color([1.0, -1.0, 0.0]);
        assert!(r > 200 && g < 60 && b == 128, "{r} {g} {b}");
    }
}
