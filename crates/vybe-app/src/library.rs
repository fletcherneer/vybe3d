//! Finds the imported Bryce data, and loads its preset libraries: skies (`.bsk`) and materials
//! (`.mat`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use vybe_ccmf::CcmfFile;
use vybe_core::plane::PlaneKind;
use vybe_core::project::PresetRef;
use vybe_core::scene::Scene;
use vybe_formats::material::MaterialPreset;
use vybe_formats::material::TextureRef;
use vybe_formats::preview::Preview;
use vybe_formats::scene::ModelPreset;
use vybe_formats::sky::SkyPreset;

/// A preset of any kind: what the Library panel needs to list and find one.
pub trait Preset {
    fn name(&self) -> &str;
    /// Resource id in its library file: unique there, unlike the name.
    fn id(&self) -> u32;
    /// Bryce's own render of the preset.
    fn preview(&self) -> Option<&Preview>;
}

impl Preset for SkyPreset {
    fn name(&self) -> &str {
        &self.name
    }
    fn id(&self) -> u32 {
        self.id
    }
    fn preview(&self) -> Option<&Preview> {
        self.preview.as_ref()
    }
}

impl Preset for MaterialPreset {
    fn name(&self) -> &str {
        &self.name
    }
    fn id(&self) -> u32 {
        self.id
    }
    fn preview(&self) -> Option<&Preview> {
        self.preview.as_ref()
    }
}

impl Preset for ModelPreset {
    fn name(&self) -> &str {
        &self.name
    }
    fn id(&self) -> u32 {
        self.id
    }
    fn preview(&self) -> Option<&Preview> {
        self.preview.as_ref()
    }
}

/// One preset file.
pub struct PresetLibrary<P> {
    /// Display name, e.g. "Sky Presets" or "Metals". Unique among libraries of its kind, so a
    /// project can name the library a preset came from.
    pub name: String,
    /// The file it was read from.
    pub file: PathBuf,
    pub presets: Vec<P>,
}

pub type SkyLibrary = PresetLibrary<SkyPreset>;
pub type MaterialLibrary = PresetLibrary<MaterialPreset>;
pub type ModelLibrary = PresetLibrary<ModelPreset>;

/// Loads the model lists of every object library (`.obp`) under `root`.
pub fn load_model_libraries(root: &Path) -> (Vec<ModelLibrary>, Vec<String>) {
    load(root, "obp", vybe_formats::scene::read_library)
}

/// The first preset named `name` (ignoring case and surrounding spaces) in any library.
pub fn find_by_name<P: Preset>(
    libraries: &[PresetLibrary<P>],
    name: &str,
) -> Option<(usize, usize)> {
    let want = name.trim().to_lowercase();
    libraries.iter().enumerate().find_map(|(li, l)| {
        l.presets
            .iter()
            .position(|p| p.name().trim().to_lowercase() == want)
            .map(|pi| (li, pi))
    })
}

/// Where the preset `r` names is: by library name, then resource id, so it survives reloads
/// and tells apart presets that share a name. A reference without an id (an older project),
/// or whose id is gone, takes the first preset with its name.
pub fn find_preset<P: Preset>(
    libraries: &[PresetLibrary<P>],
    r: &PresetRef,
) -> Option<(usize, usize)> {
    let l = libraries.iter().position(|l| l.name == r.library)?;
    let presets = &libraries[l].presets;
    let i =
        r.id.and_then(|id| {
            presets
                .iter()
                .position(|p| p.id() == id && p.name() == r.name)
        })
        .or_else(|| presets.iter().position(|p| p.name() == r.name))?;
    Some((l, i))
}

/// The words in a material library's name that say it was made for a kind of plane (Bryce's
/// "Clouds&Fogs", "Waters&Liquids"). The ground has none: any material suits it.
fn plane_library_words(kind: PlaneKind) -> &'static [&'static str] {
    match kind {
        PlaneKind::Cloud => &["cloud", "fog"],
        PlaneKind::Water => &["water"],
        PlaneKind::Ground => &[],
    }
}

/// Whether a material library was made for a kind of plane, judging by its name.
pub fn made_for_plane(library: &str, kind: PlaneKind) -> bool {
    let name = library.to_lowercase();
    plane_library_words(kind).iter().any(|w| name.contains(w))
}

/// The material a new plane of `kind` starts with: the first preset of the first library made
/// for it, if any.
pub fn plane_preset(libraries: &[MaterialLibrary], kind: PlaneKind) -> Option<(usize, usize)> {
    libraries
        .iter()
        .position(|l| made_for_plane(&l.name, kind) && !l.presets.is_empty())
        .map(|l| (l, 0))
}

/// Material flag bits that select a volume mode (`docs/formats/material.md`, word 1).
const VOLUME_MODE_BITS: u32 = 0x700;

/// A volume material: it fills its object (cloud, smoke) instead of colouring its surface.
pub fn is_volume(m: &vybe_formats::material::Material) -> bool {
    m.flags & VOLUME_MODE_BITS != 0
}

const CLOUD_NOTE: &str = "Made for cloud planes: add one from Shapes › Infinite planes.";
const WATER_NOTE: &str = "Made for water planes: add one from Shapes › Infinite planes.";
const VOLUME_NOTE: &str = "Volume materials fill an object with cloud or smoke, best a flat \
     box. vybe3d doesn't draw volumes yet, so they look plain for now.";

/// A note shown with a material library about where its materials belong, if it has one.
pub fn material_library_note(lib: &MaterialLibrary) -> Option<&'static str> {
    if made_for_plane(&lib.name, PlaneKind::Cloud) {
        Some(CLOUD_NOTE)
    } else if made_for_plane(&lib.name, PlaneKind::Water) {
        Some(WATER_NOTE)
    } else if !lib.presets.is_empty() && lib.presets.iter().all(|p| is_volume(&p.material)) {
        Some(VOLUME_NOTE)
    } else {
        None
    }
}

/// A tip for the status line when a material goes on an object it wasn't made for: a cloud or
/// water material on anything but its plane, a volume material on a plane.
pub fn material_tip(
    library: &str,
    preset: &MaterialPreset,
    target: Option<PlaneKind>,
) -> Option<&'static str> {
    if is_volume(&preset.material) {
        return Some(VOLUME_NOTE);
    }
    [PlaneKind::Cloud, PlaneKind::Water]
        .into_iter()
        .find(|&k| made_for_plane(library, k) && target != Some(k))
        .map(|k| match k {
            PlaneKind::Cloud => CLOUD_NOTE,
            _ => WATER_NOTE,
        })
}

/// Where the imported program files keep the Bryce executable (the texture noise tables).
const BRYCE_EXE: &str = "prog/Bryce 3D.exe";

/// Bryce's texture noise tables, read from the user's own copy of the program in the library.
/// `None` when the library has no program files or they aren't the expected version.
pub fn load_texture_tables(dir: &Path) -> Option<vybe_materials::Tables> {
    let exe = std::fs::read(dir.join(BRYCE_EXE)).ok()?;
    vybe_formats::pe::bryce_texture_tables(&exe)
        .ok()
        .map(|t| vybe_materials::Tables::from_bryce(&t))
}

/// Where the imported program files keep the moon's picture.
const MOON_FILE: &str = "prog/Data/moonimage.dat";

/// Bryce's picture of the moon, from the user's own copy in the library.
pub fn load_moon(dir: &Path) -> Option<Arc<vybe_formats::preview::Preview>> {
    let data = std::fs::read(dir.join(MOON_FILE)).ok()?;
    let file = vybe_ccmf::CcmfFile::parse(data).ok()?;
    vybe_formats::picture::moon_image(&file).ok().map(Arc::new)
}

/// The value of a `--flag value` command-line option.
pub fn option(flag: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == flag {
            return args.next();
        }
    }
    None
}

/// Options that take a value; their values aren't files to import.
const VALUE_OPTIONS: [&str; 5] = ["--data", "--sky", "--material", "--export", "--size"];

/// Where the imported Bryce data lives: `--data <dir>`, then `$VYBE_DATA`, then the folder
/// chosen in Preferences, then the library
/// `vybe3d import` made in the standard location, then a developer's `./re/extracted`.
pub fn find_data_dir(chosen: Option<&Path>) -> Option<PathBuf> {
    if let Some(d) = option("--data") {
        return Some(PathBuf::from(d));
    }
    if let Some(d) = std::env::var_os("VYBE_DATA") {
        return Some(PathBuf::from(d));
    }
    if let Some(d) = chosen.filter(|d| d.is_dir()) {
        return Some(d.to_path_buf());
    }
    if let Some(d) = vybe_import::default_library_dir().filter(|d| vybe_import::is_library(d)) {
        return Some(d);
    }
    let local = PathBuf::from("re/extracted");
    local.is_dir().then_some(local)
}

/// Files named on the command line (`vybe3d model.obj terrain.tif`), to import at startup.
pub fn startup_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if VALUE_OPTIONS.contains(&a.as_str()) {
            args.next();
        } else if !a.starts_with("--") {
            out.push(PathBuf::from(a));
        }
    }
    out
}

fn walk(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, ext, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) {
            out.push(p);
        }
    }
}

/// Loads every `.bsk` under `root`. Files that fail to parse are reported, not fatal.
pub fn load_skies(root: &Path) -> (Vec<SkyLibrary>, Vec<String>) {
    load(root, "bsk", vybe_formats::sky::read_library)
}

/// Loads every `.mat` under `root`, the same way.
pub fn load_materials(root: &Path) -> (Vec<MaterialLibrary>, Vec<String>) {
    load(root, "mat", vybe_formats::material::read_library)
}

fn load<P>(
    root: &Path,
    ext: &str,
    read: fn(&CcmfFile) -> vybe_formats::Result<Vec<P>>,
) -> (Vec<PresetLibrary<P>>, Vec<String>) {
    let mut files = Vec::new();
    walk(root, ext, &mut files);
    files.sort_by_key(|p| library_order(p));
    let (mut libs, mut errors) = (Vec::new(), Vec::new());
    for p in files {
        let name = p
            .file_stem()
            .map(|s| s.to_string_lossy().trim().to_owned())
            .unwrap_or_default();
        let result = std::fs::read(&p)
            .map_err(|e| e.to_string())
            .and_then(|d| CcmfFile::parse(d).map_err(|e| e.to_string()))
            .and_then(|f| read(&f).map_err(|e| e.to_string()));
        match result {
            Ok(presets) if !presets.is_empty() => libs.push(PresetLibrary {
                name,
                file: p,
                presets,
            }),
            Ok(_) => {}
            Err(e) => errors.push(format!("{}: {e}", p.display())),
        }
    }
    let names = unique_names(libs.iter().map(|l| l.name.clone()).collect());
    for (l, n) in libs.iter_mut().zip(names) {
        l.name = n;
    }
    (libs, errors)
}

/// The order libraries are listed in: the ones Bryce installs (`prog/`, e.g. "Sky Presets",
/// "Metals") before the extras on the CD, then numbers in numeric order ("Sky 2" before
/// "Sky 10"), then by name.
fn library_order(p: &Path) -> (bool, bool, u32, String) {
    let s = p.to_string_lossy().to_lowercase().replace('\\', "/");
    let num: u32 = p
        .file_stem()
        .map(|f| {
            f.to_string_lossy()
                .chars()
                .filter(char::is_ascii_digit)
                .collect::<String>()
        })
        .and_then(|d| d.parse().ok())
        .unwrap_or(0);
    let installed = s.contains("/prog/") || s.starts_with("prog/");
    (!installed, !s.contains("presets"), num, s)
}

/// Makes names unique by numbering repeats ("Complex fx", "Complex fx 2"): the CD has two
/// different libraries of the same name. The first keeps its name, so earlier projects relink.
fn unique_names(names: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(names.len());
    for n in names {
        let mut name = n.clone();
        let mut k = 2;
        while out.contains(&name) {
            name = format!("{n} {k}");
            k += 1;
        }
        out.push(name);
    }
    out
}

/// Gives a sky the cloud textures its preset carries, which projects don't store.
pub fn restore_clouds(scene: &mut Scene, skies: &[SkyLibrary]) {
    let Some(sky) = &mut scene.sky else { return };
    let Some((l, i)) = sky.preset.as_ref().and_then(|p| find_preset(skies, p)) else {
        return;
    };
    for (slot, texture) in sky.clouds.iter_mut().zip(&skies[l].presets[i].clouds) {
        if slot.is_none() {
            slot.clone_from(texture);
        }
    }
}

/// Gives materials the pictures their preset carries, which projects don't store.
pub fn restore_pictures(scene: &mut Scene, materials: &[MaterialLibrary]) {
    for o in &mut scene.objects {
        let m = &mut o.material;
        let Some((l, i)) = m.preset.as_ref().and_then(|p| find_preset(materials, p)) else {
            continue;
        };
        for (id, picture) in &materials[l].presets[i].pictures {
            let used = m.material.textures().any(|t| t == TextureRef::Picture(*id));
            if used && m.picture(*id).is_none() {
                m.pictures.push((*id, picture.clone()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_core::material::ObjectMaterial;

    fn materials(name: &str, flags: &[u32]) -> MaterialLibrary {
        PresetLibrary {
            file: Default::default(),
            name: name.into(),
            presets: flags
                .iter()
                .enumerate()
                .map(|(i, &f)| MaterialPreset {
                    pictures: Vec::new(),
                    id: i as u32,
                    name: format!("M{i}"),
                    material: vybe_formats::material::Material {
                        flags: f,
                        ..Default::default()
                    },
                    preview: None,
                    textures: Vec::new(),
                })
                .collect(),
        }
    }

    #[test]
    fn preset_pictures_come_back_after_opening_a_project() {
        use vybe_formats::material::Source;
        use vybe_formats::picture::{Picture, PictureTexture};

        let picture = Picture {
            texture: PictureTexture {
                name: "bricks".into(),
                mapping: 2,
                mirrored: false,
                scale: [0.04; 3],
                offset: [0.0; 3],
                image: 5,
            },
            image: std::sync::Arc::new(vybe_formats::preview::Preview {
                width: 1,
                height: 1,
                rgb: vec![[1, 2, 3]],
                mask: vec![255],
            }),
        };
        let mut libs = [materials("Metals", &[0x40])];
        let preset = &mut libs[0].presets[0];
        preset.material.diffuse_color.source = Source::Column(0);
        preset.material.diffuse_color.textures[0] = Some(TextureRef::Picture(5));
        preset.pictures = vec![(5, picture.clone())];

        let mut object =
            vybe_core::scene::Object::new("a", vybe_core::mesh::Primitive::Cube.mesh(), 1.0);
        object.material = ObjectMaterial::from_preset("Metals", &libs[0].presets[0]);
        // As a project loads it: the preset is named, its picture isn't stored.
        object.material.pictures.clear();
        let mut scene = Scene::default();
        scene.objects.push(object);
        restore_pictures(&mut scene, &libs);
        restore_pictures(&mut scene, &libs);
        assert_eq!(scene.objects[0].material.pictures, [(5, picture)]);

        // An unknown preset is left alone.
        scene.objects[0].material.pictures.clear();
        restore_pictures(&mut scene, &[]);
        assert!(scene.objects[0].material.pictures.is_empty());
    }

    #[test]
    fn libraries_made_for_planes_are_recognised_by_name() {
        assert!(made_for_plane("Clouds&Fogs", PlaneKind::Cloud));
        assert!(made_for_plane("Fog Banks", PlaneKind::Cloud));
        assert!(made_for_plane("Waters&Liquids", PlaneKind::Water));
        assert!(!made_for_plane("Metals", PlaneKind::Cloud));
        assert!(
            !made_for_plane("Planes & Terrains", PlaneKind::Ground),
            "any material suits it"
        );
        let libs = [
            materials("Metals", &[0]),
            materials("Waters&Liquids", &[0, 0]),
            materials("Clouds&Fogs", &[]),
            materials("Clouds 2", &[0]),
        ];
        assert_eq!(plane_preset(&libs, PlaneKind::Water), Some((1, 0)));
        assert_eq!(
            plane_preset(&libs, PlaneKind::Cloud),
            Some((3, 0)),
            "skips an empty one"
        );
        assert_eq!(plane_preset(&libs, PlaneKind::Ground), None);
        assert_eq!(plane_preset(&[], PlaneKind::Cloud), None);
    }

    #[test]
    fn materials_say_where_they_belong() {
        assert_eq!(
            material_library_note(&materials("Clouds&Fogs", &[0])),
            Some(CLOUD_NOTE)
        );
        assert_eq!(
            material_library_note(&materials("Waters&Liquids", &[0])),
            Some(WATER_NOTE)
        );
        assert_eq!(
            material_library_note(&materials("Volume", &[0x100, 0x200])),
            Some(VOLUME_NOTE)
        );
        assert_eq!(
            material_library_note(&materials("Mixed", &[0x100, 0])),
            None
        );
        assert_eq!(material_library_note(&materials("Metals", &[0x48])), None);
        assert_eq!(material_library_note(&materials("Empty", &[])), None);

        let cloud = &materials("Clouds&Fogs", &[0x48]).presets[0];
        assert_eq!(material_tip("Clouds&Fogs", cloud, None), Some(CLOUD_NOTE));
        assert_eq!(
            material_tip("Clouds&Fogs", cloud, Some(PlaneKind::Water)),
            Some(CLOUD_NOTE)
        );
        assert_eq!(
            material_tip("Clouds&Fogs", cloud, Some(PlaneKind::Cloud)),
            None
        );
        assert_eq!(
            material_tip("Waters&Liquids", cloud, Some(PlaneKind::Water)),
            None
        );
        let volume = &materials("Volume", &[0x140]).presets[0];
        assert_eq!(material_tip("Volume", volume, None), Some(VOLUME_NOTE));
        assert_eq!(
            material_tip("Metals", &materials("Metals", &[0]).presets[0], None),
            None
        );
    }
    use vybe_formats::sky::Sky;

    fn sky(name: &str) -> SkyPreset {
        SkyPreset {
            id: 0,
            name: name.into(),
            sky: Sky::default(),
            sun: None,
            clouds: [None, None],
            preview: None,
        }
    }

    fn lib(name: &str, presets: &[&str]) -> SkyLibrary {
        PresetLibrary {
            file: Default::default(),
            name: name.into(),
            presets: presets
                .iter()
                .enumerate()
                .map(|(i, p)| SkyPreset {
                    id: 100 + i as u32,
                    ..sky(p)
                })
                .collect(),
        }
    }

    fn by(library: &str, name: &str, id: Option<u32>) -> PresetRef {
        PresetRef {
            library: library.into(),
            name: name.into(),
            id,
        }
    }

    /// Presets are found by library and name, so a reloaded library (or an opened project)
    /// relinks the sky even when indices moved.
    #[test]
    fn presets_are_found_by_name() {
        let libs = [
            lib("Sky 1", &["Dawn", "Dusk"]),
            lib("Sky 2", &["Dusk", "Night"]),
        ];
        let find = |l: &str, n: &str| find_preset(&libs, &by(l, n, None));
        assert_eq!(find("Sky 2", "Dusk"), Some((1, 0)));
        assert_eq!(find("Sky 1", "Dusk"), Some((0, 1)));
        assert_eq!(find("Sky 1", "Night"), None);
        assert_eq!(find("Sky 9", "Dawn"), None);
        assert_eq!(
            find_preset::<SkyPreset>(&[], &by("Sky 1", "Dawn", None)),
            None
        );
    }

    /// Many CD libraries give every preset the same name: the resource id picks the right one.
    #[test]
    fn presets_sharing_a_name_are_found_by_id() {
        let libs = [lib("Sky 10", &["Untitled", "Untitled", "Untitled"])];
        let find = |id| find_preset(&libs, &by("Sky 10", "Untitled", id));
        assert_eq!(find(Some(100)), Some((0, 0)));
        assert_eq!(find(Some(102)), Some((0, 2)));
        // Older projects have no id: the first of that name, as before.
        assert_eq!(find(None), Some((0, 0)));
        // An id that's gone, or now belongs to a preset of another name, falls back to the name.
        assert_eq!(find(Some(7)), Some((0, 0)));
        let libs = [lib("Sky 1", &["Dawn", "Dusk"])];
        assert_eq!(
            find_preset(&libs, &by("Sky 1", "Dusk", Some(100))),
            Some((0, 1))
        );
    }

    #[test]
    fn presets_are_found_by_name_alone_for_the_command_line() {
        let libs = [lib("Sky 1", &["Dawn "]), lib("Sky 2", &["Dusk", "Dawn"])];
        assert_eq!(
            find_by_name(&libs, " dawn"),
            Some((0, 0)),
            "first match wins"
        );
        assert_eq!(find_by_name(&libs, "DUSK"), Some((1, 0)));
        assert_eq!(find_by_name(&libs, "Noon"), None);
    }

    #[test]
    fn repeated_library_names_are_numbered() {
        let names = |v: &[&str]| unique_names(v.iter().map(|s| s.to_string()).collect());
        assert_eq!(
            names(&[
                "Metals",
                "Complex fx",
                "Complex fx",
                "Complex fx 2",
                "Complex fx"
            ]),
            [
                "Metals",
                "Complex fx",
                "Complex fx 2",
                "Complex fx 2 2",
                "Complex fx 3"
            ]
        );
        assert!(names(&[]).is_empty());
    }

    fn sorted(paths: &[&str]) -> Vec<String> {
        let mut v: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        v.sort_by_key(|p| library_order(p));
        v.iter()
            .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn installed_libraries_come_first_then_numbers_in_order() {
        assert_eq!(
            sorted(&[
                "lib/cd/Sky Libraries/Sky 10.bsk",
                "lib/cd/Sky Libraries/Sky 2.bsk",
                "lib/prog/Presets/Sky Presets.bsk",
            ]),
            ["Sky Presets", "Sky 2", "Sky 10"]
        );
        assert_eq!(
            sorted(&[
                "lib/cd/Texture Libraries/Abstract.mat",
                "lib/prog/Presets/Metals.mat",
                "lib/prog/Presets/Clouds&Fogs.mat",
            ]),
            ["Clouds&Fogs", "Metals", "Abstract"]
        );
    }

    /// Every material library on the CD loads, with unique names. Skips without the CD.
    #[test]
    fn cd_material_libraries_load() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted");
        if !root.is_dir() {
            eprintln!("skipping: no extracted CD");
            return;
        }
        let (libs, errors) = load_materials(&root);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            libs[0].name, "Clouds&Fogs",
            "Bryce's installed libraries first"
        );
        let mut names: Vec<_> = libs.iter().map(|l| l.name.as_str()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), libs.len(), "library names are unique");
        assert!(libs.iter().map(|l| l.presets.len()).sum::<usize>() >= 748);
    }

    #[test]
    fn a_missing_or_damaged_moon_picture_is_left_out() {
        let dir = std::env::temp_dir().join(format!("vybe-moon-{}", std::process::id()));
        assert!(load_moon(&dir).is_none(), "no library");
        std::fs::create_dir_all(dir.join("prog/Data")).unwrap();
        std::fs::write(dir.join(MOON_FILE), b"not a picture").unwrap();
        assert!(load_moon(&dir).is_none());
        std::fs::remove_file(dir.join(MOON_FILE)).unwrap();
    }

    #[test]
    fn texture_tables_need_the_program_files() {
        let dir = std::env::temp_dir().join(format!("vybe-tables-{}", std::process::id()));
        assert!(load_texture_tables(&dir).is_none(), "no library");
        std::fs::create_dir_all(dir.join("prog")).unwrap();
        std::fs::write(dir.join(BRYCE_EXE), b"not a program").unwrap();
        assert!(
            load_texture_tables(&dir).is_none(),
            "not the Bryce executable"
        );
        std::fs::remove_dir_all(&dir).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted");
        if root.join(BRYCE_EXE).is_file() {
            assert!(load_texture_tables(&root).is_some(), "the user's own copy");
        }
    }

    #[test]
    fn a_damaged_model_library_is_reported() {
        let dir = std::env::temp_dir().join(format!("vybe-obp-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("cd/Models")).unwrap();
        std::fs::write(dir.join("cd/Models/Gas Station.obp"), b"junk").unwrap();
        let (libs, errors) = load_model_libraries(&dir);
        assert!(libs.is_empty());
        assert_eq!(errors.len(), 1, "{errors:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
