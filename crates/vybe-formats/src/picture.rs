//! Picture textures: a `CPictTexture` wraps a 2D image (`C3dCImage`) in the same mapping block
//! as a procedural texture. Layout: `docs/formats/texture.md`, "Picture textures".

use std::sync::Arc;

use vybe_ccmf::{CcmfFile, Resource};

use crate::preview::Preview;
use crate::reader::Payload;
use crate::{Error, Result};

/// `CPictTexture` payload length.
const LEN: usize = 0x27c;
const BASE: usize = 0x108;
const MAPPING: usize = 0x10c;
const FLAGS: usize = 0x110;
const SCALE: usize = 0x114;
const OFFSET: usize = 0x12c;
const TAIL: usize = 0x1f4;
const IMAGE_ID: usize = 0x1f8;
/// The first word of an image's header entry, and the header's length used here.
const HEADER_TAG: &[u8] = b"imgeiv32";
const HEADER_LEN: usize = 0x18;
/// Images larger than this many pixels are refused (the CD's largest is 1024 × 1024).
const MAX_PIXELS: usize = 4096 * 4096;

/// A picture texture's mapping, and which image it shows.
#[derive(Debug, Clone, PartialEq)]
pub struct PictureTexture {
    pub name: String,
    /// Mapping mode, as in a procedural texture.
    pub mapping: u32,
    /// Whether every other repeat is turned over, as a procedural texture's can be.
    pub mirrored: bool,
    /// Per-axis scale, as in a procedural texture.
    pub scale: [f64; 3],
    /// Shift in images, after the scale.
    pub offset: [f64; 3],
    /// Resource id of the `C3dCImage`.
    pub image: u32,
}

/// A picture texture with its image.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub texture: PictureTexture,
    /// Red, green, blue and (in `mask`) alpha.
    pub image: Arc<Preview>,
}

impl Picture {
    /// The colour and alpha at (`u`, `v`) in images: the picture repeats every 1, `v` runs
    /// upwards, and the four nearest pixels are blended as Bryce's sampler (@0x5c77f0) does
    /// it: across, then down, each step cut to whole levels.
    pub fn sample(&self, u: f64, v: f64) -> [f64; 4] {
        let (texel, fx, fy) = self.locate(u, v);
        let mix = |a: [u8; 4], b: [u8; 4], t: f64| -> [u8; 4] {
            std::array::from_fn(|i| {
                let step = ((f64::from(b[i]) - f64::from(a[i])) * t) as i32;
                (i32::from(a[i]) + step) as u8
            })
        };
        let top = mix(texel(0, 0), texel(1, 0), fx);
        let low = mix(texel(0, 1), texel(1, 1), fx);
        mix(top, low, fy).map(|c| f64::from(c) / 255.0)
    }

    /// The slope a bump channel gets at (`u`, `v`): how much the alpha falls from the pixel
    /// there to the next one across, and rises to the next one down. Not blended.
    pub fn slope(&self, u: f64, v: f64) -> [f64; 2] {
        let (texel, ..) = self.locate(u, v);
        let [here, across, down] = [texel(0, 0), texel(1, 0), texel(0, 1)].map(|p| f64::from(p[3]));
        [(here - across) / 255.0, (down - here) / 255.0]
    }

    /// The pixels around (`u`, `v`), by how far right and down of the one it falls in, and how
    /// far into that one it is.
    fn locate(&self, u: f64, v: f64) -> (impl Fn(usize, usize) -> [u8; 4] + '_, f64, f64) {
        let (w, h) = (self.image.width, self.image.height);
        let finite = |x: f64| if x.is_finite() { x } else { 0.0 };
        let x = finite(u).rem_euclid(1.0) * w as f64;
        let y = finite(1.0 - v).rem_euclid(1.0) * h as f64;
        let texel = move |dx: usize, dy: usize| {
            let i = (y as usize + dy) % h * w + (x as usize + dx) % w;
            let [r, g, b] = self.image.rgb[i];
            [r, g, b, self.image.mask[i]]
        };
        (texel, x.fract(), y.fract())
    }
}

impl PictureTexture {
    pub fn decode(data: &[u8]) -> Result<Self> {
        let p = Payload::new("CPictTexture", data, LEN)?;
        p.expect_version(BASE, &[1])?;
        p.expect_version(TAIL, &[1])?;
        Ok(Self {
            name: p.object_name(),
            mapping: p.u32(MAPPING),
            mirrored: p.u32(FLAGS) & 1 != 0,
            scale: p.vec3d(SCALE),
            offset: p.vec3d(OFFSET),
            image: p.u32(IMAGE_ID),
        })
    }
}

/// The picture texture stored as resource `r` of `file`, with its image. `None` when the image
/// is missing or damaged, so that the rest of the file still opens.
pub(crate) fn load(
    file: &CcmfFile,
    resources: &[Resource],
    r: &Resource,
) -> Result<Option<Picture>> {
    let texture = PictureTexture::decode(&file.resource_data(r)?)?;
    let Some(image) = resources
        .iter()
        .find(|i| i.type_name == "C3dCImage" && i.id == texture.image)
    else {
        return Ok(None);
    };
    let image = decode_image(&file.resource_data(image)?, &file.entry(image.aux_entry)?);
    Ok(image.ok().map(|image| Picture {
        texture,
        image: Arc::new(image),
    }))
}

/// The resource id of the moon's picture in `moonimage.dat` (the file's other picture is a
/// joke one).
const MOON_IMAGE: u32 = 0x44c;

/// The picture Bryce shows on the moon, from its `moonimage.dat`.
pub fn moon_image(file: &CcmfFile) -> Result<Preview> {
    let missing = Error::Preview("no moon picture");
    let resources = file.resources()?;
    let Some(r) = resources.iter().find(|r| r.id == MOON_IMAGE) else {
        return Err(missing);
    };
    decode_image(&file.resource_data(r)?, &file.entry(r.aux_entry)?)
}

/// Decodes a `C3dCImage`: `header` is the resource's second entry (always big-endian), `data`
/// its payload, an `rle2` stream like the previews'. The preview's mask is the alpha channel.
pub fn decode_image(data: &[u8], header: &[u8]) -> Result<Preview> {
    let bad = Error::Preview("bad image header");
    if header.len() < HEADER_LEN || !header.starts_with(HEADER_TAG) {
        return Err(bad);
    }
    let word = |o: usize| {
        u32::from_be_bytes([header[o], header[o + 1], header[o + 2], header[o + 3]]) as usize
    };
    let (channels, width, row, height) = (word(0x08), word(0x0c), word(0x10), word(0x14));
    let pixels = width
        .checked_mul(height)
        .filter(|&n| n > 0 && n <= MAX_PIXELS);
    if channels != 4 || pixels.is_none() || row != width.saturating_mul(4) {
        return Err(bad);
    }
    Preview::decode(data, (width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(channels: u32, width: u32, row: u32, height: u32) -> Vec<u8> {
        let mut h = HEADER_TAG.to_vec();
        for v in [channels, width, row, height] {
            h.extend_from_slice(&v.to_be_bytes());
        }
        h
    }

    /// A 2 × 1 image: alpha 255 and 0, red 10 and 20, green = red + 1, blue = red + 2.
    fn stream() -> Vec<u8> {
        let mut d = b"rle2".to_vec();
        d.resize(0x40, 0);
        d.extend_from_slice(&[0x82, 255, 0, 0x82, 10, 20, 2, 1, 2, 2]);
        d
    }

    #[test]
    fn images_take_their_size_from_the_header() {
        let i = decode_image(&stream(), &header(4, 2, 8, 1)).unwrap();
        assert_eq!((i.width, i.height), (2, 1));
        assert_eq!(i.rgb, [[10, 11, 12], [20, 21, 22]]);
        assert_eq!(i.mask, [255, 0]);
    }

    #[test]
    fn bad_images_are_errors() {
        for h in [
            header(3, 2, 8, 1),
            header(4, 0, 0, 1),
            header(4, 2, 6, 1),
            header(4, 3, 12, 1),
            header(4, u32::MAX, 8, u32::MAX),
            header(4, 2, 8, 1)[..0x17].to_vec(),
            b"nothing".to_vec(),
        ] {
            assert!(decode_image(&stream(), &h).is_err(), "{h:?}");
        }
        assert!(decode_image(b"rle2", &header(4, 2, 8, 1)).is_err());
    }

    #[test]
    fn sampling_repeats_blends_and_runs_v_upwards() {
        let image = Preview {
            width: 2,
            height: 2,
            rgb: vec![[255, 0, 0], [0, 0, 0], [0, 255, 0], [0, 0, 0]],
            mask: vec![255, 0, 255, 0],
        };
        let p = Picture {
            texture: PictureTexture {
                name: String::new(),
                mapping: 2,
                mirrored: false,
                scale: [1.0; 3],
                offset: [0.0; 3],
                image: 1,
            },
            image: Arc::new(image),
        };
        // v just above 0 is the bottom row (green); v = 0.5 starts at the bottom row too.
        assert_eq!(p.sample(0.0, 0.5), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(p.sample(0.0, 1.0), [1.0, 0.0, 0.0, 1.0]);
        // Repeats, negative and non-finite coordinates included.
        assert_eq!(p.sample(3.0, -0.5), p.sample(0.0, 0.5));
        assert_eq!(p.sample(f64::NAN, f64::INFINITY), p.sample(0.0, 0.0));
        // Halfway between two pixels: the step down from 255 is cut to 127 levels, as Bryce does.
        let half = 128.0 / 255.0;
        assert_eq!(p.sample(0.25, 1.0), [half, 0.0, 0.0, half]);
    }

    #[test]
    fn textures_name_their_image_in_either_byte_order() {
        for big in [false, true] {
            let mut d = vec![0u8; LEN];
            let mut put = |o: usize, b: [u8; 4]| {
                let mut b = b;
                if big {
                    b.reverse();
                }
                d[o..o + 4].copy_from_slice(&b);
            };
            put(0, 1u32.to_le_bytes());
            put(BASE, 1u32.to_le_bytes());
            put(MAPPING, 2u32.to_le_bytes());
            put(TAIL, 1u32.to_le_bytes());
            put(IMAGE_ID, 0xc5_u32.to_le_bytes());
            let one = 1.5f64.to_le_bytes();
            let (lo, hi) = (
                [one[0], one[1], one[2], one[3]],
                [one[4], one[5], one[6], one[7]],
            );
            put(SCALE, if big { hi.map(|b| b) } else { lo });
            put(SCALE + 4, if big { lo } else { hi });
            let t = PictureTexture::decode(&d).unwrap();
            assert_eq!(
                (t.mapping, t.image, t.scale[0]),
                (2, 0xc5, 1.5),
                "big={big}"
            );
        }
        assert!(PictureTexture::decode(&[0; 16]).is_err());
    }

    #[test]
    fn a_pictures_slope_comes_from_its_alpha_and_blending_cuts_down() {
        let p = Picture {
            texture: PictureTexture {
                name: String::new(),
                mapping: 1,
                mirrored: false,
                scale: [0.0; 3],
                offset: [0.0; 3],
                image: 1,
            },
            image: Arc::new(Preview {
                width: 2,
                height: 2,
                rgb: vec![[0; 3], [255; 3], [0; 3], [255; 3]],
                mask: vec![200, 50, 210, 0],
            }),
        };
        // The top left pixel: falls 150 to the right, rises 10 downwards.
        assert_eq!(p.slope(0.0, 1.0), [150.0 / 255.0, 10.0 / 255.0]);
        // Halfway to the right: 127 of 255 and 125 of 200 -> 50, not rounded.
        assert_eq!(
            p.sample(0.25, 1.0),
            [127.0 / 255.0, 127.0 / 255.0, 127.0 / 255.0, 125.0 / 255.0]
        );
    }
}
