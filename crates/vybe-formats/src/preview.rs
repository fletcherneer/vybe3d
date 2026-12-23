//! `rle2` preview images: the thumbnails Bryce renders into presets (e.g. `skyprevcimage`).
//! Layout: `docs/formats/preview.md`.

use crate::{Error, Result};

/// Width and height of every preview found on the CD.
pub const WIDTH: usize = 130;
pub const HEIGHT: usize = 86;
const HEADER: usize = 0x40;
const PLANES: usize = 4;

/// A decoded preview: 8-bit sRGB, row-major, top row first.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    pub width: usize,
    pub height: usize,
    /// `width * height` RGB triples.
    pub rgb: Vec<[u8; 3]>,
    /// The first plane, kept as-is: 0/0xff-ish values whose meaning is not known yet.
    pub mask: Vec<u8>,
}

fn err(msg: &'static str) -> Error {
    Error::Preview(msg)
}

/// Decodes the byte-wise run-length stream that follows the header.
/// `n < 0x80`: repeat the next byte `n` times; `n >= 0x80`: copy `n - 0x80` literal bytes.
fn unpack(src: &[u8], want: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(want);
    let mut i = 0;
    while i < src.len() {
        let n = src[i] as usize;
        i += 1;
        if n < 0x80 {
            let &v = src.get(i).ok_or(err("run cut short"))?;
            i += 1;
            out.resize(out.len() + n, v);
        } else {
            let lit = src.get(i..i + (n - 0x80)).ok_or(err("literal cut short"))?;
            i += lit.len();
            out.extend_from_slice(lit);
        }
        if out.len() > want {
            return Err(err("more pixels than a preview holds"));
        }
    }
    if out.len() != want {
        return Err(err("fewer pixels than a preview holds"));
    }
    Ok(out)
}

impl Preview {
    pub fn decode(data: &[u8]) -> Result<Self> {
        if data.len() < HEADER || &data[..4] != b"rle2" {
            return Err(err("not an rle2 image"));
        }
        let n = WIDTH * HEIGHT;
        let px = unpack(&data[HEADER..], n * PLANES)?;
        // Plane 1 is red; planes 2 and 3 are green and blue stored as offsets from red (mod 256).
        let (mask, rest) = px.split_at(n);
        let (r, rest) = rest.split_at(n);
        let (g, b) = rest.split_at(n);
        let rgb = (0..n)
            .map(|i| [r[i], r[i].wrapping_add(g[i]), r[i].wrapping_add(b[i])])
            .collect();
        Ok(Self {
            width: WIDTH,
            height: HEIGHT,
            rgb,
            mask: mask.to_vec(),
        })
    }

    pub fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        self.rgb[y * self.width + x]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(planes: &[u8]) -> Vec<u8> {
        let mut d = b"rle2".to_vec();
        d.resize(HEADER, 0);
        // Literal chunks of up to 0x7f bytes keep the test encoder trivial.
        for c in planes.chunks(0x7f) {
            d.push(0x80 + c.len() as u8);
            d.extend_from_slice(c);
        }
        d
    }

    #[test]
    fn rebuilds_rgb_from_offset_planes() {
        let n = WIDTH * HEIGHT;
        let mut planes = vec![0u8; n * 4];
        planes[n] = 200; // red
        planes[2 * n] = 100; // green = red + 100 wraps to 44
        planes[3 * n] = 0xf6; // blue = red - 10
        let p = Preview::decode(&encode(&planes)).unwrap();
        assert_eq!(p.pixel(0, 0), [200, 44, 190]);
        assert_eq!(p.pixel(1, 0), [0, 0, 0]);
    }

    #[test]
    fn runs_and_bad_input() {
        let n = WIDTH * HEIGHT * 4;
        let mut d = b"rle2".to_vec();
        d.resize(HEADER, 0);
        let mut left = n;
        while left > 0 {
            let k = left.min(0x7e);
            d.extend_from_slice(&[k as u8, 7]);
            left -= k;
        }
        assert_eq!(Preview::decode(&d).unwrap().mask[0], 7);
        assert!(Preview::decode(&d[..d.len() - 1]).is_err(), "truncated run");
        assert!(
            Preview::decode(&d[..d.len() - 2]).is_err(),
            "too few pixels"
        );
        let mut long = d.clone();
        long.extend_from_slice(&[3, 1]);
        assert!(Preview::decode(&long).is_err(), "too many pixels");
        assert!(Preview::decode(b"rle1").is_err());
        assert!(Preview::decode(&[0x82]).is_err());
    }
}
