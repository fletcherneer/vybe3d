//! Finds and loads Bryce sky libraries from the extracted CD data.

use std::path::{Path, PathBuf};

use vybe_ccmf::CcmfFile;
use vybe_formats::sky::{SkyPreset, read_library};

pub struct SkyLibrary {
    /// Display name, e.g. "Sky Presets".
    pub name: String,
    pub presets: Vec<SkyPreset>,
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
const VALUE_OPTIONS: [&str; 4] = ["--data", "--sky", "--export", "--size"];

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

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bsk")) {
            out.push(p);
        }
    }
}

/// Loads every `.bsk` under `root`. Files that fail to parse are reported, not fatal.
pub fn load_skies(root: &Path) -> (Vec<SkyLibrary>, Vec<String>) {
    let mut files = Vec::new();
    walk(root, &mut files);
    // Bryce's own preset library first, then the CD's "Sky 1" … "Sky 10" in numeric order.
    files.sort_by_key(|p| {
        let s = p.to_string_lossy().to_lowercase();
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
        (!s.contains("presets"), num, s)
    });
    let (mut libs, mut errors) = (Vec::new(), Vec::new());
    for p in files {
        let name = p
            .file_stem()
            .map(|s| s.to_string_lossy().trim().to_owned())
            .unwrap_or_default();
        let result = std::fs::read(&p)
            .map_err(|e| e.to_string())
            .and_then(|d| CcmfFile::parse(d).map_err(|e| e.to_string()))
            .and_then(|f| read_library(&f).map_err(|e| e.to_string()));
        match result {
            Ok(presets) if !presets.is_empty() => libs.push(SkyLibrary { name, presets }),
            Ok(_) => {}
            Err(e) => errors.push(format!("{}: {e}", p.display())),
        }
    }
    (libs, errors)
}
