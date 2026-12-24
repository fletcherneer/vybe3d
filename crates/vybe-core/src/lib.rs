//! vybe3d's document model, free of any UI or GPU code so the editor, the command line and the
//! future CPU renderer all share it: meshes and the basic shapes ([`mesh`]), the scene of
//! objects under a sky with its undo history ([`scene`]), their surfaces ([`material`]), the camera ([`camera`]), `.vybe`
//! project files ([`project`]), and loading models and terrains ([`import`], [`assets`]).

pub mod assets;
pub mod br3;
pub mod camera;
pub mod csg;
pub mod error;
pub mod import;
pub mod material;
pub mod mesh;
pub mod names;
pub mod plane;
pub mod project;
pub mod scene;
pub mod terrain;

pub use error::{Context, Error, Result};
