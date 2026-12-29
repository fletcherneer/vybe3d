//! How alike two pictures are, as numbers. The definition is in `docs/testing.md`: change them
//! together, and raise [`VERSION`] so scores from different formulas are never compared.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use vybe_render::Image;

/// The formula's version, stored with every run and baseline.
pub const VERSION: u32 = 1;

/// The mean colour difference (CIE ΔE) that scores zero for colour. About 2.3 is just
/// noticeable; unrelated pictures are typically 30 to 60 apart.
pub const DELTA_E_ZERO: f64 = 50.0;
/// Pictures are cut into about this many blocks across to look for areas that are wrong.
const BLOCKS_ACROSS: u32 = 40;
/// The smallest such block, in pixels.
const MIN_BLOCK: u32 = 4;
/// A block whose average colour is off by up to this (of 255, in its worst channel) is right.
const BLOCK_RIGHT: f64 = 12.0;
/// One that's off by this or more is wrong, with a straight line in between.
const BLOCK_WRONG: f64 = 48.0;
/// The side of the windows structure is compared in, and the step between them.
const WINDOW: u32 = 8;
const WINDOW_STEP: u32 = 4;

/// One render's score. All but the ΔE are per cent, 100 being identical.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Scores {
    /// The headline: the geometric mean of `colour`, `structure` and `area`, so a picture
    /// can't make up for failing one with the others.
    pub score: f64,
    /// 100 less the mean ΔE as a share of [`DELTA_E_ZERO`].
    pub colour: f64,
    /// Mean structural similarity (SSIM) of the brightness: shapes, edges, texture.
    pub structure: f64,
    /// Share of blocks whose average colour is about right: finds what's missing or misplaced.
    pub area: f64,
    /// Mean CIE 1976 colour difference.
    pub delta_e: f64,
    /// 100 less the mean difference per channel as a share of 255: the figure used before this
    /// bench, kept to compare with older notes. It's lenient (unrelated pictures get about 70).
    pub pixel: f64,
}

/// Scores `ours` against `theirs`, looking only where `mask` is true if there is one.
pub fn compare(ours: &Image, theirs: &Image, mask: Option<&[bool]>) -> Result<Scores> {
    ensure!(
        (ours.width, ours.height) == (theirs.width, theirs.height),
        "sizes differ: {}×{} and {}×{}",
        ours.width,
        ours.height,
        theirs.width,
        theirs.height
    );
    let (w, h) = (ours.width, ours.height);
    let count = w as usize * h as usize;
    ensure!(
        ours.rgb.len() == count * 3 && theirs.rgb.len() == count * 3,
        "a picture has the wrong number of pixels"
    );
    ensure!(
        mask.is_none_or(|m| m.len() == count),
        "the mask has the wrong number of pixels"
    );
    let seen = |x: u32, y: u32| mask.is_none_or(|m| m[(y * w + x) as usize]);

    let (mut delta, mut diff, mut n) = (0.0, 0u64, 0u64);
    for y in 0..h {
        for x in (0..w).filter(|&x| seen(x, y)) {
            let (a, b) = (ours.pixel(x, y), theirs.pixel(x, y));
            delta += delta_e(a, b);
            diff += (0..3).map(|c| u64::from(a[c].abs_diff(b[c]))).sum::<u64>();
            n += 1;
        }
    }
    ensure!(n > 0, "nothing to compare");
    let delta_e = delta / n as f64;
    let colour = 100.0 * (1.0 - delta_e / DELTA_E_ZERO).max(0.0);
    let structure = 100.0 * similarity(ours, theirs, &seen).clamp(0.0, 1.0);
    let area = 100.0 * right_blocks(ours, theirs, &seen);
    Ok(Scores {
        score: (colour * structure * area).cbrt(),
        colour,
        structure,
        area,
        delta_e,
        pixel: 100.0 * (1.0 - diff as f64 / (n * 3) as f64 / 255.0),
    })
}

/// Mean SSIM of the brightness over the windows that are wholly seen.
fn similarity(a: &Image, b: &Image, seen: &dyn Fn(u32, u32) -> bool) -> f64 {
    // The usual constants: they keep flat windows from dividing by nothing.
    const C1: f64 = (0.01 * 255.0) * (0.01 * 255.0);
    const C2: f64 = (0.03 * 255.0) * (0.03 * 255.0);
    let luma =
        |p: [u8; 3]| 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]);
    let (ww, wh) = (WINDOW.min(a.width), WINDOW.min(a.height));
    let (mut sum, mut windows) = (0.0, 0u32);
    for top in (0..=a.height - wh).step_by(WINDOW_STEP as usize) {
        for left in (0..=a.width - ww).step_by(WINDOW_STEP as usize) {
            let at = || (top..top + wh).flat_map(|y| (left..left + ww).map(move |x| (x, y)));
            if !at().all(|(x, y)| seen(x, y)) {
                continue;
            }
            let n = f64::from(ww * wh);
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for (x, y) in at() {
                let (p, q) = (luma(a.pixel(x, y)), luma(b.pixel(x, y)));
                sa += p;
                sb += q;
                saa += p * p;
                sbb += q * q;
                sab += p * q;
            }
            let (ma, mb) = (sa / n, sb / n);
            let (va, vb, cov) = (saa / n - ma * ma, sbb / n - mb * mb, sab / n - ma * mb);
            sum += (2.0 * ma * mb + C1) * (2.0 * cov + C2)
                / ((ma * ma + mb * mb + C1) * (va + vb + C2));
            windows += 1;
        }
    }
    // Nothing fits: leave the judgement to the other parts.
    if windows == 0 {
        1.0
    } else {
        sum / f64::from(windows)
    }
}

/// The share of blocks whose average colour is about right. Averaging first forgives grain.
fn right_blocks(a: &Image, b: &Image, seen: &dyn Fn(u32, u32) -> bool) -> f64 {
    let side = (a.width / BLOCKS_ACROSS).max(MIN_BLOCK);
    let (mut right, mut blocks) = (0.0, 0u32);
    for top in (0..a.height).step_by(side as usize) {
        for left in (0..a.width).step_by(side as usize) {
            let (mut sum, mut n) = ([0i64; 3], 0u32);
            for y in top..(top + side).min(a.height) {
                for x in (left..(left + side).min(a.width)).filter(|&x| seen(x, y)) {
                    let (p, q) = (a.pixel(x, y), b.pixel(x, y));
                    for c in 0..3 {
                        sum[c] += i64::from(p[c]) - i64::from(q[c]);
                    }
                    n += 1;
                }
            }
            if n == 0 {
                continue;
            }
            blocks += 1;
            let worst = sum.iter().map(|s| s.abs()).max().unwrap_or(0);
            let off = worst as f64 / f64::from(n);
            right += ((BLOCK_WRONG - off) / (BLOCK_WRONG - BLOCK_RIGHT)).clamp(0.0, 1.0);
        }
    }
    right / f64::from(blocks.max(1))
}

/// CIE 1976 difference between two sRGB colours.
pub fn delta_e(a: [u8; 3], b: [u8; 3]) -> f64 {
    if a == b {
        return 0.0;
    }
    let (p, q) = (lab(a), lab(b));
    (0..3).map(|i| (p[i] - q[i]).powi(2)).sum::<f64>().sqrt()
}

/// sRGB to CIE L*a*b*, D65 white.
fn lab(c: [u8; 3]) -> [f64; 3] {
    let [r, g, b] = c.map(|v| {
        let v = f64::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    let f = |t: f64| {
        if t > 216.0 / 24_389.0 {
            t.cbrt()
        } else {
            (24_389.0 / 27.0 * t + 16.0) / 116.0
        }
    };
    let x = f((0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47);
    let y = f(0.212_672_9 * r + 0.715_152_2 * g + 0.072_175_0 * b);
    let z = f((0.019_333_9 * r + 0.119_192_0 * g + 0.950_304_1 * b) / 1.088_83);
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

/// Where the pictures differ: black where they agree, through orange, to white where the
/// colour is [`DELTA_E_ZERO`] or more apart.
pub fn difference(ours: &Image, theirs: &Image) -> Image {
    let mut out = Image::new(ours.width, ours.height);
    let pairs = ours
        .rgb
        .as_chunks::<3>()
        .0
        .iter()
        .zip(theirs.rgb.as_chunks::<3>().0);
    for (px, (a, b)) in out.rgb.as_chunks_mut::<3>().0.iter_mut().zip(pairs) {
        let t = (delta_e([a[0], a[1], a[2]], [b[0], b[1], b[2]]) / DELTA_E_ZERO).min(1.0);
        let ramp = [2.0 * t, 1.2 * t, 2.0 * t - 1.0];
        for (p, v) in px.iter_mut().zip(ramp) {
            *p = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(f: impl Fn(u32, u32) -> [u8; 3]) -> Image {
        let mut i = Image::new(64, 64);
        for (n, px) in i.rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            px.copy_from_slice(&f(n as u32 % 64, n as u32 / 64));
        }
        i
    }

    fn stripes(x: u32, _: u32) -> [u8; 3] {
        [(x * 37 % 200) as u8, 90, 120]
    }

    #[test]
    fn identical_pictures_score_100_and_opposites_0() {
        let a = picture(stripes);
        let s = compare(&a, &a, None).unwrap();
        for v in [s.score, s.colour, s.structure, s.area, s.pixel] {
            assert!((v - 100.0).abs() < 1e-9, "{s:?}");
        }
        assert_eq!(s.delta_e, 0.0);
        let s = compare(&picture(|_, _| [0; 3]), &picture(|_, _| [255; 3]), None).unwrap();
        assert_eq!((s.score, s.pixel), (0.0, 0.0));
        // Black to white is L* 0 to 100.
        assert!((s.delta_e - 100.0).abs() < 0.1, "{s:?}");
    }

    #[test]
    fn the_order_of_the_pictures_does_not_matter() {
        let (a, b) = (picture(stripes), picture(|x, y| [x as u8, y as u8, 80]));
        let (s, t) = (
            compare(&a, &b, None).unwrap(),
            compare(&b, &a, None).unwrap(),
        );
        assert!((s.score - t.score).abs() < 1e-9);
    }

    #[test]
    fn worse_pictures_score_lower() {
        let a = picture(stripes);
        let off = |d: u8| picture(move |x, y| stripes(x, y).map(|v| v + d));
        let scores: Vec<f64> = [0, 5, 15, 30, 45]
            .map(|d| compare(&off(d), &a, None).unwrap().score)
            .to_vec();
        assert!(scores.is_sorted_by(|a, b| a > b), "{scores:?}");
    }

    #[test]
    fn each_part_catches_its_own_kind_of_mistake() {
        // A missing object: one block in sixteen.
        let flat = picture(|_, _| [40; 3]);
        let dot = picture(|x, y| if x < 16 && y < 16 { [255; 3] } else { [40; 3] });
        let s = compare(&flat, &dot, None).unwrap();
        assert_eq!(s.area, 100.0 * 15.0 / 16.0);
        // The right colours in the wrong pattern.
        let across = picture(|x, _| [if x % 4 < 2 { 90 } else { 110 }; 3]);
        let down = picture(|_, y| [if y % 4 < 2 { 90 } else { 110 }; 3]);
        let s = compare(&across, &down, None).unwrap();
        assert!(
            s.structure < 50.0 && s.area == 100.0 && s.pixel > 95.0,
            "{s:?}"
        );
        // The right brightness in the wrong colour: 60 r ≈ 0.299·200, all but the same luma.
        let red = picture(|_, _| [200, 0, 0]);
        let grey = picture(|_, _| [60; 3]);
        let s = compare(&red, &grey, None).unwrap();
        assert!(s.structure > 99.0 && s.colour == 0.0, "{s:?}");
    }

    #[test]
    fn what_the_mask_hides_does_not_count() {
        let a = picture(|_, _| [40; 3]);
        let b = picture(|x, _| if x < 32 { [40; 3] } else { [250; 3] });
        let mask: Vec<bool> = (0..64 * 64).map(|i| i % 64 < 32).collect();
        assert!(compare(&a, &b, Some(&mask)).unwrap().score > 99.999);
        assert!(compare(&a, &b, None).unwrap().score < 70.0);
    }

    #[test]
    fn bad_input_is_an_error() {
        let a = picture(stripes);
        assert!(compare(&a, &Image::new(32, 64), None).is_err());
        assert!(compare(&Image::new(0, 0), &Image::new(0, 0), None).is_err());
        assert!(compare(&a, &a, Some(&[true])).is_err());
        assert!(compare(&a, &a, Some(&[false; 64 * 64])).is_err());
        let short = Image {
            width: 64,
            height: 64,
            rgb: vec![0; 5],
        };
        assert!(compare(&a, &short, None).is_err());
        // Smaller than one window is fine.
        assert!(
            compare(&Image::new(3, 2), &Image::new(3, 2), None)
                .unwrap()
                .score
                > 99.999
        );
    }

    #[test]
    fn the_difference_picture_is_black_where_they_agree() {
        let d = difference(
            &picture(|_, _| [0; 3]),
            &picture(|x, _| [if x < 32 { 0 } else { 255 }; 3]),
        );
        assert_eq!(d.pixel(0, 0), [0; 3]);
        assert_eq!(d.pixel(63, 0), [255; 3]);
    }
}
