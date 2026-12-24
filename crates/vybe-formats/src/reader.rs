use crate::Rgb;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Container(#[from] vybe_ccmf::Error),
    #[error("{class}: payload is {got} bytes, need at least {need}")]
    TooShort {
        class: &'static str,
        got: usize,
        need: usize,
    },
    #[error("{class}: unsupported version {version} at offset {offset:#x}")]
    Version {
        class: &'static str,
        version: u32,
        offset: usize,
    },
    #[error("preview image: {0}")]
    Preview(&'static str),
    #[error("{class}: unknown byte-order marker {marker:#x}")]
    ByteOrder { class: &'static str, marker: u32 },
    /// A scene's structure doesn't hold together (missing tree, group cycle, …).
    #[error("scene: {0}")]
    Scene(String),
}

/// Bounds-checked view over one payload. Offsets are absolute in the payload.
/// Windows Bryce writes little-endian; Mac Bryce writes big-endian. Every field is swapped
/// individually by its own width, exactly like the original reader does.
pub(crate) struct Payload<'a> {
    pub class: &'static str,
    pub data: &'a [u8],
    big_endian: bool,
}

/// Size of the common object header every C3d payload starts with:
/// `u32 byte_order_marker (LE 1 on Windows, 0 on Mac), u32 version, char name[256]`.
pub(crate) const OBJECT_HEADER: usize = 0x108;

impl<'a> Payload<'a> {
    pub fn new(class: &'static str, data: &'a [u8], need: usize) -> crate::Result<Self> {
        if data.len() < need {
            return Err(Error::TooShort {
                class,
                got: data.len(),
                need,
            });
        }
        let marker: [u8; 4] = data[..4].try_into().expect("length checked above");
        let big_endian = match marker {
            [1, 0, 0, 0] => false,
            // Mac files carry 0 here; the original reader swaps whenever it isn't LE 1.
            [0, 0, 0, 0] | [0, 0, 0, 1] => true,
            _ => {
                return Err(Error::ByteOrder {
                    class,
                    marker: u32::from_le_bytes(marker),
                });
            }
        };
        Ok(Self {
            class,
            data,
            big_endian,
        })
    }

    fn bytes<const N: usize>(&self, o: usize) -> [u8; N] {
        // Callers validate the payload length up front, so this cannot go out of bounds.
        self.data[o..o + N]
            .try_into()
            .expect("length checked in Payload::new")
    }
    /// Whether fields are big-endian (a Mac file).
    pub fn big_endian(&self) -> bool {
        self.big_endian
    }
    pub fn u32(&self, o: usize) -> u32 {
        let b = self.bytes(o);
        if self.big_endian {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        }
    }
    pub fn f32(&self, o: usize) -> f32 {
        f32::from_bits(self.u32(o))
    }
    pub fn f64(&self, o: usize) -> f64 {
        let b = self.bytes(o);
        if self.big_endian {
            f64::from_be_bytes(b)
        } else {
            f64::from_le_bytes(b)
        }
    }
    pub fn rgb(&self, o: usize) -> Rgb {
        Rgb([self.f32(o), self.f32(o + 4), self.f32(o + 8)])
    }
    pub fn vec3d(&self, o: usize) -> [f64; 3] {
        [self.f64(o), self.f64(o + 8), self.f64(o + 16)]
    }
    /// NUL-terminated Latin-1 string.
    pub fn cstr(&self, o: usize, max: usize) -> String {
        let b = &self.data[o..(o + max).min(self.data.len())];
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        b[..end].iter().map(|&c| c as char).collect()
    }
    pub fn expect_version(&self, o: usize, ok: &[u32]) -> crate::Result<u32> {
        let version = self.u32(o);
        if ok.contains(&version) {
            Ok(version)
        } else {
            Err(Error::Version {
                class: self.class,
                version,
                offset: o,
            })
        }
    }
    /// Object name from the common header.
    pub fn object_name(&self) -> String {
        self.cstr(8, 256)
    }
}
