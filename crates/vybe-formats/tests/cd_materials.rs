//! Decodes every material on the CD: the `.mat` preset libraries, and the materials stored with
//! objects (`.obp`) and scenes (`.br3`). Skips without `re/extracted`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use vybe_ccmf::CcmfFile;
use vybe_formats::material::{Material, TextureRef, read_library};

fn files(ext: &str) -> Vec<PathBuf> {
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
    v.retain(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)));
    v
}

fn parse(p: &Path) -> CcmfFile {
    CcmfFile::parse(std::fs::read(p).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn check(m: &Material, what: &str) {
    for (n, c) in [
        ("diffuse", &m.diffuse_color),
        ("ambient", &m.ambient_color),
        ("specular", &m.specular_color),
        ("halo", &m.halo_color),
        ("transparent", &m.transparent_color),
    ] {
        assert!(
            c.color.0.iter().all(|v| (0.0..=1.0).contains(v)),
            "{what}: {n} colour {:?}",
            c.color
        );
    }
    for (n, v) in [
        ("diffusion", &m.diffusion),
        ("ambience", &m.ambience),
        ("specularity", &m.specularity),
        ("transparency", &m.transparency),
        ("reflection", &m.reflection),
        ("metallicity", &m.metallicity),
        ("volume density", &m.volume_density),
    ] {
        assert!((0.0..=1.0).contains(&v.value), "{what}: {n} = {}", v.value);
    }
    assert!(
        (0.0..=2.55).contains(&m.refraction),
        "{what}: refraction {}",
        m.refraction
    );
    assert!((-1.0..=1.0).contains(&m.bump.value), "{what}: bump");
    for v in [m.volume_edge, m.volume_sharpness, m.volume_quality] {
        // Volume edge, sharpness and quality reach 3 on the CD's volume materials.
        assert!((0.0..=3.0).contains(&v), "{what}: volume setting {v}");
    }
}

#[test]
fn every_material_library_decodes() {
    let mats = files("mat");
    if mats.is_empty() {
        eprintln!("skipping: no extracted CD");
        return;
    }
    let (mut n, mut textured, mut pictures) = (0, 0, 0);
    for p in mats {
        let f = parse(&p);
        let ids: HashSet<(String, u32)> = f
            .resources()
            .unwrap()
            .iter()
            .map(|r| (r.type_name.clone(), r.id))
            .collect();
        for preset in read_library(&f).unwrap_or_else(|e| panic!("{}: {e}", p.display())) {
            let what = format!("{} / {}", p.display(), preset.name);
            check(&preset.material, &what);
            assert!(!preset.name.is_empty(), "{what}: no name");
            let img = preset.preview.as_ref().expect("every preset has a preview");
            assert_eq!((img.width, img.height), (96, 96));
            // Every texture a channel names is stored in the same file, under its own class.
            for t in preset.material.textures() {
                let class = match t {
                    TextureRef::Procedural(_) => "C3dTexture",
                    TextureRef::Picture(_) => {
                        pictures += 1;
                        "CPictTexture"
                    }
                    TextureRef::Unknown { .. } => panic!("{what}: unknown texture tag {t:?}"),
                };
                assert!(
                    ids.contains(&(class.to_owned(), t.id())),
                    "{what}: missing {class} {:#x}",
                    t.id()
                );
                // The preset carries every procedural texture it uses, decoded.
                if let TextureRef::Procedural(id) = t {
                    assert!(preset.texture(id).is_some(), "{what}: texture {id:#x}");
                }
            }
            if preset.material.diffuse_color.source.is_textured() {
                textured += 1;
            }
            n += 1;
        }
    }
    eprintln!("{n} material presets, {textured} with a textured diffuse colour");
    // The 13 libraries Bryce installs hold 388; the CD's Texture Libraries add more.
    assert!(n >= 388, "expected every material preset, got {n}");
    assert!(textured > 100 && pictures > 0, "{textured} {pictures}");
}

/// Objects and scenes carry their materials too.
#[test]
fn materials_in_objects_and_scenes_decode() {
    let mut n = 0;
    for p in files("obp").into_iter().chain(files("br3")) {
        let f = parse(&p);
        for r in f.resources().unwrap() {
            if r.type_name == "C3dBaseMaterial" {
                let m = Material::decode(&f.resource_data(&r).unwrap())
                    .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
                check(&m, &p.display().to_string());
                n += 1;
            }
        }
    }
    eprintln!("{n} object and scene materials");
}

/// Some presets were saved on a Mac and kept inside the Windows libraries: big-endian
/// payloads that must decode to the same ranges as the rest (checked above).
#[test]
fn mac_presets_are_among_them() {
    let mut mac = 0;
    for p in files("mat") {
        let f = parse(&p);
        for r in f.resources().unwrap() {
            if r.type_name == "C3dBaseMaterial" && f.resource_data(&r).unwrap()[..4] != [1, 0, 0, 0]
            {
                mac += 1;
            }
        }
    }
    if !files("mat").is_empty() {
        assert!(mac >= 11, "only {mac} big-endian materials");
    }
}
