//! Bryce's way of sampling a picture (`docs/formats/shading.md`, "Sampling"): one ray at each
//! pixel's corner, then more along the edges. Its Materials Lab previews go further and start
//! from a coarse grid, filled in only where it changes, so detail between the grid's rays is
//! lost. Ours have to be drawn the same way to be compared with its pictures.

use rayon::prelude::*;

use glam::Vec3;
use vybe_core::camera::Camera;

use crate::{Image, RenderScene, Settings};

/// The side of the first grid's cells, in pixels.
const CELL: usize = 4;
/// Two colours are alike while no channel differs by more than this many levels.
const ALIKE: u8 = 20;
/// Where in a pixel the extra rays of an edge go. The first ray is at its corner, (0, 0).
const EXTRA: [(f32, f32); 7] = [
    (0.5, 0.0),
    (0.25, 0.25),
    (0.75, 0.25),
    (0.0, 0.5),
    (0.5, 0.5),
    (0.25, 0.75),
    (0.75, 0.75),
];

/// Rows rendered between one report of progress and the next.
const BAND: usize = 16;

/// The colour (0..1) seen at a point of a `width` × `height` picture, in pixels.
fn view<'a>(
    scene: &'a RenderScene,
    camera: &'a Camera,
    (width, height): (u32, u32),
    settings: &'a Settings,
) -> impl Fn(f32, f32) -> Vec3 + Sync + 'a {
    let aspect = width as f32 / height.max(1) as f32;
    move |x, y| {
        let ndc_x = x / width.max(1) as f32 * 2.0 - 1.0;
        let ndc_y = 1.0 - y / height.max(1) as f32 * 2.0;
        let (o, d) = camera.ray(ndc_x, ndc_y, aspect);
        scene.primary(o, d, settings).clamp(Vec3::ZERO, Vec3::ONE)
    }
}

/// A Materials Lab preview of `scene`, drawn as Bryce draws it. [`Settings::samples`] doesn't
/// apply.
pub fn render_preview(
    scene: &RenderScene,
    camera: &Camera,
    size: (u32, u32),
    settings: &Settings,
) -> Image {
    draw(
        (size.0 as usize, size.1 as usize),
        view(scene, camera, size, settings),
    )
}

/// A scene rendered as Bryce renders to disk: every pixel, then the edges if `edges`.
/// `drawn` is shown the picture as it fills in. [`Settings::samples`] doesn't apply.
pub fn render_disk(
    scene: &RenderScene,
    camera: &Camera,
    size: (u32, u32),
    settings: &Settings,
    edges: bool,
    drawn: impl FnMut(&Image),
) -> Image {
    every_pixel(
        (size.0 as usize, size.1 as usize),
        view(scene, camera, size, settings),
        edges,
        drawn,
    )
}

fn every_pixel(
    (width, height): (usize, usize),
    sample: impl Fn(f32, f32) -> Vec3 + Sync,
    edges: bool,
    mut drawn: impl FnMut(&Image),
) -> Image {
    let mut image = Image::new(width as u32, height as u32);
    if width == 0 || height == 0 {
        return image;
    }
    let mut first = vec![[0; 3]; width * height];
    for (band, rows) in first.chunks_mut(width * BAND).enumerate() {
        let top = band * BAND;
        rows.par_iter_mut().enumerate().for_each(|(i, pixel)| {
            *pixel = levels(sample((i % width) as f32, (top + i / width) as f32));
        });
        let at = top * width * 3;
        image.rgb[at..at + rows.len() * 3].copy_from_slice(rows.as_flattened());
        drawn(&image);
    }
    if !edges {
        return image;
    }
    for top in (0..height).step_by(BAND) {
        let end = (top + BAND).min(height);
        let rows = &mut image.rgb[top * width * 3..end * width * 3];
        rows.par_chunks_mut(3).enumerate().for_each(|(i, pixel)| {
            let at = (i % width, top + i / width);
            pixel.copy_from_slice(&smoothed(&first, (width, height), at, &sample));
        });
        drawn(&image);
    }
    image
}

/// The second pass for the pixel at (`x`, `y`): where the first pass's colours there change,
/// the average of eight rays.
fn smoothed(
    first: &[[u8; 3]],
    (width, height): (usize, usize),
    (x, y): (usize, usize),
    mut sample: impl FnMut(f32, f32) -> Vec3,
) -> [u8; 3] {
    let i = y * width + x;
    // The last row and column have nothing beyond them to be an edge against.
    if x + 1 >= width || y + 1 >= height {
        return first[i];
    }
    let all = [
        first[i],
        first[i + 1],
        first[i + width],
        first[i + width + 1],
    ];
    if !(0..4).any(|a| (a + 1..4).any(|b| differ(all[a], all[b]))) {
        return first[i];
    }
    let start = Vec3::from_array(first[i].map(|v| f32::from(v) / 255.0));
    let sum = EXTRA.iter().fold(start, |sum, &(dx, dy)| {
        sum + sample(x as f32 + dx, y as f32 + dy)
    });
    levels(sum / (EXTRA.len() + 1) as f32)
}

/// Bryce cuts colours down to whole levels, it doesn't round them.
fn levels(c: Vec3) -> [u8; 3] {
    c.to_array().map(|v| (v * 255.0) as u8)
}

fn differ(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).any(|(&a, b)| a.abs_diff(b) > ALIKE)
}

/// `a` towards `b` by `t` 256ths.
fn mix(a: [u8; 3], b: [u8; 3], t: usize) -> [u8; 3] {
    std::array::from_fn(|i| {
        let (a, b) = (i32::from(a[i]), i32::from(b[i]));
        (a + (((b - a) * t as i32) >> 8)) as u8
    })
}

/// The first pass: pixels already given a colour, one past each edge of the picture so that
/// every cell has four corners.
struct Grid<F> {
    width: usize,
    height: usize,
    pixels: Vec<Option<[u8; 3]>>,
    sample: F,
}

impl<F: FnMut(f32, f32) -> Vec3> Grid<F> {
    /// The colour at (`x`, `y`), traced unless it has one already.
    fn at(&mut self, x: usize, y: usize) -> [u8; 3] {
        let i = y * (self.width + 1) + x;
        *self.pixels[i].get_or_insert_with(|| levels((self.sample)(x as f32, y as f32)))
    }

    /// Colours the `side` × `side` cell at (`x`, `y`).
    fn cell(&mut self, x: usize, y: usize, side: usize) {
        if side == 1 {
            self.at(x, y);
            return;
        }
        let (right, bottom) = ((x + side).min(self.width), (y + side).min(self.height));
        // Top left, top right, bottom right, bottom left.
        let c = [
            self.at(x, y),
            self.at(right, y),
            self.at(right, bottom),
            self.at(x, bottom),
        ];
        if (0..4).any(|i| (i + 1..4).any(|j| differ(c[i], c[j]))) {
            let half = side / 2;
            // Clockwise: pixels shared between cells keep what the first one gave them.
            for (dx, dy) in [(0, 0), (half, 0), (half, half), (0, half)] {
                if x + dx < self.width && y + dy < self.height {
                    self.cell(x + dx, y + dy, half);
                }
            }
            return;
        }
        let (w, h) = (right - x, bottom - y);
        for i in 0..w {
            let top = mix(c[0], c[1], (i << 8) / w);
            let low = mix(c[3], c[2], (i << 8) / w);
            for j in 0..h {
                let at = (y + j) * (self.width + 1) + x + i;
                self.pixels[at].get_or_insert_with(|| mix(top, low, (j << 8) / h));
            }
        }
    }
}

/// Draws a picture from `sample`, the colour (0..1) seen at a point in pixels.
fn draw((width, height): (usize, usize), sample: impl FnMut(f32, f32) -> Vec3) -> Image {
    let mut grid = Grid {
        width,
        height,
        pixels: vec![None; (width + 1) * (height + 1)],
        sample,
    };
    for y in (0..height).step_by(CELL) {
        for x in (0..width).step_by(CELL) {
            grid.cell(x, y, CELL);
        }
    }
    let mut first = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            first.push(grid.at(x, y));
        }
    }
    let mut image = Image::new(width as u32, height as u32);
    for (i, pixel) in image.rgb.chunks_mut(3).enumerate() {
        let at = (i % width, i / width);
        pixel.copy_from_slice(&smoothed(&first, (width, height), at, &mut grid.sample));
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The picture drawn from `colour`, and where it was looked at.
    fn traced(side: usize, colour: impl Fn(f32, f32) -> f32) -> (Image, Vec<(f32, f32)>) {
        let mut at = Vec::new();
        let image = draw((side, side), |x, y| {
            at.push((x, y));
            Vec3::splat(colour(x, y))
        });
        (image, at)
    }

    #[test]
    fn an_even_picture_takes_only_the_grids_rays() {
        let (image, at) = traced(8, |_, _| 0.5);
        assert_eq!(at.len(), 9, "the corners of four cells, each once");
        assert!(at.iter().all(|&(x, y)| x % 4.0 == 0.0 && y % 4.0 == 0.0));
        assert!(image.rgb.iter().all(|&v| v == 127), "cut down, not rounded");
    }

    #[test]
    fn a_line_between_the_grids_rays_is_missed() {
        let (image, _) = traced(8, |_, y| if y == 2.0 { 1.0 } else { 0.0 });
        assert!(image.rgb.iter().all(|&v| v == 0));
    }

    #[test]
    fn an_even_slope_is_filled_in_between_its_corners() {
        let (image, at) = traced(4, |x, _| x * 16.0 / 255.0);
        // 64 levels across the cell is more than alike, so it splits; its halves differ by
        // 32 and split again, down to single pixels.
        assert!(at.contains(&(3.0, 3.0)));
        assert_eq!(image.pixel(2, 1), [32; 3]);
        let (image, at) = traced(4, |x, _| x * 4.0 / 255.0);
        assert_eq!(at.len(), 4);
        assert_eq!(image.pixel(2, 1), [8; 3]);
    }

    #[test]
    fn a_pixel_on_an_edge_averages_eight_rays() {
        // Bright right of 2.25 and left of nothing: the pixel at x = 2 is a quarter dark.
        let (image, at) = traced(8, |x, _| if x > 2.0 { 1.0 } else { 0.0 });
        // Its rays at x = 2 (twice) are dark, the six others bright.
        assert_eq!(image.pixel(2, 2), [191; 3]);
        assert_eq!(image.pixel(1, 2), [0; 3]);
        assert_eq!(image.pixel(3, 2), [255; 3]);
        assert!(at.contains(&(2.75, 2.75)));
        assert!(!at.contains(&(1.75, 2.75)), "no extra rays off the edge");
    }

    #[test]
    fn blending_rounds_downwards_both_ways() {
        assert_eq!(mix([0; 3], [255; 3], 128), [127; 3]);
        assert_eq!(mix([255; 3], [0; 3], 128), [127; 3]);
        assert_eq!(mix([10; 3], [13; 3], 85), [10; 3]);
        assert_eq!(mix([13; 3], [10; 3], 85), [12; 3]);
    }

    #[test]
    fn a_size_that_is_not_a_multiple_of_the_cell_is_filled() {
        let (image, at) = traced(6, |_, _| 1.0);
        assert!(image.rgb.iter().all(|&v| v == 255));
        assert!(at.iter().all(|&(x, y)| x <= 6.0 && y <= 6.0));
    }

    #[test]
    fn a_disk_render_traces_every_pixels_corner_then_the_edges() {
        let line = |_: f32, y: f32| Vec3::splat(if y == 2.0 { 1.0 } else { 0.0 });
        let mut shown = 0;
        let plain = every_pixel((8, 20), line, false, |_| shown += 1);
        assert_eq!(shown, 2, "one report for each band of rows");
        assert_eq!(shown, 20usize.div_ceil(BAND));
        assert_eq!(plain.pixel(3, 2), [255; 3], "nothing is missed");
        assert_eq!(plain.pixel(3, 1), [0; 3]);
        // With the edge pass the line's pixel averages in the dark below its corner.
        let edged = every_pixel((8, 20), line, true, |_| {});
        assert_eq!(edged.pixel(3, 2), [63; 3]);
        assert_eq!(
            edged.pixel(7, 2),
            [255; 3],
            "no edge pass in the last column"
        );
    }

    #[test]
    fn an_empty_picture_is_not_traced() {
        let none = |_: f32, _: f32| -> Vec3 { panic!("traced") };
        assert!(every_pixel((0, 5), none, true, |_| {}).rgb.is_empty());
    }
}
