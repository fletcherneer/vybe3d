//! Opens every scene on the CD as a vybe3d scene. Skips without `re/extracted`.

use std::path::{Path, PathBuf};

use vybe_core::assets::AssetCache;
use vybe_core::scene::Source;
use vybe_core::{br3, project};

fn scenes() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted/cd");
    let mut out = Vec::new();
    let mut dirs = vec![root];
    while let Some(d) = dirs.pop() {
        for p in std::fs::read_dir(&d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
        {
            if p.is_dir() {
                dirs.push(p);
            } else if br3::is_scene(&p) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn projects_link_to_cd_terrains_instead_of_copying_them() {
    let Some(path) = scenes()
        .into_iter()
        .find(|p| p.file_name().is_some_and(|n| n == "Terrain1.br3"))
    else {
        eprintln!("skipping: no extracted CD");
        return;
    };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted");
    let mut cache = AssetCache::new(Some(data));
    let mut o = br3::read_file(&path).unwrap();
    o.link(&cache.source_for(&path));
    let terrain = o
        .scene
        .objects
        .iter()
        .find(|x| matches!(&x.source, Source::Library(r) if br3::geometry_reference(r).is_some()))
        .expect("a linked terrain")
        .clone();

    let dir = std::env::temp_dir().join(format!("vybe-br3-link-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("t.vybe");
    project::save(
        &file,
        &project::Project {
            scene: &o.scene,
            camera: None,
            thumbnail: None,
        },
    )
    .unwrap();
    // The whole project is far smaller than the terrain's heights alone would be.
    assert!(std::fs::metadata(&file).unwrap().len() < 100_000);
    let loaded = project::load(&file, &mut cache).unwrap();
    assert!(loaded.missing.is_empty(), "{:?}", loaded.missing);
    let back = loaded.scene.get(terrain.id).unwrap();
    assert_eq!(back.mesh.positions, terrain.mesh.positions);
    assert_eq!(back.mesh.indices, terrain.mesh.indices);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn every_cd_scene_opens() {
    let scenes = scenes();
    if scenes.is_empty() {
        eprintln!("skipping: no extracted CD");
        return;
    }
    assert_eq!(scenes.len(), 54);
    let (mut objects, mut tori, mut skipped) = (0, 0, 0);
    for path in &scenes {
        let o =
            br3::read_file(path).unwrap_or_else(|e| panic!("{}: {}", path.display(), e.chain()));
        let name = path.file_name().unwrap().to_string_lossy();
        let c = o.camera.unwrap_or_else(|| panic!("{name}: no camera"));
        assert!(
            c.position().is_finite() && c.target.is_finite(),
            "{name}: camera"
        );
        assert!(o.scene.sky.is_some(), "{name}: sky");
        assert!(
            !o.scene.default_ground,
            "{name}: Bryce scenes have no implicit ground"
        );
        for obj in &o.scene.objects {
            assert!(obj.matrix().is_finite(), "{name}: {} placement", obj.name);
            if obj.source == vybe_core::scene::Source::Embedded {
                tori += 1;
            }
        }
        objects += o.scene.objects.len();
        skipped += o.skipped.len();
    }
    println!("{objects} objects ({tori} tori), {skipped} skipped");
    assert!(objects > 600, "{objects} objects");
    assert!(tori >= 35, "{tori} tori");
}

#[test]
fn every_cd_scene_keeps_its_materials_through_a_project() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted");
    let mut cache = AssetCache::new(Some(data));
    let dir = std::env::temp_dir().join(format!("vybe-br3-materials-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("t.vybe");
    let (mut textured, mut cut_faces) = (0, 0);
    let scenes = scenes();
    if scenes.is_empty() {
        eprintln!("skipping: no extracted CD");
        return;
    }
    for path in scenes {
        let mut o = br3::read_file(&path).unwrap();
        o.link(&cache.source_for(&path));
        cut_faces += o
            .scene
            .objects
            .iter()
            .filter_map(|x| match &x.source {
                Source::Library(r) => br3::geometry_reference(r)?.2,
                _ => None,
            })
            .count();
        let project = project::Project {
            scene: &o.scene,
            camera: None,
            thumbnail: None,
        };
        project::save(&file, &project).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        // Nothing of the CD's pictures is copied into the file.
        let zip = std::fs::read(&file).unwrap();
        assert!(
            !zip.windows(9).any(|w| w == b"pictures/"),
            "{name}: a picture was copied"
        );
        let loaded = project::load(&file, &mut cache).unwrap();
        assert!(loaded.missing.is_empty(), "{name}: {:?}", loaded.missing);
        for (a, b) in o.scene.objects.iter().zip(&loaded.scene.objects) {
            assert_eq!(a.material, b.material, "{name}: {}", a.name);
            // Linked terrains and meshes are read back from the scene file.
            assert_eq!(a.mesh.positions, b.mesh.positions, "{name}: {}", a.name);
            assert_eq!(a.mesh.indices, b.mesh.indices, "{name}: {}", a.name);
            textured += usize::from(!a.material.textures.is_empty());
        }
    }
    assert!(textured > 100, "{textured} textured objects");
    assert!(cut_faces > 10, "{cut_faces} cut faces linked");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn every_cd_model_opens_and_survives_a_project() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted");
    let mut libraries = Vec::new();
    find_libraries(&data, &mut libraries);
    if libraries.is_empty() {
        eprintln!("skipping: no extracted CD");
        return;
    }
    let mut cache = AssetCache::new(Some(data));
    let dir = std::env::temp_dir().join(format!("vybe-br3-models-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("t.vybe");
    let (mut models, mut parts) = (0, 0);
    for path in libraries {
        let ccmf = vybe_ccmf::CcmfFile::parse(std::fs::read(&path).unwrap()).unwrap();
        for model in vybe_formats::scene::read_library(&ccmf).unwrap() {
            assert!(!model.name.is_empty() && model.preview.is_some());
            let objects = br3::read_model(&path, model.id, &cache.source_for(&path))
                .unwrap_or_else(|e| panic!("{}: {}", model.name, e.chain()));
            assert!(!objects.is_empty(), "{}: nothing in it", model.name);
            let mut scene = vybe_core::scene::Scene::default();
            scene.add_group(&model.name, objects);
            let (lo, hi) = scene.visible_bounds().unwrap();
            assert!(
                lo.y.abs() < 0.01 && (hi - lo).max_element() < 2000.0,
                "{}: {lo} {hi}",
                model.name
            );
            let project = project::Project {
                scene: &scene,
                camera: None,
                thumbnail: None,
            };
            project::save(&file, &project).unwrap();
            let loaded = project::load(&file, &mut cache).unwrap();
            assert!(
                loaded.missing.is_empty(),
                "{}: {:?}",
                model.name,
                loaded.missing
            );
            for (a, b) in scene.objects.iter().zip(&loaded.scene.objects) {
                assert_eq!(a.material, b.material, "{}: {}", model.name, a.name);
                assert_eq!(a.group, b.group, "{}", model.name);
                assert_eq!(
                    a.mesh.positions, b.mesh.positions,
                    "{}: {}",
                    model.name, a.name
                );
            }
            models += 1;
            parts += scene.objects.len();
        }
    }
    println!("{models} models, {parts} parts");
    assert!(models > 200, "{models} models");
    std::fs::remove_dir_all(&dir).unwrap();
}

fn find_libraries(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            find_libraries(&p, out);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("obp")) {
            out.push(p);
        }
    }
}
