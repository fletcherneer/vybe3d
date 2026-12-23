//! Minimal baseline TIFF reader: the subset Bryce's CD uses (and a bit more).
//!
//! Supports either byte order, strips, no compression or PackBits, 8-bit samples, and
//! palette, greyscale (black- or white-is-zero), RGB and RGBA images (chunky planar config).
//! Everything is decoded to RGBA8.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum TiffError {
    #[error("not a TIFF file")]
    NotTiff,
    #[error("truncated or corrupt TIFF")]
    Truncated,
    #[error("unsupported TIFF: {0}")]
    Unsupported(String),
}

pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Row-major RGBA8, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

impl Image {
    /// Luminance of each pixel in 0..=1, row-major.
    pub fn luminance(&self) -> Vec<f32> {
        self.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0)
            .collect()
    }
}

struct R<'a> {
    d: &'a [u8],
    be: bool,
}

impl R<'_> {
    fn u16(&self, o: usize) -> Result<u16, TiffError> {
        let b = self.d.get(o..o + 2).ok_or(TiffError::Truncated)?;
        let b = [b[0], b[1]];
        Ok(if self.be {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    }
    fn u32(&self, o: usize) -> Result<u32, TiffError> {
        let b = self.d.get(o..o + 4).ok_or(TiffError::Truncated)?;
        let b = [b[0], b[1], b[2], b[3]];
        Ok(if self.be {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    }
}

/// One IFD entry's values, widened to u32.
fn values(r: &R, entry: usize) -> Result<Vec<u32>, TiffError> {
    let typ = r.u16(entry + 2)?;
    let count = r.u32(entry + 4)? as usize;
    let size: usize = match typ {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 => 4,
        _ => return Ok(Vec::new()), // rationals etc.: not needed
    };
    let total = size.checked_mul(count).ok_or(TiffError::Truncated)?;
    if total > r.d.len() {
        return Err(TiffError::Truncated);
    }
    let base = if total <= 4 {
        entry + 8
    } else {
        r.u32(entry + 8)? as usize
    };
    (0..count)
        .map(|i| {
            let o = base + i * size;
            match size {
                1 => r.d.get(o).map(|&b| b as u32).ok_or(TiffError::Truncated),
                2 => r.u16(o).map(u32::from),
                _ => r.u32(o),
            }
        })
        .collect()
}

fn packbits(src: &[u8], out: &mut Vec<u8>, want: usize) {
    let mut i = 0;
    while i < src.len() && out.len() < want {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let len = n as usize + 1;
            let end = (i + len).min(src.len());
            out.extend_from_slice(&src[i..end]);
            i = end;
        } else if n != -128 {
            if let Some(&b) = src.get(i) {
                out.extend(std::iter::repeat_n(b, 1 - n as isize as usize));
            }
            i += 1;
        }
    }
}

pub fn decode(data: &[u8]) -> Result<Image, TiffError> {
    let be = match data.get(0..4) {
        Some([b'M', b'M', 0, 42]) => true,
        Some([b'I', b'I', 42, 0]) => false,
        _ => return Err(TiffError::NotTiff),
    };
    let r = R { d: data, be };
    let ifd = r.u32(4)? as usize;
    let n = r.u16(ifd)? as usize;
    let (mut width, mut height, mut bps, mut spp, mut comp, mut photo, mut planar) =
        (0, 0, 8, 1, 1, 1, 1);
    let mut rows_per_strip = u32::MAX;
    let (mut offsets, mut counts, mut colormap) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..n {
        let e = ifd + 2 + i * 12;
        let tag = r.u16(e)?;
        let v = values(&r, e)?;
        let first = v.first().copied().unwrap_or(0);
        match tag {
            256 => width = first,
            257 => height = first,
            258 => bps = first,
            259 => comp = first,
            262 => photo = first,
            273 => offsets = v,
            277 => spp = first,
            278 => rows_per_strip = first,
            279 => counts = v,
            284 => planar = first,
            320 => colormap = v,
            _ => {}
        }
    }
    if width == 0 || height == 0 || width > 1 << 15 || height > 1 << 15 {
        return Err(TiffError::Unsupported(format!("size {width}x{height}")));
    }
    if bps != 8 {
        return Err(TiffError::Unsupported(format!("{bps} bits per sample")));
    }
    if planar != 1 && spp > 1 {
        return Err(TiffError::Unsupported("planar configuration".into()));
    }
    if !matches!(comp, 1 | 32773) {
        return Err(TiffError::Unsupported(format!("compression {comp}")));
    }
    if offsets.is_empty() || offsets.len() != counts.len() {
        return Err(TiffError::Truncated);
    }
    let (w, h, spp) = (width as usize, height as usize, spp as usize);
    let want = w * h * spp;
    let mut raw = Vec::with_capacity(want);
    let rows_per_strip = (rows_per_strip as usize).clamp(1, h);
    for (&off, &cnt) in offsets.iter().zip(&counts) {
        let strip = data
            .get(off as usize..(off as usize).saturating_add(cnt as usize))
            .ok_or(TiffError::Truncated)?;
        if comp == 1 {
            raw.extend_from_slice(strip);
        } else {
            let target = (raw.len() + rows_per_strip * w * spp).min(want);
            packbits(strip, &mut raw, target);
        }
    }
    if raw.len() < want {
        return Err(TiffError::Truncated);
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for px in raw[..want].chunks_exact(spp) {
        let p = match (photo, spp) {
            (0, _) => [255 - px[0]; 3],
            (1, _) => [px[0]; 3],
            (3, _) => {
                let i = px[0] as usize;
                let c = |k: usize| {
                    colormap
                        .get(k * 256 + i)
                        .map(|&v| (v >> 8) as u8)
                        .ok_or(TiffError::Truncated)
                };
                [c(0)?, c(1)?, c(2)?]
            }
            (2, 3..) => [px[0], px[1], px[2]],
            _ => {
                return Err(TiffError::Unsupported(format!(
                    "photometric {photo} with {spp} samples"
                )));
            }
        };
        let alpha = match (photo, spp) {
            (2, 4..) => px[3],
            (0 | 1, 2..) => px[1],
            _ => 255,
        };
        rgba.extend_from_slice(&[p[0], p[1], p[2], alpha]);
    }
    Ok(Image {
        width,
        height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny(be: bool, photo: u16, spp: u16, pixels: &[u8], colormap: Option<&[u16]>) -> Vec<u8> {
        let w16 = |v: u16| if be { v.to_be_bytes() } else { v.to_le_bytes() };
        let w32 = |v: u32| if be { v.to_be_bytes() } else { v.to_le_bytes() };
        let mut f = Vec::new();
        f.extend_from_slice(if be { b"MM" } else { b"II" });
        f.extend_from_slice(&w16(42));
        f.extend_from_slice(&w32(8));
        let pix_off = 8 + 2 + 9 * 12 + 4;
        let cmap_off = pix_off + pixels.len();
        let mut entries: Vec<(u16, u16, u32, u32)> = vec![
            (256, 3, 1, 2),
            (257, 3, 1, 1),
            (258, 3, 1, 8),
            (259, 3, 1, 1),
            (262, 3, 1, photo as u32),
            (273, 4, 1, pix_off as u32),
            (277, 3, 1, spp as u32),
            (279, 4, 1, pixels.len() as u32),
        ];
        if let Some(c) = colormap {
            entries.push((320, 3, c.len() as u32, cmap_off as u32));
        } else {
            entries.push((278, 3, 1, 1));
        }
        f.extend_from_slice(&w16(entries.len() as u16));
        for (tag, typ, count, val) in entries {
            f.extend_from_slice(&w16(tag));
            f.extend_from_slice(&w16(typ));
            f.extend_from_slice(&w32(count));
            if typ == 3 && count == 1 {
                f.extend_from_slice(&w16(val as u16));
                f.extend_from_slice(&[0, 0]);
            } else {
                f.extend_from_slice(&w32(val));
            }
        }
        f.extend_from_slice(&[0; 4]);
        f.extend_from_slice(pixels);
        if let Some(c) = colormap {
            for &v in c {
                f.extend_from_slice(&w16(v));
            }
        }
        f
    }

    #[test]
    fn decodes_rgb_gray_and_palette() {
        for be in [true, false] {
            let img = decode(&tiny(be, 2, 3, &[1, 2, 3, 4, 5, 6], None)).unwrap();
            assert_eq!(img.rgba, [1, 2, 3, 255, 4, 5, 6, 255]);
            let img = decode(&tiny(be, 1, 1, &[0, 200], None)).unwrap();
            assert_eq!(img.rgba, [0, 0, 0, 255, 200, 200, 200, 255]);
            let mut cmap = vec![0u16; 768];
            cmap[1] = 0xff00; // red of index 1
            cmap[512 + 1] = 0x8000; // blue of index 1
            let img = decode(&tiny(be, 3, 1, &[0, 1], Some(&cmap))).unwrap();
            assert_eq!(img.rgba, [0, 0, 0, 255, 255, 0, 128, 255]);
        }
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode(b"").is_err());
        assert!(decode(b"MM\0*\xff\xff\xff\xff").is_err());
        let mut f = tiny(true, 2, 3, &[1, 2, 3, 4, 5, 6], None);
        f.truncate(f.len() - 3);
        assert!(decode(&f).is_err());
    }
}
