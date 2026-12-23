//! Reader for CCmF "Resource Composite File" containers, the storage layer under every
//! Bryce 3D document and library. See `docs/formats/ccmf.md` for the layout.

use std::collections::HashSet;

const MAGIC: &[u8] = b"CCmF";
const HEADER_LEN: usize = 0x248;
const DIR_INFO_LEN: usize = 0x48;
const SLOT_LEN: usize = 12;
const BLOCK_HEADER_LEN: usize = 12;
/// Entry holding the master type table; the next entry holds its table header.
const MASTER_TABLE_ENTRY: u32 = 16;
const TYPE_RECORD_LEN: usize = 32;
const RES_RECORD_LEN: usize = 60;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not a CCmF file")]
    NotCcmf,
    #[error("file is truncated or an offset points outside it")]
    Truncated,
    #[error("entry {0} does not exist or is unused")]
    NoEntry(u32),
    #[error("entry {entry}: block chain is corrupt ({reason})")]
    BadChain { entry: u32, reason: &'static str },
    #[error("table at entry {0} is malformed")]
    BadTable(u32),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy)]
struct Slot {
    used: bool,
    size: u32,
    offset: u32,
}

/// One resource in the file: a typed, numbered, optionally named blob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    /// Class name of the serialized object, e.g. `C3dBaseSky`, `C3dTexture`, `Mat_eDiffuseC`.
    pub type_name: String,
    /// Resource id. Resources making up one logical item (a sky preset, say) share an id.
    pub id: u32,
    pub name: String,
    /// Entry holding the resource payload.
    pub data_entry: u32,
    /// Secondary entry (a table header when the payload is itself a table, often empty).
    pub aux_entry: u32,
    /// Application-defined words (`SetResEntryUser*` in Axiom).
    pub user: [u32; 4],
}

pub struct CcmfFile {
    data: Vec<u8>,
    format: String,
    slots: Vec<Slot>,
}

fn be32(d: &[u8], o: usize) -> Result<u32> {
    let b = d.get(o..o + 4).ok_or(Error::Truncated)?;
    Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    // Bryce shipped on Mac and Windows; names are 8-bit, Latin-1 is the safe decode.
    b[..end].iter().map(|&c| c as char).collect()
}

impl CcmfFile {
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        if data.len() < HEADER_LEN + DIR_INFO_LEN || !data.starts_with(MAGIC) {
            return Err(Error::NotCcmf);
        }
        let format = cstr(&data[0x200..0x220]);
        let di = HEADER_LEN;
        let dir = Slot {
            used: data[di] != 0,
            size: be32(&data, di + 4)?,
            offset: be32(&data, di + 8)?,
        };
        let slot_count = be32(&data, di + 0x18)? as usize;
        let mut file = Self {
            data,
            format,
            slots: Vec::new(),
        };
        let dir_bytes = file.read_chain(u32::MAX, dir)?;
        if slot_count
            .checked_mul(SLOT_LEN)
            .is_none_or(|n| n > dir_bytes.len())
        {
            return Err(Error::BadTable(u32::MAX));
        }
        file.slots = dir_bytes
            .as_chunks::<SLOT_LEN>()
            .0
            .iter()
            .take(slot_count)
            .map(|s| {
                let used = s[0] == 1;
                Slot {
                    used,
                    // Unused slots keep stale little-endian memory; never trust their fields.
                    size: if used {
                        u32::from_be_bytes([s[4], s[5], s[6], s[7]])
                    } else {
                        0
                    },
                    offset: if used {
                        u32::from_be_bytes([s[8], s[9], s[10], s[11]])
                    } else {
                        0
                    },
                }
            })
            .collect();
        Ok(file)
    }

    /// The format string from the header, e.g. `Resource Composite File`.
    pub fn format(&self) -> &str {
        &self.format
    }

    pub fn entry_count(&self) -> u32 {
        self.slots.len() as u32
    }

    /// Reads an entry's bytes by following its block chain.
    pub fn entry(&self, id: u32) -> Result<Vec<u8>> {
        let slot = *self
            .slots
            .get(id as usize)
            .filter(|s| s.used)
            .ok_or(Error::NoEntry(id))?;
        self.read_chain(id, slot)
    }

    fn read_chain(&self, id: u32, slot: Slot) -> Result<Vec<u8>> {
        let bad = |reason| Error::BadChain { entry: id, reason };
        let mut out = Vec::with_capacity(slot.size.min(self.data.len() as u32) as usize);
        let mut next = slot.offset;
        let mut seen = HashSet::new();
        while next != 0 {
            if !seen.insert(next) {
                return Err(bad("cycle"));
            }
            let o = next as usize;
            let len = be32(&self.data, o + 4)? as usize;
            next = be32(&self.data, o + 8)?;
            let body = self
                .data
                .get(o + BLOCK_HEADER_LEN..o + BLOCK_HEADER_LEN + len)
                .ok_or(Error::Truncated)?;
            if out.len() + len > slot.size as usize {
                return Err(bad("blocks exceed entry size"));
            }
            out.extend_from_slice(body);
        }
        if out.len() != slot.size as usize {
            return Err(bad("blocks shorter than entry size"));
        }
        Ok(out)
    }

    /// Reads a serialized Axiom table: `data` holds the records, `data + 1` the 32-byte header
    /// `{record_len, capacity, grow_by, count, ...}`.
    fn table(&self, data: u32, want_len: usize) -> Result<Vec<Vec<u8>>> {
        let hdr = self.entry(data.checked_add(1).ok_or(Error::BadTable(data))?)?;
        let (rec_len, count) = (be32(&hdr, 0)? as usize, be32(&hdr, 12)? as usize);
        if rec_len != want_len {
            return Err(Error::BadTable(data));
        }
        let body = self.entry(data)?;
        if count.checked_mul(rec_len).is_none_or(|n| n > body.len()) {
            return Err(Error::BadTable(data));
        }
        Ok(body
            .chunks_exact(rec_len)
            .take(count)
            .map(<[u8]>::to_vec)
            .collect())
    }

    /// Lists every resource, grouped by type in file order.
    pub fn resources(&self) -> Result<Vec<Resource>> {
        let mut out = Vec::new();
        for t in self.table(MASTER_TABLE_ENTRY, TYPE_RECORD_LEN)? {
            let type_name = cstr(&t[..16]);
            let res_table = be32(&t, 16)?;
            for r in self.table(res_table, RES_RECORD_LEN)? {
                out.push(Resource {
                    type_name: type_name.clone(),
                    id: be32(&r, 0)?,
                    data_entry: be32(&r, 4)?,
                    aux_entry: be32(&r, 8)?,
                    name: cstr(&r[12..44]),
                    user: [be32(&r, 44)?, be32(&r, 48)?, be32(&r, 52)?, be32(&r, 56)?],
                });
            }
        }
        Ok(out)
    }

    /// Payload of a resource (empty if its data entry is unused).
    pub fn resource_data(&self, r: &Resource) -> Result<Vec<u8>> {
        match self.entry(r.data_entry) {
            Err(Error::NoEntry(_)) => Ok(Vec::new()),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a minimal CCmF image: directory in two chained blocks, one type, one resource.
    fn synth() -> Vec<u8> {
        let mut entries: Vec<Vec<u8>> = vec![Vec::new(); 22];
        let mut ty = vec![0u8; 32];
        ty[..10].copy_from_slice(b"C3dBaseSky");
        ty[16..20].copy_from_slice(&18u32.to_be_bytes());
        ty[20..24].copy_from_slice(&19u32.to_be_bytes());
        entries[16] = ty;
        entries[17] = table_header(32, 1);
        let mut res = vec![0u8; 60];
        res[..4].copy_from_slice(&0xABCDu32.to_be_bytes());
        res[4..8].copy_from_slice(&20u32.to_be_bytes());
        res[8..12].copy_from_slice(&21u32.to_be_bytes());
        res[12..17].copy_from_slice(b"Dusk!");
        res[56..60].copy_from_slice(&7u32.to_be_bytes());
        entries[18] = res;
        entries[19] = table_header(60, 1);
        entries[20] = b"payload".to_vec();

        let mut d = vec![0u8; HEADER_LEN + DIR_INFO_LEN];
        d[..4].copy_from_slice(MAGIC);
        d[0x200..0x217].copy_from_slice(b"Resource Composite File");
        let mut slots = Vec::new();
        for e in &entries {
            let off = if e.is_empty() {
                0
            } else {
                push_block(&mut d, e, 0)
            };
            slots.push(1u8);
            slots.extend([0, 0, 0]);
            slots.extend((e.len() as u32).to_be_bytes());
            slots.extend(off.to_be_bytes());
        }
        slots[21 * 12] = 0; // entry 21 unused
        let (a, b) = slots.split_at(100);
        let second = push_block(&mut d, b, 0);
        let first = push_block(&mut d, a, second);
        let di = HEADER_LEN;
        d[di] = 1;
        d[di + 4..di + 8].copy_from_slice(&(slots.len() as u32).to_be_bytes());
        d[di + 8..di + 12].copy_from_slice(&first.to_be_bytes());
        d[di + 0x18..di + 0x1c].copy_from_slice(&(entries.len() as u32).to_be_bytes());
        d
    }

    fn table_header(rec: u32, count: u32) -> Vec<u8> {
        let mut h = vec![0u8; 32];
        h[..4].copy_from_slice(&rec.to_be_bytes());
        h[12..16].copy_from_slice(&count.to_be_bytes());
        h
    }

    fn push_block(d: &mut Vec<u8>, body: &[u8], next: u32) -> u32 {
        let off = d.len() as u32;
        d.extend((body.len() as u32 + 12).to_be_bytes());
        d.extend((body.len() as u32).to_be_bytes());
        d.extend(next.to_be_bytes());
        d.extend_from_slice(body);
        off
    }

    #[test]
    fn parses_synthetic_file() {
        let f = CcmfFile::parse(synth()).unwrap();
        assert_eq!(f.format(), "Resource Composite File");
        let res = f.resources().unwrap();
        assert_eq!(res.len(), 1);
        let r = &res[0];
        assert_eq!(
            (r.type_name.as_str(), r.id, r.name.as_str()),
            ("C3dBaseSky", 0xABCD, "Dusk!")
        );
        assert_eq!(r.user, [0, 0, 0, 7]);
        assert_eq!(f.resource_data(r).unwrap(), b"payload");
        assert!(matches!(f.entry(21), Err(Error::NoEntry(21))));
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        assert!(matches!(
            CcmfFile::parse(b"nope".to_vec()),
            Err(Error::NotCcmf)
        ));
        let mut d = synth();
        // Point the directory chain at itself.
        let first = be32(&d, HEADER_LEN + 8).unwrap() as usize;
        let self_ptr = (first as u32).to_be_bytes();
        d[first + 8..first + 12].copy_from_slice(&self_ptr);
        assert!(CcmfFile::parse(d.clone()).is_err());
        for cut in [HEADER_LEN + DIR_INFO_LEN, d.len() / 2, d.len() - 1] {
            let _ = CcmfFile::parse(d[..cut].to_vec()).and_then(|f| f.resources());
        }
    }
}
