//! Decodes every procedural texture on the CD: the `.brt` preset libraries, and the textures
//! stored with materials (`.mat`), objects (`.obp`) and scenes (`.br3`). Skips without
//! `re/extracted`.

use std::path::{Path, PathBuf};
use vybe_ccmf::CcmfFile;
use vybe_formats::texture::{Texture, read_library};

fn files(exts: &[&str]) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out)
            } else {
                out.push(p)
            }
        }
    }
    let mut v = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted"),
        &mut v,
    );
    v.retain(|p| {
        p.extension()
            .is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
    });
    v
}

fn parse(p: &Path) -> CcmfFile {
    CcmfFile::parse(std::fs::read(p).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// Every field is in the range the editor allows, and our matrices match the ones Bryce saved.
fn check(t: &Texture, what: &str) {
    assert!(t.outputs <= 7, "{what}: outputs {}", t.outputs);
    for c in &t.combine {
        assert!(c.mode <= 18, "{what}: combination {}", c.mode);
    }
    // Finishing modes 6 and 7 (362 textures) fall outside the editor's switch: no finishing,
    // with 7 still applying the final filter (bit 0).
    assert!(t.finish <= 7, "{what}: finish {}", t.finish);
    assert!(t.final_filter.kind <= 13, "{what}: final filter");
    // Three unused final maps hold junk (0xffffff80), so their mode isn't checked.
    for (i, c) in t.components.iter().enumerate() {
        let what = format!("{what} component {i}");
        assert!(c.outputs <= 7, "{what}: outputs");
        for n in [c.noise, c.phase] {
            assert!(
                n.kernel <= 26 && n.dims <= 2 && n.mode <= 12,
                "{what}: {n:?}"
            );
        }
        assert!(c.filter.kind <= 13, "{what}: filter {}", c.filter.kind);
        assert!(c.map.mode <= 16, "{what}: map {}", c.map.mode);
        // The saved matrices agree with the angles and scales (so our construction is Bryce's).
        assert_eq!(c.matrix(), c.stored_matrix, "{what}: matrix");
        // Bryce only refreshes the phase matrix when the phase is in use.
        if c.phase.kernel != 0 && c.phase_amplitude != 0.0 {
            assert_eq!(c.phase_matrix(), c.stored_phase_matrix, "{what}: phase");
        }
    }
}

#[test]
fn every_texture_library_decodes() {
    let libs = files(&["brt"]);
    if libs.is_empty() {
        eprintln!("skipping: no extracted CD");
        return;
    }
    let mut n = 0;
    for p in libs {
        for t in read_library(&parse(&p)).unwrap_or_else(|e| panic!("{}: {e}", p.display())) {
            let what = format!("{}: {}", p.display(), t.name);
            assert!(!t.name.is_empty(), "{what}: no name");
            check(&t.texture, &what);
            let pv = t.preview.unwrap_or_else(|| panic!("{what}: no preview"));
            assert_eq!((pv.width, pv.height), (96, 96), "{what}");
            n += 1;
        }
    }
    assert_eq!(n, 194, "texture presets on the CD");
}

#[test]
fn textures_in_materials_objects_and_scenes_decode() {
    let all = files(&["mat", "obp", "br3"]);
    if all.is_empty() {
        eprintln!("skipping: no extracted CD");
        return;
    }
    let mut n = 0;
    for p in all {
        let f = parse(&p);
        for r in f.resources().unwrap() {
            if r.type_name == "C3dTexture" {
                let t = Texture::decode(&f.resource_data(&r).unwrap())
                    .unwrap_or_else(|e| panic!("{} #{}: {e}", p.display(), r.id));
                check(&t, &format!("{} #{}", p.display(), r.id));
                n += 1;
            }
        }
    }
    assert!(n >= 700, "only {n} textures");
    eprintln!("{n} textures");
}

#[test]
fn texture_tables_come_from_the_users_exe() {
    let exe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted/prog/Bryce 3D.exe");
    let Ok(bytes) = std::fs::read(&exe) else {
        eprintln!("skipping: {} not found", exe.display());
        return;
    };
    // The reader checks the permutation itself; the centres are small coordinates.
    let t = vybe_formats::pe::bryce_texture_tables(&bytes).unwrap();
    assert!(t.wave_centres.iter().flatten().all(|v| v.abs() < 1000.0));
    assert!(t.wave_centres.iter().flatten().any(|&v| v != 0.0));
}
