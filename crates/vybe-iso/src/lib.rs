//! Minimal read-only ISO 9660 reader with Joliet (UCS-2) name support.
//!
//! Only what the Bryce 3D CD needs: walk the directory tree and read file extents.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const SECTOR: u64 = 2048;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("not an ISO 9660 image")]
    NotIso,
    #[error("malformed directory record at sector {0}")]
    BadRecord(u32),
}

pub type Result<T> = std::result::Result<T, Error>;

/// One file or directory on the image.
#[derive(Debug, Clone)]
pub struct Entry {
    /// `/`-separated path from the root, without the `;1` version suffix.
    pub path: String,
    pub lba: u32,
    pub size: u32,
    pub is_dir: bool,
    /// ISO "associated file" flag: on hybrid Mac CDs this marks a resource fork.
    pub associated: bool,
}

pub struct IsoImage {
    file: File,
    entries: Vec<Entry>,
}

impl IsoImage {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let mut file = File::open(path)?;
        let (root, joliet) = find_root(&mut file)?;
        let mut img = Self {
            file,
            entries: Vec::new(),
        };
        let mut out = Vec::new();
        img.walk(&root, "", joliet, &mut out, 0)?;
        img.entries = out;
        Ok(img)
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Case-insensitive lookup of a non-associated file by path (leading `/` optional).
    pub fn find(&self, path: &str) -> Option<&Entry> {
        let want = path.trim_start_matches('/');
        self.entries
            .iter()
            .find(|e| !e.associated && e.path.trim_start_matches('/').eq_ignore_ascii_case(want))
    }

    pub fn read(&mut self, entry: &Entry) -> Result<Vec<u8>> {
        self.read_extent(entry.lba, entry.size)
    }

    fn read_extent(&mut self, lba: u32, size: u32) -> Result<Vec<u8>> {
        self.file.seek(SeekFrom::Start(u64::from(lba) * SECTOR))?;
        let mut buf = vec![0; size as usize];
        self.file.read_exact(&mut buf)?;
        Ok(buf)
    }

    fn walk(
        &mut self,
        rec: &Record,
        prefix: &str,
        joliet: bool,
        out: &mut Vec<Entry>,
        depth: u32,
    ) -> Result<()> {
        if depth > 64 {
            return Err(Error::BadRecord(rec.lba));
        }
        let data = self.read_extent(rec.lba, rec.size)?;
        let mut p = 0usize;
        while p < data.len() {
            let len = data[p] as usize;
            if len == 0 {
                // Records never span sectors: skip to the next one.
                p = (p / SECTOR as usize + 1) * SECTOR as usize;
                continue;
            }
            let raw = data.get(p..p + len).ok_or(Error::BadRecord(rec.lba))?;
            p += len;
            let r = Record::parse(raw).ok_or(Error::BadRecord(rec.lba))?;
            if r.name_raw == [0] || r.name_raw == [1] {
                continue; // "." and ".."
            }
            let name = decode_name(&r.name_raw, joliet);
            let path = format!("{prefix}/{name}");
            let is_dir = r.flags & 2 != 0;
            out.push(Entry {
                path: path.clone(),
                lba: r.lba,
                size: r.size,
                is_dir,
                associated: r.flags & 4 != 0,
            });
            if is_dir {
                self.walk(&r, &path, joliet, out, depth + 1)?;
            }
        }
        Ok(())
    }
}

struct Record {
    lba: u32,
    size: u32,
    flags: u8,
    name_raw: Vec<u8>,
}

impl Record {
    fn parse(raw: &[u8]) -> Option<Self> {
        let nl = *raw.get(32)? as usize;
        Some(Self {
            lba: u32::from_le_bytes(raw.get(2..6)?.try_into().ok()?),
            size: u32::from_le_bytes(raw.get(10..14)?.try_into().ok()?),
            flags: *raw.get(25)?,
            name_raw: raw.get(33..33 + nl)?.to_vec(),
        })
    }
}

fn decode_name(raw: &[u8], joliet: bool) -> String {
    let s = if joliet {
        let units: Vec<u16> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(raw).into_owned()
    };
    let s = s.split(';').next().unwrap_or_default();
    // Plain ISO names of extensionless files end in '.'.
    if joliet {
        s.to_owned()
    } else {
        s.trim_end_matches('.').to_owned()
    }
}

/// Returns the root directory record, preferring the Joliet supplementary descriptor.
fn find_root(file: &mut File) -> Result<(Record, bool)> {
    let mut primary = None;
    for sector in 16..64u64 {
        let mut d = [0u8; 2048];
        file.seek(SeekFrom::Start(sector * SECTOR))?;
        if file.read_exact(&mut d).is_err() {
            break;
        }
        if &d[1..6] != b"CD001" {
            return Err(Error::NotIso);
        }
        match d[0] {
            255 => break,
            1 => primary = Record::parse(&d[156..190]),
            2 if matches!(&d[88..91], b"%/@" | b"%/C" | b"%/E") => {
                if let Some(r) = Record::parse(&d[156..190]) {
                    return Ok((r, true));
                }
            }
            _ => {}
        }
    }
    primary.map(|r| (r, false)).ok_or(Error::NotIso)
}
