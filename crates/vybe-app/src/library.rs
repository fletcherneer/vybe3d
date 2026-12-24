//! Finds the imported Bryce data, and loads its preset libraries: skies (`.bsk`) and materials
//! (`.mat`).

use std::path::{Path, PathBuf};

use vybe_ccmf::CcmfFile;
use vybe_formats::material::MaterialPreset;
use vybe_formats::preview::Preview;
use vybe_formats::sky::SkyPreset;

/// A preset of any kind: what the Library panel needs to list and find one.
pub trait Preset {
    fn name(&self) -> &str;
    /// Bryce's own render of the preset.
    fn preview(&self) -> Option<&Preview>;
}

impl Preset for SkyPreset {
    fn name(&self) -> &str {
        &self.name
    }
    fn preview(&self) -> Option<&Preview> {
        self.preview.as_ref()
    }
}

impl Preset for MaterialPreset {
    fn name(&self) -> &str {
        &self.name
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
    pub presets: Vec<P>,
}

pub type SkyLibrary = PresetLibrary<SkyPreset>;
pub type MaterialLibrary = PresetLibrary<MaterialPreset>;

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

/// Where the preset `name` of library `library` is, by name, so it survives reloads.
pub fn find_preset<P: Preset>(
    libraries: &[PresetLibrary<P>],
    library: &str,
    name: &str,
) -> Option<(usize, usize)> {
    let l = libraries.iter().position(|l| l.name == library)?;
    let i = libraries[l].presets.iter().position(|p| p.name() == name)?;
    Some((l, i))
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

/// Where the imported Bryce data lives: `--data <dir>`, then `$VYBE_DATA`, then the library
/// `vybe3d import` made in the standard location, then a developer's `./re/extracted`.
pub fn find_data_dir() -> Option<PathBuf> {
    if let Some(d) = option("--data") {
        return Some(PathBuf::from(d));
    }
    if let Some(d) = std::env::var_os("VYBE_DATA") {
        return Some(PathBuf::from(d));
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
            Ok(presets) if !presets.is_empty() => libs.push(PresetLibrary { name, presets }),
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

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_formats::sky::Sky;

    fn sky(name: &str) -> SkyPreset {
        SkyPreset {
            id: 0,
            name: name.into(),
            sky: Sky::default(),
            sun: None,
            preview: None,
        }
    }

    fn lib(name: &str, presets: &[&str]) -> SkyLibrary {
        PresetLibrary {
            name: name.into(),
            presets: presets.iter().map(|p| sky(p)).collect(),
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
        assert_eq!(find_preset(&libs, "Sky 2", "Dusk"), Some((1, 0)));
        assert_eq!(find_preset(&libs, "Sky 1", "Dusk"), Some((0, 1)));
        assert_eq!(find_preset(&libs, "Sky 1", "Night"), None);
        assert_eq!(find_preset(&libs, "Sky 9", "Dawn"), None);
        assert_eq!(find_preset::<SkyPreset>(&[], "Sky 1", "Dawn"), None);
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
}
