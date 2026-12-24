//! Decoders for Bryce file payloads (CCmF class serializations) and the CD's standard media.
//! Field layouts are documented in `docs/formats/`.

pub mod dxf;
pub mod material;
pub mod pe;
pub mod picture;
pub mod preview;
mod reader;
pub mod scene;
pub mod sky;
pub mod texture;
pub mod tiff;

pub use reader::Error;
pub type Result<T> = std::result::Result<T, Error>;

/// Linear RGB colour as stored by Bryce (three `f32`, nominally 0..1).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Rgb(pub [f32; 3]);
