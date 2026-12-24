//! Minimal PE (Windows DLL/EXE) reader: just enough to read exported data from the user's own
//! Bryce binaries at import time (e.g. the noise seed table in Axiom.dll).

#[derive(Debug, thiserror::Error)]
pub enum PeError {
    #[error("not a PE file")]
    NotPe,
    #[error("PE structure is truncated or inconsistent")]
    Truncated,
    #[error("export {0:?} not found")]
    NoExport(String),
    #[error("{0}")]
    Unrecognised(&'static str),
}

pub struct Pe<'a> {
    data: &'a [u8],
    image_base: u32,
    sections: Vec<(u32, u32, u32, u32)>, // virtual address, virtual size, raw offset, raw size
    export_dir: (u32, u32),
}

fn le16(d: &[u8], o: usize) -> Result<u16, PeError> {
    Ok(u16::from_le_bytes(
        d.get(o..o + 2)
            .ok_or(PeError::Truncated)?
            .try_into()
            .unwrap(),
    ))
}
fn le32(d: &[u8], o: usize) -> Result<u32, PeError> {
    Ok(u32::from_le_bytes(
        d.get(o..o + 4)
            .ok_or(PeError::Truncated)?
            .try_into()
            .unwrap(),
    ))
}

impl<'a> Pe<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, PeError> {
        if data.get(..2) != Some(b"MZ") {
            return Err(PeError::NotPe);
        }
        let pe = le32(data, 0x3c)? as usize;
        if data.get(pe..pe + 4) != Some(b"PE\0\0") {
            return Err(PeError::NotPe);
        }
        let nsec = le16(data, pe + 6)? as usize;
        let opt = pe + 24;
        let opt_size = le16(data, pe + 20)? as usize;
        if le16(data, opt)? != 0x10b {
            return Err(PeError::NotPe); // PE32 only; Bryce is 32-bit
        }
        let image_base = le32(data, opt + 28)?;
        let export_dir = (le32(data, opt + 96)?, le32(data, opt + 100)?);
        let mut sections = Vec::with_capacity(nsec);
        for i in 0..nsec {
            let s = opt + opt_size + i * 40;
            sections.push((
                le32(data, s + 12)?,
                le32(data, s + 8)?,
                le32(data, s + 20)?,
                le32(data, s + 16)?,
            ));
        }
        Ok(Self {
            data,
            image_base,
            sections,
            export_dir,
        })
    }

    fn rva_slice(&self, rva: u32, len: usize) -> Result<&'a [u8], PeError> {
        for &(va, vsize, raw, rsize) in &self.sections {
            if rva >= va && rva < va.saturating_add(vsize.max(rsize)) {
                let off = (raw + (rva - va)) as usize;
                return self.data.get(off..off + len).ok_or(PeError::Truncated);
            }
        }
        Err(PeError::Truncated)
    }

    /// RVA of a named export.
    pub fn export_rva(&self, name: &str) -> Result<u32, PeError> {
        let (rva, _) = self.export_dir;
        let dir = self.rva_slice(rva, 40)?;
        let (nfuncs, nnames) = (le32(dir, 20)?, le32(dir, 24)?);
        let (afuncs, anames, aords) = (le32(dir, 28)?, le32(dir, 32)?, le32(dir, 36)?);
        let names = self.rva_slice(anames, nnames as usize * 4)?;
        let ords = self.rva_slice(aords, nnames as usize * 2)?;
        for i in 0..nnames as usize {
            let nrva = le32(names, i * 4)?;
            let n = self.rva_slice(nrva, name.len() + 1)?;
            if &n[..name.len()] == name.as_bytes() && n[name.len()] == 0 {
                let ord = le16(ords, i * 2)? as u32;
                if ord >= nfuncs {
                    return Err(PeError::Truncated);
                }
                return le32(self.rva_slice(afuncs + ord * 4, 4)?, 0);
            }
        }
        Err(PeError::NoExport(name.into()))
    }

    /// Bytes of an exported data symbol.
    pub fn export_bytes(&self, name: &str, len: usize) -> Result<&'a [u8], PeError> {
        self.rva_slice(self.export_rva(name)?, len)
    }

    pub fn image_base(&self) -> u32 {
        self.image_base
    }

    /// Each section's virtual address (absolute, with the image base) and its raw bytes.
    pub fn sections(&self) -> impl Iterator<Item = (u32, &'a [u8])> + '_ {
        self.sections.iter().filter_map(|&(va, _, raw, rsize)| {
            let bytes = self
                .data
                .get(raw as usize..raw.checked_add(rsize)? as usize)?;
            Some((self.image_base.wrapping_add(va), bytes))
        })
    }
}

/// Reads Bryce's 256-byte noise shuffle seed (`CMath::noise32_`) from a copy of Axiom.dll.
pub fn bryce_noise_seed(axiom_dll: &[u8]) -> Result<[u8; 256], PeError> {
    let b = Pe::parse(axiom_dll)?.export_bytes("?noise32_@CMath@@0PBKB", 256)?;
    Ok(b.try_into().expect("export_bytes returned 256 bytes"))
}

/// Tables the Deep Texture Editor's noise kernels use, read from the user's `Bryce 3D.exe`.
#[derive(Debug, Clone, PartialEq)]
pub struct TextureTables {
    /// The lattice permutation (0..=255, each once).
    pub permutation: [u8; 256],
    /// Centres of the Waves kernel's six circles: x, y and z coordinates.
    pub wave_centres: [[f64; 6]; 3],
}

/// Where Bryce 3D.exe keeps the texture tables (virtual addresses). A start-up routine fills
/// them with one `mov dword [addr], imm32` per 32-bit word (docs/formats/texture.md).
const PERMUTATION_VA: u32 = 0x0063_7508;
const WAVE_CENTRES_VA: u32 = 0x0063_72c8;
/// How far past the first permutation store the start-up routine's stores reach.
const TABLE_ROUTINE_SPAN: usize = 0x1000;
/// x86 `mov dword [disp32], imm32`.
const MOV_ABS_IMM: [u8; 2] = [0xc7, 0x05];

/// Reads the texture noise tables from a copy of Bryce 3D.exe. They're written by code, not
/// stored as data, so this replays the routine's immediate stores and checks the result.
pub fn bryce_texture_tables(exe: &[u8]) -> Result<TextureTables, PeError> {
    let pe = Pe::parse(exe)?;
    let first = [MOV_ABS_IMM.as_slice(), &PERMUTATION_VA.to_le_bytes()].concat();
    let code = pe
        .sections()
        .find_map(|(_, b)| {
            let at = b.windows(first.len()).position(|w| w == first)?;
            Some(&b[at..b.len().min(at + TABLE_ROUTINE_SPAN)])
        })
        .ok_or(PeError::Unrecognised("texture table routine not found"))?;
    let mut perm = [None::<u32>; 256];
    let mut centres = [None::<u32>; 36];
    let mut i = 0;
    while i + 10 <= code.len() {
        if code[i..i + 2] != MOV_ABS_IMM {
            i += 1;
            continue;
        }
        let addr = u32::from_le_bytes(code[i + 2..i + 6].try_into().expect("4 bytes"));
        let value = u32::from_le_bytes(code[i + 6..i + 10].try_into().expect("4 bytes"));
        let slot = |base: u32, n: usize| {
            let off = addr.checked_sub(base)? as usize;
            (off.is_multiple_of(4) && off / 4 < n).then_some(off / 4)
        };
        let target = if let Some(k) = slot(PERMUTATION_VA, 256) {
            Some(&mut perm[k])
        } else {
            slot(WAVE_CENTRES_VA, 36).map(|k| &mut centres[k])
        };
        match target {
            Some(t) if t.is_some() => return Err(PeError::Unrecognised("table word stored twice")),
            Some(t) => {
                *t = Some(value);
                i += 10;
            }
            None => i += 1,
        }
    }
    let mut permutation = [0u8; 256];
    let mut seen = [false; 256];
    for (p, v) in permutation.iter_mut().zip(perm) {
        let v = v.ok_or(PeError::Unrecognised("texture permutation incomplete"))?;
        let b = u8::try_from(v).map_err(|_| PeError::Unrecognised("permutation out of range"))?;
        if std::mem::replace(&mut seen[b as usize], true) {
            return Err(PeError::Unrecognised("texture permutation repeats a value"));
        }
        *p = b;
    }
    let mut wave_centres = [[0.0; 6]; 3];
    for (k, pair) in centres.chunks(2).enumerate() {
        let (Some(lo), Some(hi)) = (pair[0], pair[1]) else {
            return Err(PeError::Unrecognised("wave centres incomplete"));
        };
        let v = f64::from_bits(u64::from(hi) << 32 | u64::from(lo));
        if !v.is_finite() {
            return Err(PeError::Unrecognised("wave centre is not a number"));
        }
        wave_centres[k / 6][k % 6] = v;
    }
    Ok(TextureTables {
        permutation,
        wave_centres,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal PE32 image with one section holding `code`.
    fn image(code: &[u8]) -> Vec<u8> {
        let mut d = vec![0u8; 0x400];
        d[..2].copy_from_slice(b"MZ");
        d[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        d[0x80..0x84].copy_from_slice(b"PE\0\0");
        d[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // one section
        d[0x94..0x96].copy_from_slice(&0xe0u16.to_le_bytes()); // optional header size
        let opt = 0x98;
        d[opt..opt + 2].copy_from_slice(&0x10bu16.to_le_bytes());
        d[opt + 28..opt + 32].copy_from_slice(&0x40_0000u32.to_le_bytes());
        let sec = opt + 0xe0;
        let len = code.len() as u32;
        d[sec + 8..sec + 12].copy_from_slice(&len.to_le_bytes());
        d[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        d[sec + 16..sec + 20].copy_from_slice(&len.to_le_bytes());
        d[sec + 20..sec + 24].copy_from_slice(&0x400u32.to_le_bytes());
        d.extend_from_slice(code);
        d
    }

    fn store(code: &mut Vec<u8>, addr: u32, v: u32) {
        code.extend_from_slice(&MOV_ABS_IMM);
        code.extend_from_slice(&addr.to_le_bytes());
        code.extend_from_slice(&v.to_le_bytes());
    }

    /// The routine's stores for a reversed permutation and centres k + 0.5, with other
    /// instructions in between.
    fn routine() -> Vec<u8> {
        let mut c = vec![0x55, 0x8b, 0xec];
        for k in 0..256u32 {
            store(&mut c, PERMUTATION_VA + 4 * k, 255 - k);
            if k == 100 {
                c.extend_from_slice(&[0xdd, 0x05, 1, 2, 3, 4]); // an fld in the middle
            }
        }
        for k in 0..18u32 {
            let bits = (f64::from(k) + 0.5).to_bits();
            store(&mut c, WAVE_CENTRES_VA + 8 * k, bits as u32);
            store(&mut c, WAVE_CENTRES_VA + 8 * k + 4, (bits >> 32) as u32);
        }
        store(&mut c, 0x0070_0000, 7); // an unrelated store
        c.push(0xc3);
        c
    }

    #[test]
    fn texture_tables_are_replayed_from_the_stores() {
        let t = bryce_texture_tables(&image(&routine())).unwrap();
        assert_eq!(t.permutation[0], 255);
        assert_eq!(t.permutation[255], 0);
        assert_eq!(t.wave_centres[0][0], 0.5);
        assert_eq!(t.wave_centres[2][5], 17.5);
    }

    #[test]
    fn damaged_texture_tables_are_errors() {
        assert!(bryce_texture_tables(b"not a PE").is_err());
        assert!(bryce_texture_tables(&image(&[0x90; 64])).is_err());
        // A missing entry, a repeated value, a value out of range.
        let r = routine();
        let missing = [&r[..3 + 10], &r[3 + 20..]].concat();
        assert!(bryce_texture_tables(&image(&missing)).is_err());
        let mut repeat = r.clone();
        repeat[3 + 6] = 254; // permutation[0] = 254, as is permutation[1]
        assert!(bryce_texture_tables(&image(&repeat)).is_err());
        let mut big = r;
        big[3 + 7] = 1; // permutation[0] = 0x1ff
        assert!(bryce_texture_tables(&image(&big)).is_err());
    }
}
