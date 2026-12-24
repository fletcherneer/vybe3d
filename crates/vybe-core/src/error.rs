//! The crate's error type. Messages read like a chain of causes: `{context}: {cause}`, with the
//! causes reachable through [`std::error::Error::source`] as usual.

use std::fmt::Display;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A problem described in our own words (bad data, unsupported input).
    #[error("{0}")]
    Invalid(String),
    /// What we were doing when `source` happened, e.g. "can't open scene.vybe".
    #[error("{context}")]
    Context {
        context: String,
        #[source]
        source: Box<Error>,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Zip(#[from] zip::result::ZipError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Obj(#[from] tobj::LoadError),
    #[error(transparent)]
    Dxf(#[from] vybe_formats::dxf::DxfError),
    #[error(transparent)]
    Tiff(#[from] vybe_formats::tiff::TiffError),
    /// A Bryce file that doesn't decode.
    #[error(transparent)]
    Bryce(#[from] vybe_formats::Error),
    #[error(transparent)]
    Image(#[from] image::ImageError),
    #[error(transparent)]
    PngDecode(#[from] png::DecodingError),
    #[error(transparent)]
    PngEncode(#[from] png::EncodingError),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// The message with every cause after it: "can't open x.vybe: No such file or directory".
    pub fn chain(&self) -> String {
        let mut s = self.to_string();
        let mut cur: Option<&dyn std::error::Error> = std::error::Error::source(self);
        while let Some(e) = cur {
            s.push_str(": ");
            s.push_str(&e.to_string());
            cur = e.source();
        }
        s
    }
}

/// Adds what we were doing to an error, or turns a missing value into one.
pub trait Context<T> {
    fn context(self, msg: impl Display) -> Result<T>;
    fn with_context<M: Display>(self, f: impl FnOnce() -> M) -> Result<T>;
}

impl<T, E: Into<Error>> Context<T> for std::result::Result<T, E> {
    fn context(self, msg: impl Display) -> Result<T> {
        self.map_err(|e| Error::Context {
            context: msg.to_string(),
            source: Box::new(e.into()),
        })
    }

    fn with_context<M: Display>(self, f: impl FnOnce() -> M) -> Result<T> {
        self.map_err(|e| Error::Context {
            context: f().to_string(),
            source: Box::new(e.into()),
        })
    }
}

impl<T> Context<T> for Option<T> {
    fn context(self, msg: impl Display) -> Result<T> {
        self.ok_or_else(|| Error::Invalid(msg.to_string()))
    }

    fn with_context<M: Display>(self, f: impl FnOnce() -> M) -> Result<T> {
        self.ok_or_else(|| Error::Invalid(f().to_string()))
    }
}

/// Returns early with an [`Error::Invalid`] built like `format!`.
macro_rules! bail {
    ($($t:tt)*) => {
        return Err($crate::error::Error::Invalid(format!($($t)*)))
    };
}

/// Bails unless the condition holds.
macro_rules! ensure {
    ($cond:expr, $($t:tt)*) => {
        if !$cond {
            $crate::error::bail!($($t)*);
        }
    };
}

pub(crate) use {bail, ensure};

#[cfg(test)]
mod tests {
    use super::*;

    fn fails() -> Result<()> {
        ensure!(1 + 1 == 3, "maths is broken: {}", 2);
        Ok(())
    }

    #[test]
    fn messages_chain_their_causes() {
        let io = std::io::Error::new(std::io::ErrorKind::NotFound, "no such file");
        let e = Err::<(), _>(io)
            .context("reading a.obj")
            .context("can't open project")
            .unwrap_err();
        assert_eq!(e.to_string(), "can't open project");
        assert_eq!(e.chain(), "can't open project: reading a.obj: no such file");
        assert_eq!(fails().unwrap_err().chain(), "maths is broken: 2");
        let none: Option<u8> = None;
        assert_eq!(none.context("missing").unwrap_err().chain(), "missing");
    }
}
