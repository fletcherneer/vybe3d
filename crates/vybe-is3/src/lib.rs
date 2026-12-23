//! Reader for InstallShield 3 compressed archives (the CD's `data.1`).
//!
//! Layout (little-endian), reverse engineered from the Bryce 3D CD:
//! - 255-byte header: `u32` magic `0x8C655D13`, `u16` file count @0x0C, `u32` archive size @0x12,
//!   `u32` TOC offset @0x29, `u16` directory count @0x31.
//! - TOC: directory records `{u16 file_count, u16 record_len, u16 name_len, name}`, padded to
//!   `record_len`, followed by file records (see [`parse_file`]).
//! - Each file's data is an independent PKWARE DCL implode stream.

mod blast;

pub use blast::explode;

const MAGIC: u32 = 0x8C65_5D13;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not an InstallShield 3 archive")]
    NotIs3,
    #[error("archive or stream is truncated")]
    Truncated,
    #[error("invalid DCL stream header")]
    BadHeader,
    #[error("invalid Huffman code in DCL stream")]
    BadCode,
    #[error("DCL back-reference before start of output")]
    DistanceTooFar,
    #[error("{name}: decompressed {got} bytes, expected {want}")]
    SizeMismatch {
        name: String,
        got: usize,
        want: usize,
    },
}

#[derive(Debug, Clone)]
pub struct Is3File {
    /// Directory-relative path using `/` separators, e.g. `prog/Data/billboard.dat`.
    pub path: String,
    pub size: u32,
    pub compressed_size: u32,
    pub offset: u32,
}

pub struct Is3Archive<'a> {
    data: &'a [u8],
    files: Vec<Is3File>,
}

fn u16_at(d: &[u8], o: usize) -> Result<u16, Error> {
    Ok(u16::from_le_bytes(
        d.get(o..o + 2).ok_or(Error::Truncated)?.try_into().unwrap(),
    ))
}
fn u32_at(d: &[u8], o: usize) -> Result<u32, Error> {
    Ok(u32::from_le_bytes(
        d.get(o..o + 4).ok_or(Error::Truncated)?.try_into().unwrap(),
    ))
}

impl<'a> Is3Archive<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, Error> {
        if u32_at(data, 0)? != MAGIC {
            return Err(Error::NotIs3);
        }
        let file_count = u16_at(data, 0x0C)? as usize;
        let toc = u32_at(data, 0x29)? as usize;
        let dir_count = u16_at(data, 0x31)? as usize;

        let mut p = toc;
        let mut dirs = Vec::with_capacity(dir_count);
        for _ in 0..dir_count {
            let rec_len = u16_at(data, p + 2)? as usize;
            let name_len = u16_at(data, p + 4)? as usize;
            let name = data.get(p + 6..p + 6 + name_len).ok_or(Error::Truncated)?;
            dirs.push(
                String::from_utf8_lossy(name)
                    .trim_end_matches('\0')
                    .replace('\\', "/"),
            );
            p += rec_len;
        }

        let mut files = Vec::with_capacity(file_count);
        for _ in 0..file_count {
            let (file, rec_len) = parse_file(data, p, &dirs)?;
            files.push(file);
            p += rec_len;
        }
        Ok(Self { data, files })
    }

    pub fn files(&self) -> &[Is3File] {
        &self.files
    }

    pub fn extract(&self, f: &Is3File) -> Result<Vec<u8>, Error> {
        let start = f.offset as usize;
        let src = self
            .data
            .get(start..start + f.compressed_size as usize)
            .ok_or(Error::Truncated)?;
        let out = explode(src, f.size as usize)?;
        if out.len() != f.size as usize {
            return Err(Error::SizeMismatch {
                name: f.path.clone(),
                got: out.len(),
                want: f.size as usize,
            });
        }
        Ok(out)
    }
}

/// File record: `u8 volume, u16 dir_index, u32 size, u32 compressed_size, u32 offset,
/// u16 dos_date, u16 dos_time, u32 attributes, u16 record_len, u32 unknown, u8 name_len, name`.
fn parse_file(d: &[u8], p: usize, dirs: &[String]) -> Result<(Is3File, usize), Error> {
    let dir = dirs
        .get(u16_at(d, p + 1)? as usize)
        .ok_or(Error::Truncated)?;
    let rec_len = u16_at(d, p + 23)? as usize;
    let name_len = *d.get(p + 29).ok_or(Error::Truncated)? as usize;
    let name = String::from_utf8_lossy(d.get(p + 30..p + 30 + name_len).ok_or(Error::Truncated)?)
        .into_owned();
    if rec_len == 0 {
        return Err(Error::Truncated);
    }
    let path = if dir.is_empty() {
        name
    } else {
        format!("{dir}/{name}")
    };
    Ok((
        Is3File {
            path,
            size: u32_at(d, p + 3)?,
            compressed_size: u32_at(d, p + 7)?,
            offset: u32_at(d, p + 11)?,
        },
        rec_len,
    ))
}
