//! The reference library: pictures the original rendered, and which scene each is of. It lives
//! in `re/bench/references/`: `library.json`, the pictures (PNG) in `renders/`, scenes that
//! aren't on the CD in `scenes/`, and whatever was replaced or removed in `old/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use vybe_core::assets::safe_join;
use vybe_render::Image;

use crate::{now, picture, time_name};

/// Where a reference's scene is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SceneFile {
    /// On the CD, by its path there.
    Cd(String),
    /// Copied into the library's `scenes/`.
    Own(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reference {
    pub scene: SceneFile,
    pub width: u32,
    pub height: u32,
    /// Fingerprints of the picture's pixels and the scene file, to notice changes.
    pub picture_hash: String,
    pub scene_hash: String,
    /// How the picture was made, e.g. "Bryce 3D under Wine".
    pub origin: String,
    /// Seconds since 1970.
    pub added: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Manifest {
    references: BTreeMap<String, Reference>,
    /// Cases whose reference isn't to be trusted, and why: shown, but left out of the averages.
    /// Preset previews can be flagged too.
    #[serde(default)]
    flags: BTreeMap<String, String>,
}

#[derive(Debug)]
pub struct Library {
    dir: PathBuf,
    cd: PathBuf,
    manifest: Manifest,
}

/// The state of a reference, as `refs list` and the report show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Good,
    /// A CD scene nobody has rendered yet.
    Missing,
    /// The picture or scene is gone, or isn't what was added.
    Broken(String),
}

impl Library {
    pub fn open(dir: &Path, cd: &Path) -> Result<Self> {
        let path = dir.join("library.json");
        let manifest = match std::fs::read(&path) {
            Ok(d) => {
                serde_json::from_slice(&d).with_context(|| format!("in {}", path.display()))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Manifest::default(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        Ok(Self {
            dir: dir.to_path_buf(),
            cd: cd.to_path_buf(),
            manifest,
        })
    }

    fn save(&self) -> Result<()> {
        crate::write_whole(
            &self.dir.join("library.json"),
            &serde_json::to_vec_pretty(&self.manifest)?,
        )
        .context("writing the reference library")
    }

    pub fn references(&self) -> impl Iterator<Item = (&str, &Reference)> {
        self.manifest
            .references
            .iter()
            .map(|(k, v)| (k.as_str(), v))
    }

    pub fn get(&self, id: &str) -> Option<&Reference> {
        self.manifest.references.get(id)
    }

    pub fn flag(&self, id: &str) -> Option<&str> {
        self.manifest.flags.get(id).map(String::as_str)
    }

    pub fn picture_path(&self, id: &str) -> PathBuf {
        self.dir.join("renders").join(format!("{id}.png"))
    }

    /// Where the original's Materials Lab picture of a preset goes: `index` is its place in
    /// the installed preset library `library`.
    pub fn material_path(&self, library: &str, index: usize) -> PathBuf {
        self.dir
            .join("materials")
            .join(library)
            .join(format!("{index:02}.png"))
    }

    /// Where the original's evaluator's picture of a texture preset goes (`refs textures`).
    pub fn texture_path(&self, library: &str, index: usize) -> PathBuf {
        self.dir
            .join("textures")
            .join(library)
            .join(format!("{index:02}.png"))
    }

    pub fn scene_path(&self, r: &Reference) -> Result<PathBuf> {
        Ok(match &r.scene {
            SceneFile::Cd(rel) => safe_join(&self.cd, rel)?,
            SceneFile::Own(rel) => safe_join(&self.dir.join("scenes"), rel)?,
        })
    }

    /// Every scene on the CD, by the id its reference has or would have.
    pub fn cd_scenes(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for p in crate::cases::files(&self.cd) {
            if vybe_core::br3::is_scene(&p)
                && let Ok(rel) = p.strip_prefix(&self.cd)
            {
                let rel = rel.to_string_lossy().replace('\\', "/");
                out.insert(cd_id(&rel), rel);
            }
        }
        out
    }

    /// Adds the original's render of `scene`: a file on the CD, or any other, which is copied
    /// in. An id that's taken needs `replace`; the old picture is kept in `old/`.
    pub fn add(
        &mut self,
        picture: &Path,
        scene: &Path,
        origin: &str,
        replace: bool,
    ) -> Result<String> {
        let img = picture::read(picture)?;
        ensure!(
            !picture::blank(&img),
            "{} is one flat colour, so the render failed",
            picture.display()
        );
        let data = std::fs::read(scene).with_context(|| format!("reading {}", scene.display()))?;
        ensure!(
            vybe_core::br3::is_scene(scene),
            "{} isn't a .br3 scene",
            scene.display()
        );
        let on_cd = scene
            .canonicalize()
            .ok()
            .zip(self.cd.canonicalize().ok())
            .and_then(|(s, cd)| {
                Some(
                    s.strip_prefix(cd)
                        .ok()?
                        .to_string_lossy()
                        .replace('\\', "/"),
                )
            });
        let (id, file) = match on_cd {
            Some(rel) => (cd_id(&rel), SceneFile::Cd(rel)),
            None => {
                let name = scene.file_name().unwrap_or_default().to_string_lossy();
                let id = format!("own__{}", without_extension(&name));
                (id, SceneFile::Own(name.into_owned()))
            }
        };
        if self.get(&id).is_some() {
            ensure!(
                replace,
                "there's already a reference for {id} (use --replace)"
            );
            self.retire(&id)?;
        }
        if let SceneFile::Own(name) = &file {
            crate::write_whole(&self.dir.join("scenes").join(name), &data)?;
        }
        picture::write_png(&self.picture_path(&id), &img)?;
        self.manifest.references.insert(
            id.clone(),
            Reference {
                scene: file,
                width: img.width,
                height: img.height,
                picture_hash: hash(&img.rgb),
                scene_hash: hash(&data),
                origin: origin.to_owned(),
                added: now(),
            },
        );
        self.save()?;
        Ok(id)
    }

    /// The CD scene a picture named after it (`folder__scene.bmp`) is of.
    pub fn scene_named(&self, picture: &Path) -> Option<PathBuf> {
        let stem = picture.file_stem()?.to_string_lossy().into_owned();
        Some(self.cd.join(self.cd_scenes().get(&stem)?))
    }

    /// Moves a reference's picture to `old/`.
    fn retire(&self, id: &str) -> Result<()> {
        let from = self.picture_path(id);
        if from.exists() {
            let old = self.dir.join("old");
            std::fs::create_dir_all(&old)?;
            let mut to = old.join(format!("{id}@{}.png", time_name(now())));
            let mut n = 2;
            while to.exists() {
                to = old.join(format!("{id}@{}-{n}.png", time_name(now())));
                n += 1;
            }
            std::fs::rename(&from, &to)
                .with_context(|| format!("moving {} to {}", from.display(), to.display()))?;
        }
        Ok(())
    }

    /// Takes a reference out of the library. Its picture is kept in `old/`.
    pub fn remove(&mut self, id: &str) -> Result<()> {
        ensure!(self.get(id).is_some(), "no reference called {id}");
        self.retire(id)?;
        self.manifest.references.remove(id);
        self.manifest.flags.remove(id);
        self.save()
    }

    /// Marks a case's reference as not to be trusted, or with `None` trusts it again.
    pub fn set_flag(&mut self, id: &str, why: Option<&str>) -> Result<()> {
        match why {
            Some(w) => {
                ensure!(!w.trim().is_empty(), "say why it can't be trusted");
                self.manifest
                    .flags
                    .insert(id.to_owned(), w.trim().to_owned());
            }
            None => {
                if self.manifest.flags.remove(id).is_none() {
                    bail!("{id} isn't flagged");
                }
            }
        }
        self.save()
    }

    /// Every reference and every CD scene without one, checked against the files.
    pub fn status(&self) -> BTreeMap<String, Status> {
        let mut out: BTreeMap<String, Status> = self
            .cd_scenes()
            .into_keys()
            .map(|id| (id, Status::Missing))
            .collect();
        for (id, r) in self.references() {
            let s = match self.check(id, r) {
                Ok(()) => Status::Good,
                Err(e) => Status::Broken(format!("{e:#}")),
            };
            out.insert(id.to_owned(), s);
        }
        out
    }

    fn check(&self, id: &str, r: &Reference) -> Result<()> {
        self.picture(id, r)?;
        let scene = self.scene_path(r)?;
        let data = std::fs::read(&scene).with_context(|| format!("reading {}", scene.display()))?;
        ensure!(
            hash(&data) == r.scene_hash,
            "the scene has changed since it was rendered"
        );
        Ok(())
    }

    /// The reference picture, if it's still the one that was added.
    pub fn picture(&self, id: &str, r: &Reference) -> Result<Image> {
        let img = picture::read(&self.picture_path(id))?;
        ensure!(
            hash(&img.rgb) == r.picture_hash,
            "the picture has changed since it was added"
        );
        Ok(img)
    }
}

/// `Folder/Scene.br3` → `Folder__Scene`, the names `re/bryce-wine` gives its renders.
fn cd_id(rel: &str) -> String {
    without_extension(rel).replace('/', "__")
}

fn without_extension(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// 64-bit FNV-1a: enough to notice a change, which is all it's for.
fn hash(data: &[u8]) -> String {
    let h = data.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{h:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    /// A "CD" with one scene, a picture of it and an empty library.
    fn setup(name: &str) -> (Temp, Library, PathBuf) {
        let dir = std::env::temp_dir().join(format!("vybe-bench-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(dir.join("cd/Some Folder")).unwrap();
        std::fs::write(dir.join("cd/Some Folder/My v1.5 scene.br3"), "scene").unwrap();
        let pic = dir.join("Some Folder__My v1.5 scene.png");
        write(&pic, 200);
        let lib = Library::open(&dir.join("refs"), &dir.join("cd")).unwrap();
        (Temp(dir), lib, pic)
    }

    fn write(path: &Path, red: u8) {
        let mut img = Image::new(4, 2);
        img.rgb[0] = red;
        picture::write_png(path, &img).unwrap();
    }

    const ID: &str = "Some Folder__My v1.5 scene";

    #[test]
    fn a_cd_scene_goes_from_missing_to_good_and_survives_reopening() {
        let (t, mut lib, pic) = setup("add");
        assert_eq!(lib.status()[ID], Status::Missing);
        let scene = lib.scene_named(&pic).unwrap();
        assert_eq!(lib.add(&pic, &scene, "test", false).unwrap(), ID);
        let lib = Library::open(&t.0.join("refs"), &t.0.join("cd")).unwrap();
        assert_eq!(lib.status()[ID], Status::Good);
        let r = lib.get(ID).unwrap();
        assert_eq!((r.width, r.height), (4, 2));
        assert_eq!(lib.scene_path(r).unwrap(), scene);
        assert_eq!(lib.scene_named(Path::new("nothing.bmp")), None);
    }

    #[test]
    fn replacing_needs_saying_so_and_keeps_the_old_picture() {
        let (t, mut lib, pic) = setup("replace");
        let scene = lib.scene_named(&pic).unwrap();
        lib.add(&pic, &scene, "test", false).unwrap();
        write(&pic, 9);
        assert!(lib.add(&pic, &scene, "test", false).is_err());
        lib.add(&pic, &scene, "test", true).unwrap();
        lib.add(&pic, &scene, "test", true).unwrap();
        lib.remove(ID).unwrap();
        assert!(lib.remove(ID).is_err());
        assert_eq!(std::fs::read_dir(t.0.join("refs/old")).unwrap().count(), 3);
        assert_eq!(lib.status()[ID], Status::Missing);
    }

    #[test]
    fn a_scene_from_elsewhere_is_copied_in() {
        let (t, mut lib, pic) = setup("own");
        let scene = t.0.join("mine.br3");
        std::fs::write(&scene, "mine").unwrap();
        let id = lib.add(&pic, &scene, "test", false).unwrap();
        assert_eq!(id, "own__mine");
        std::fs::remove_file(&scene).unwrap();
        assert_eq!(lib.status()[&id], Status::Good);
    }

    #[test]
    fn changed_files_and_bad_pictures_are_caught() {
        let (t, mut lib, pic) = setup("broken");
        let scene = lib.scene_named(&pic).unwrap();
        lib.add(&pic, &scene, "test", false).unwrap();
        std::fs::write(&scene, "other").unwrap();
        assert!(matches!(&lib.status()[ID], Status::Broken(w) if w.contains("scene has changed")));
        write(&lib.picture_path(ID), 1);
        assert!(
            matches!(&lib.status()[ID], Status::Broken(w) if w.contains("picture has changed"))
        );
        picture::write_png(&pic, &Image::new(4, 4)).unwrap();
        assert!(lib.add(&pic, &scene, "test", true).is_err(), "blank");
        assert!(lib.add(&pic, &pic, "test", true).is_err(), "not a scene");
        std::fs::write(t.0.join("refs/library.json"), "nonsense").unwrap();
        assert!(Library::open(&t.0.join("refs"), &t.0.join("cd")).is_err());
    }

    #[test]
    fn a_library_cannot_point_outside_itself() {
        let (_t, mut lib, pic) = setup("escape");
        let scene = lib.scene_named(&pic).unwrap();
        lib.add(&pic, &scene, "test", false).unwrap();
        let mut r = lib.get(ID).unwrap().clone();
        for bad in ["../x.br3", "/etc/passwd"] {
            r.scene = SceneFile::Own(bad.into());
            assert!(lib.scene_path(&r).is_err(), "{bad}");
        }
    }

    #[test]
    fn flags_need_a_reason_and_can_be_lifted() {
        let (_t, mut lib, _) = setup("flags");
        assert!(lib.set_flag(ID, Some("  ")).is_err());
        lib.set_flag(ID, Some("half of it is missing")).unwrap();
        assert_eq!(lib.flag(ID), Some("half of it is missing"));
        lib.set_flag(ID, None).unwrap();
        assert_eq!(lib.flag(ID), None);
        assert!(lib.set_flag(ID, None).is_err());
    }
}
