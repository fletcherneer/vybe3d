//! Where object geometry comes from: the built-in shapes, the user's imported Bryce library,
//! and other files on disk. Meshes are cached and shared, so a model used many times, or
//! reopened, is loaded once.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::br3::SceneTextures;
use crate::error::{Result, ensure};
use crate::import;
use crate::mesh::{Mesh, Primitive};
use crate::project;
use crate::scene::Source;

#[derive(Default, Clone)]
pub struct AssetCache {
    /// The user's library folder (holds `cd/…`), if they have one.
    data_dir: Option<PathBuf>,
    meshes: HashMap<PathBuf, Arc<Mesh>>,
    primitives: HashMap<Primitive, Arc<Mesh>>,
}

impl AssetCache {
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        Self {
            data_dir,
            ..Self::default()
        }
    }

    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    pub fn primitive(&mut self, p: Primitive) -> Arc<Mesh> {
        self.primitives.entry(p).or_insert_with(|| p.mesh()).clone()
    }

    /// Loads a model or terrain file, or returns the copy already loaded.
    pub fn load(&mut self, path: &Path) -> Result<Arc<Mesh>> {
        if let Some(m) = self.meshes.get(path) {
            return Ok(m.clone());
        }
        let m = import::load(path)?;
        self.meshes.insert(path.to_path_buf(), m.clone());
        Ok(m)
    }

    /// Remembers a mesh loaded elsewhere (e.g. for a thumbnail), unless one is cached already.
    pub fn offer(&mut self, path: PathBuf, mesh: Arc<Mesh>) {
        self.meshes.entry(path).or_insert(mesh);
    }

    /// How a project should refer to geometry loaded from `path`: by its place in the library
    /// when it's in there (never copying Bryce data into projects), else embedded.
    pub fn source_for(&self, path: &Path) -> Source {
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if let Some(dir) = &self.data_dir
            && let Ok(rel) = canon(path).strip_prefix(canon(dir))
            && let Some(rel) = rel.to_str()
        {
            return Source::Library(rel.replace('\\', "/"));
        }
        Source::Embedded
    }
}

impl project::Assets for AssetCache {
    fn primitive(&mut self, p: Primitive) -> Arc<Mesh> {
        AssetCache::primitive(self, p)
    }

    fn library(&mut self, rel: &str) -> Result<Arc<Mesh>> {
        let Some(dir) = &self.data_dir else {
            crate::error::bail!("no Bryce library is set up");
        };
        // A terrain inside a scene file: cached under the whole reference.
        if let Some((file, id, _)) = crate::br3::geometry_reference(rel) {
            let key = safe_join(dir, rel)?;
            if let Some(m) = self.meshes.get(&key) {
                return Ok(m.clone());
            }
            // The object's other surfaces come with it: keep them, they'll be asked for next.
            for (cutter, m) in crate::br3::read_geometry(&safe_join(dir, file)?, id)? {
                let piece = match cutter {
                    Some(c) => format!("{file}#{id}/{c}"),
                    None => format!("{file}#{id}"),
                };
                self.meshes.insert(safe_join(dir, &piece)?, m);
            }
            return match self.meshes.get(&key) {
                Some(m) => Ok(m.clone()),
                None => crate::error::bail!("{file} has no geometry {id}"),
            };
        }
        let path = safe_join(dir, rel)?;
        self.load(&path)
    }

    fn scene_textures(&mut self, rel: &str) -> Result<SceneTextures> {
        let Some(dir) = &self.data_dir else {
            crate::error::bail!("no Bryce library is set up");
        };
        ensure!(
            crate::br3::holds_objects(Path::new(rel)),
            "{rel} isn't a scene file"
        );
        crate::br3::read_textures(&safe_join(dir, rel)?)
    }
}

/// Joins a project-supplied relative path onto `dir`, refusing anything that could escape it.
pub fn safe_join(dir: &Path, rel: &str) -> Result<PathBuf> {
    let rel = Path::new(rel);
    ensure!(
        !rel.as_os_str().is_empty() && rel.components().all(|c| matches!(c, Component::Normal(_))),
        "unsafe asset path {}",
        rel.display()
    );
    Ok(dir.join(rel))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Assets;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vybe-assets-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn safe_join_refuses_escapes() {
        assert!(safe_join(Path::new("d"), "cd/OBJ Models/x.obj").is_ok());
        for bad in ["../x", "/etc/passwd", "cd/../../x", ""] {
            assert!(safe_join(Path::new("d"), bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn meshes_are_cached_and_shared() {
        let d = temp_dir("cache");
        let p = d.join("cd").join("t.obj");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        let mut c = AssetCache::new(Some(d.clone()));
        let a = c.load(&p).unwrap();
        let b = c.library("cd/t.obj").unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert!(Arc::ptr_eq(
            &c.primitive(Primitive::Cube),
            &c.primitive(Primitive::Cube)
        ));
        // Offering a mesh for a path already loaded keeps the original.
        c.offer(p.clone(), Primitive::Cone.mesh());
        assert!(Arc::ptr_eq(&c.load(&p).unwrap(), &a));
        assert!(c.library("../t.obj").is_err());
        assert!(c.library("cd/missing.obj").is_err());
        assert!(c.library("cd/missing.br3#1").is_err());
        assert!(c.library("../x.br3#1").is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn sources_point_into_the_library() {
        let d = temp_dir("src");
        let inside = d.join("cd").join("m.obj");
        std::fs::create_dir_all(inside.parent().unwrap()).unwrap();
        std::fs::write(&inside, "").unwrap();
        let c = AssetCache::new(Some(d.clone()));
        assert_eq!(c.source_for(&inside), Source::Library("cd/m.obj".into()));
        assert_eq!(
            c.source_for(Path::new("/elsewhere/m.obj")),
            Source::Embedded
        );
        assert_eq!(AssetCache::default().source_for(&inside), Source::Embedded);
        assert!(AssetCache::default().library("cd/m.obj").is_err());
        let _ = std::fs::remove_dir_all(d);
    }
}
