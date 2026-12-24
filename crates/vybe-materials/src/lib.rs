//! Procedural textures: evaluates Bryce's Deep Texture Editor textures (`C3dTexture`) at a
//! point, giving a colour, a value (alpha) and a bump gradient. The algorithm and its evidence
//! are in `docs/formats/texture.md`; the decoder is `vybe_formats::texture`.

pub mod noise;
pub mod texture;

pub use noise::Tables;
pub use texture::{Env, Sample, TextureEval};
