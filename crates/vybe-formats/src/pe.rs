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
}

/// Reads Bryce's 256-byte noise shuffle seed (`CMath::noise32_`) from a copy of Axiom.dll.
pub fn bryce_noise_seed(axiom_dll: &[u8]) -> Result<[u8; 256], PeError> {
    let b = Pe::parse(axiom_dll)?.export_bytes("?noise32_@CMath@@0PBKB", 256)?;
    Ok(b.try_into().expect("export_bytes returned 256 bytes"))
}
