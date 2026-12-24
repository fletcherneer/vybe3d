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
}

/// Phase amplitudes are stored ×10.
const PHASE_AMPLITUDE: f64 = 0.1;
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
        Self {
            texture: texture.clone(),
            components,
        }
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
        let pa = mul(&a.matrix, p);
        eval_component(tables, a, p, env, &mut out);
        if a.c.outputs & OUT_COLOR != 0 {
            out.color = map_color(&a.c.map, a.c.map.colors[0], out.value, env, tables, pa);
        }
        for (i, comb) in t.combine.iter().enumerate() {
            let Some(next) = self.components.get(i + 1) else {
                break;
            };
            let mut other = Sample::default();
            eval_component(tables, next, p, env, &mut other);
            combine(&mut out, &other, &next.c.map, comb, env, tables, pa);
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
fn eval_component(tables: &Tables, pc: &Prepared, p: [f64; 3], env: &Env, out: &mut Sample) {
    let c = &pc.c;
    let (dims, mode, detail) = (c.noise.dims, c.noise.mode, c.noise.detail);
    let value_at = |q: [f64; 3]| {
        let q = match pc.phase {
            Some((k, ref m, amp)) => displace(tables, k, m, amp, &c.phase, q),
            None => q,
        };
        filter(
            noise::octaves(tables, pc.kernel, q, dims, mode, detail),
            &c.filter,
            env,
        )
    };
    let q = mul(&pc.matrix, p);
    out.value = value_at(q);
    if c.bump_setting != 0 && c.outputs & OUT_BUMP != 0 {
        let m = &pc.matrix;
        let g: [f64; 3] = std::array::from_fn(|axis| {
            let back = [
                q[0] - m[axis] * -BUMP_STEP,
                q[1] - m[3 + axis] * -BUMP_STEP,
                q[2] - m[6 + axis] * -BUMP_STEP,
            ];
            value_at(back) - out.value
        });
        let len = (0.5 / f64::from(detail + 1) + g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
        out.gradient = g.map(|v| v / len);
    }
}

/// The phase: moves each axis by the phase noise of a rotated copy of the point (@0x5a5830).
fn displace(
    tables: &Tables,
    k: Option<Kernel>,
    m: &[f64; 9],
    amp: f64,
    n: &vybe_formats::texture::Noise,
    mut q: [f64; 3],
) -> [f64; 3] {
    if k.is_none() {
        return q;
    }
    let r = mul(m, q);
    let f = |s: [f64; 3]| noise::octaves(tables, k, s, n.dims, n.mode, n.detail);
    q[0] += f(r) * amp;
    if n.dims >= 1 {
        q[1] += f([r[1], r[2], r[0]]) * amp;
    }
    if n.dims >= 2 {
        q[2] += f([r[2], r[0], r[1]]) * amp;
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
    std::array::from_fn(|i| (f64::from(a[i]) + (f64::from(b[i]) - f64::from(a[i])) * t) as u8)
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

/// Maps a value to a colour (@0x5a4d60). `p` is component A's noise-space point (for the
/// noise-driven maps).
///
/// Every map starts from a `base` colour in place of the map's first colour: normally that
/// first colour itself, but "colour over" combinations pass the colour underneath (@0x5a7180),
/// so B's map runs from A's colour to B's own colours.
fn map_color(
    m: &ColorMap,
    base: [u8; 3],
    t: f64,
    env: &Env,
    tables: &Tables,
    p: [f64; 3],
) -> [u8; 3] {
    let c = &[base, m.colors[1], m.colors[2]];
    let byte = |v: f64| (v * 255.0).clamp(0.0, 255.0) as u8;
    match m.mode {
        0 => c[0],
        1 => [byte(t), c[0][1], c[0][2]],
        2 => [c[0][0], byte(t), c[0][2]],
        3 => [c[0][0], c[0][1], byte(t)],
        5 => blend(c[0], c[1], t),
        6 => gradient3(c, t, |u| u),
        // 13 Altitude and 15 Slope take the surface's value instead of the texture's.
        13 => gradient3(c, env.altitude, smooth),
        15 => gradient3(c, env.slope, smooth),
        16 => gradient3(c, env.orientation, smooth),
        10 => {
            // Perturbed: fractal noise moves t before the 3-colour gradient.
            let n = noise::kernel(9).map_or(0.5, |k| k(tables, p, 2));
            gradient3(c, clamp01(n - 0.5 + t), |u| u)
        }
        // 4 Spline, and the maps not reproduced yet (7–9, 11, 12, 14).
        _ => gradient3(c, t, smooth),
    }
}

/// True when `map_color` reproduces Bryce's colour map `mode`.
fn map_is_exact(mode: u32) -> bool {
    mode <= 6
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

/// Merges the next component into the result (@0x5a7180).
fn combine(
    acc: &mut Sample,
    other: &Sample,
    map: &ColorMap,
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
    if c.color >= 1 {
        // Mode 1 ("colour over") maps B's value from A's colour; the others from B's first colour.
        let base = if c.mode == 1 && c.color == 1 {
            acc.color
        } else {
            map.colors[0]
        };
        let mapped = map_color(map, base, vb, env, tables, pa);
        acc.color = match (c.color, c.mode) {
            (1, 1) | (6, _) => mapped,
            (2, _) => {
                let g = (clamp01(va) * 255.0) as u8;
                merge_colors([g; 3], mapped, va, vb, c.mode, factor)
            }
            (3, _) => {
                let g = (clamp01(vb) * 255.0) as u8;
                merge_colors(acc.color, [g; 3], va, vb, c.mode, factor)
            }
            _ => merge_colors(acc.color, mapped, va, vb, c.mode, factor),
        };
    }
    if c.bump >= 1 {
        let gb = match c.bump {
            3 => [vb; 3],
            _ => other.gradient,
        };
        acc.gradient = match c.bump {
            6 => other.gradient,
            2 => std::array::from_fn(|i| va + gb[i]),
            _ => std::array::from_fn(|i| acc.gradient[i] + gb[i]),
        };
    }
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
                let len = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2] + 0.005).sqrt();
                out.color = g.map(|v| (128.0 - 127.0 * v / len).clamp(0.0, 255.0) as u8);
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
            combine(&mut acc, &b, &flowers, &over, &Env::default(), &t, [0.0; 3]);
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
            combine(acc, &other, &m, &c, &e, &t, [0.0; 3]);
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
}
