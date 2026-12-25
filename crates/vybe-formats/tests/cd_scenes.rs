//! Decodes every scene on the CD (`.br3`). Skips without `re/extracted`.

use std::path::{Path, PathBuf};
use vybe_ccmf::CcmfFile;
use vybe_formats::scene::{self, Kind, Scene, transform_point};

fn scenes() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out)
            } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("br3")) {
                out.push(p)
            }
        }
    }
    let mut v = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted/cd"),
        &mut v,
    );
    v.sort();
    v
}

fn read(p: &Path) -> Scene {
    let file = CcmfFile::parse(std::fs::read(p).unwrap()).unwrap();
    scene::read(&file).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn find<'a>(s: &'a Scene, name: &str) -> Vec<&'a scene::Object> {
    s.flatten()
        .into_iter()
        .map(|(o, _)| o)
        .filter(|o| o.name == name)
        .collect()
}

#[test]
fn every_scene_decodes() {
    let files = scenes();
    if files.is_empty() {
        eprintln!("skipping: no extracted CD");
        return;
    }
    assert_eq!(files.len(), 54);
    let (mut objects, mut missing_materials, mut groups, mut linked) = (0, 0, 0, 0);
    for p in &files {
        let s = read(p);
        assert!(s.size.is_some(), "{}: no document size", p.display());
        // Every picture a material uses decodes.
        for (_, m) in &s.materials {
            for t in m.textures() {
                if let vybe_formats::material::TextureRef::Picture(id) = t {
                    assert!(
                        s.pictures.iter().any(|(i, _)| *i == id),
                        "{}: picture {id:#x}",
                        p.display()
                    );
                }
            }
        }
        let what = p.display();
        // The standard views plus any saved camera positions (one may be linked into the
        // object tree instead).
        assert!(s.cameras.len() >= 15, "{what}: {} cameras", s.cameras.len());
        let current = s
            .cameras
            .iter()
            .filter(|c| c.body.flags & scene::Camera::CURRENT != 0)
            .count();
        assert!(current <= 1, "{what}: {current} current cameras");
        let cam = s
            .camera()
            .unwrap_or_else(|| panic!("{what}: no rendering camera"));
        assert!(cam.fov > 0.1 && cam.fov < 3.1, "{what}: fov {}", cam.fov);
        assert!(s.sky.is_some() && s.sun.is_some(), "{what}: sky and sun");
        assert!(!s.objects.is_empty(), "{what}: no objects");
        for (o, m) in s.flatten() {
            objects += 1;
            assert!(
                m.iter().flatten().all(|v| v.is_finite()),
                "{what}: {} matrix",
                o.name
            );
            if o.kind == Kind::Group {
                groups += 1;
            } else if !o.children.is_empty() {
                linked += 1;
            }
            if o.material.is_some_and(|id| s.material(id).is_none()) {
                missing_materials += 1;
            }
            assert!(
                !matches!(o.kind, Kind::Other(_)),
                "{what}: unexpected class {:?}",
                o.kind
            );
        }
    }
    assert!(objects > 1500, "{objects} objects");
    assert!(groups > 50, "{groups} groups");
    // Objects can also have others linked to them (Calypso SpaceBase).
    assert!(linked > 0, "no linked objects");
    assert_eq!(
        missing_materials, 0,
        "material references that don't resolve"
    );
}

#[test]
fn random_spheres_all_start_in_one_place() {
    let Some(p) = scenes()
        .into_iter()
        .find(|p| p.ends_with("random spheres.br3"))
    else {
        return;
    };
    let s = read(&p);
    let spheres: Vec<_> = s
        .flatten()
        .into_iter()
        .filter(|(o, _)| o.kind == Kind::Sphere)
        .collect();
    assert_eq!(spheres.len(), 20);
    for (o, m) in spheres {
        let c = transform_point(&m, [0.0; 3]);
        assert!(
            c.iter()
                .zip([0.0, 1.0, 0.0])
                .all(|(a, b)| (a - b).abs() < 1e-6),
            "{}: {c:?}",
            o.name
        );
    }
    // The camera is set back by its origin: it stands at (10, 3, -10), facing the spheres.
    let cam = s.camera().unwrap();
    let e = cam.eye();
    assert!(
        (e[0] - 10.0).abs() < 0.01 && (e[1] - 3.0).abs() < 0.01 && (e[2] + 10.0).abs() < 0.01,
        "{e:?}"
    );
    let f = cam.forward();
    let to_sphere = [-e[0], 1.0 - e[1], -e[2]];
    let cos = (f[0] * to_sphere[0] + f[1] * to_sphere[1] + f[2] * to_sphere[2])
        / (f.iter().map(|v| v * v).sum::<f64>().sqrt()
            * to_sphere.iter().map(|v| v * v).sum::<f64>().sqrt());
    assert!(cos > 0.98, "the camera faces the spheres ({cos})");
}

#[test]
fn groups_nest() {
    let Some(p) = scenes()
        .into_iter()
        .find(|p| p.ends_with("ArrangingObjects_Completed.br3"))
    else {
        return;
    };
    let s = read(&p);
    // The umbrella: Group 4 → Group 3 → (Group 1 → 2 cones, Group 2 → …), plus Cone 3.
    let g4 = &find(&s, "Group 4")[0];
    assert_eq!(g4.kind, Kind::Group);
    let names: Vec<_> = g4.children.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Group 3", "Cone 3"]);
    assert_eq!(find(&s, "tube 1").len(), 1);
    assert_eq!(
        find(&s, "Cone 1")[0].flags2 & 0x1000_0000,
        0x1000_0000,
        "inside a group"
    );
    // The beach ball's origin is its origin matrix.
    let ball = find(&s, "Beach Ball")[0];
    assert!((ball.origin[3][0] - 1.634).abs() < 1e-3 && (ball.origin[3][2] - 4.912).abs() < 1e-3);
}

#[test]
fn a_camera_kept_outside_the_list_is_the_one_that_renders() {
    let all = scenes();
    let named = |name: &str| {
        all.iter()
            .find(|p| p.file_stem().is_some_and(|s| s == name))
            .map(|p| read(p))
    };
    let (Some(eggs), Some(statue)) = (named("Et eggs"), named("statue")) else {
        eprintln!("skipping: no extracted CD");
        return;
    };
    let camera = eggs.camera().expect("a camera");
    assert_eq!(camera.body.name, "perspective");
    assert!(camera.body.flags & scene::Camera::CURRENT != 0);
    // It's linked to a sphere, so its place in the world isn't the one stored.
    let eye = camera.eye();
    let expected = [-3.59, 2.39, -8.10];
    assert!(
        (0..3).all(|i| (eye[i] - expected[i]).abs() < 0.1),
        "{eye:?}"
    );
    // The statue scene was saved at the end of its animation, so its camera object is at the
    // end of the path it follows.
    let camera = statue.camera().expect("a camera");
    assert_eq!(camera.body.name, "perspective");
    let eye = camera.eye();
    let expected = [6.43, 10.65, -2.42];
    assert!(
        (0..3).all(|i| (eye[i] - expected[i]).abs() < 0.1),
        "{eye:?}"
    );
}
