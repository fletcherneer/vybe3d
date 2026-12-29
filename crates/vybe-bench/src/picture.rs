//! Reading and writing picture files.

use std::path::Path;

use anyhow::{Context, Result};
use image::ImageEncoder;
use vybe_formats::preview::Preview;
use vybe_render::Image;

/// Reads a PNG or BMP.
pub fn read(path: &Path) -> Result<Image> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let img = image::load_from_memory(&data)
        .with_context(|| format!("{} isn't a PNG or BMP we can read", path.display()))?
        .into_rgb8();
    Ok(Image {
        width: img.width(),
        height: img.height(),
        rgb: img.into_raw(),
    })
}

pub fn write_png(path: &Path, img: &Image) -> Result<()> {
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out).write_image(
        &img.rgb,
        img.width,
        img.height,
        image::ExtendedColorType::Rgb8,
    )?;
    crate::write_whole(path, &out).with_context(|| format!("writing {}", path.display()))
}

/// Half the size, each pixel the average of four.
pub fn halve(img: &Image) -> Image {
    let mut out = Image::new((img.width / 2).max(1), (img.height / 2).max(1));
    let w = out.width;
    for (i, px) in out.rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let (x, y) = (i as u32 % w * 2, i as u32 / w * 2);
        let (x1, y1) = ((x + 1).min(img.width - 1), (y + 1).min(img.height - 1));
        let four = [(x, y), (x1, y), (x, y1), (x1, y1)].map(|(x, y)| img.pixel(x, y));
        for (c, p) in px.iter_mut().enumerate() {
            *p = (four.iter().map(|v| u32::from(v[c])).sum::<u32>() / 4) as u8;
        }
    }
    out
}

/// Whether every pixel is the same: a render that never happened.
pub fn blank(img: &Image) -> bool {
    img.rgb
        .as_chunks::<3>()
        .0
        .iter()
        .all(|p| p == &img.rgb[..3])
}

pub fn from_preview(p: &Preview) -> Image {
    Image {
        width: p.width as u32,
        height: p.height as u32,
        rgb: p.rgb.as_flattened().to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_png_comes_back_the_same_and_junk_is_an_error() {
        let dir = std::env::temp_dir().join(format!("vybe-bench-picture-{}", std::process::id()));
        let img = Image {
            width: 2,
            height: 1,
            rgb: vec![1, 2, 3, 250, 0, 9],
        };
        write_png(&dir.join("a.png"), &img).unwrap();
        assert_eq!(read(&dir.join("a.png")).unwrap(), img);
        for junk in [&b""[..], b"BMxxxx", b"\x89PNG\r\n\x1a\n...."] {
            std::fs::write(dir.join("b.bmp"), junk).unwrap();
            assert!(read(&dir.join("b.bmp")).is_err());
        }
        assert!(read(&dir.join("missing.png")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn halving_averages_and_blank_is_one_colour() {
        let img = Image {
            width: 2,
            height: 2,
            rgb: [[0; 3], [100; 3], [100; 3], [200; 3]].concat(),
        };
        assert_eq!(halve(&img).rgb, [100; 3]);
        assert_eq!(halve(&Image::new(1, 1)).rgb, [0; 3]);
        assert!(!blank(&img));
        assert!(blank(&Image::new(4, 4)));
    }
}
