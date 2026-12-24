//! Ray traces every CD material preset whose thumbnail shows Bryce's standard preview scene
//! (a sphere on a grey ground under a blue sky) and compares the sphere with Bryce's own render.
//! Skips without `re/extracted`. Set `VYBE_MATERIAL_SHEET=<file.ppm>` to also write every
//! thumbnail next to our render (for looking at by hand).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vybe_ccmf::CcmfFile;
use vybe_core::material::ObjectMaterial;
use vybe_formats::material::{MaterialPreset, read_library};
use vybe_materials::Tables;
use vybe_render::preview::{PreviewScene, SIZE};
use vybe_render::{Image, Settings, render};

fn extracted() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted")
}

/// Thumbnails of the standard scene have its sky colour at the top left and its ground below.
/// (Others show close-ups, cylinders or terrains.)
fn standard_scene(p: &MaterialPreset) -> bool {
    p.preview
        .as_ref()
        .is_some_and(|pv| pv.pixel(2, 0) == [57, 90, 239] && pv.pixel(2, 60)[0].abs_diff(214) < 10)
}

fn presets(root: &Path) -> Vec<(String, MaterialPreset)> {
    let mut out = Vec::new();
    let mut dirs = vec![root.join("cd")];
    while let Some(d) = dirs.pop() {
        for p in std::fs::read_dir(&d).unwrap().flatten().map(|e| e.path()) {
            if p.is_dir() {
                dirs.push(p);
            } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("mat")) {
                let f = CcmfFile::parse(std::fs::read(&p).unwrap()).unwrap();
                let lib = p.file_stem().unwrap().to_string_lossy().to_string();
                for preset in read_library(&f).unwrap() {
                    if standard_scene(&preset) {
                        out.push((lib.clone(), preset));
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| (&a.0, &a.1.name).cmp(&(&b.0, &b.1.name)));
    out
}

/// Inside the sphere, as measured on the thumbnails (centre 48.5, 45.5; radius 33.5), less a
/// margin for its antialiased edge.
fn on_sphere(x: u32, y: u32) -> bool {
    let (dx, dy) = (x as f32 + 0.5 - 48.5, y as f32 + 0.5 - 45.5);
    dx.hypot(dy) < 31.0
}

/// Mean difference per colour channel (0–255) over the sphere.
fn sphere_error(img: &Image, p: &MaterialPreset) -> f64 {
    let pv = p.preview.as_ref().unwrap();
    let (mut sum, mut n) = (0u64, 0u64);
    for y in 0..SIZE {
        for x in (0..SIZE).filter(|&x| on_sphere(x, y)) {
            let (a, b) = (img.pixel(x, y), pv.pixel(x as usize, y as usize));
            sum += (0..3).map(|i| u64::from(a[i].abs_diff(b[i]))).sum::<u64>();
            n += 3;
        }
    }
    sum as f64 / n as f64
}

fn write_sheet(path: &Path, pairs: &[(Image, &MaterialPreset)]) {
    let cols = 8;
    let (w, h) = (
        cols * 2 * SIZE as usize,
        pairs.len().div_ceil(cols) * SIZE as usize,
    );
    let mut buf = vec![0u8; w * h * 3];
    for (k, (img, p)) in pairs.iter().enumerate() {
        let (cx, cy) = ((k % cols) * 2 * SIZE as usize, (k / cols) * SIZE as usize);
        let pv = p.preview.as_ref().unwrap();
        for y in 0..SIZE as usize {
            for x in 0..SIZE as usize {
                let i = ((cy + y) * w + cx + x) * 3;
                buf[i..i + 3].copy_from_slice(&pv.pixel(x, y));
                let j = i + SIZE as usize * 3;
                buf[j..j + 3].copy_from_slice(&img.pixel(x as u32, y as u32));
            }
        }
    }
    let mut f = std::fs::File::create(path).unwrap();
    writeln!(f, "P6 {w} {h} 255").unwrap();
    f.write_all(&buf).unwrap();
}

#[test]
fn renders_match_bryces_material_previews() {
    let root = extracted();
    let Ok(exe) = std::fs::read(root.join("prog/Bryce 3D.exe")) else {
        eprintln!("skipping: no extracted CD");
        return;
    };
    let tables = Arc::new(Tables::from_bryce(
        &vybe_formats::pe::bryce_texture_tables(&exe).unwrap(),
    ));
    let scene = PreviewScene::default();
    let settings = Settings {
        samples: 1,
        ..Default::default()
    };
    let presets = presets(&root);
    let mut pairs = Vec::new();
    let mut errors = Vec::new();
    for (lib, p) in &presets {
        let lookup = |_: &ObjectMaterial, id: u32| p.texture(id).cloned();
        let (rs, cam) = scene.build(
            &ObjectMaterial::from_preset(lib, p),
            &lookup,
            tables.clone(),
        );
        let img = render(&rs, &cam, (SIZE, SIZE), &settings);
        let e = sphere_error(&img, p);
        assert!(e.is_finite());
        println!("{e:6.1}  {lib} / {}", p.name);
        errors.push(e);
        pairs.push((img, p));
    }
    if let Some(path) = std::env::var_os("VYBE_MATERIAL_SHEET") {
        write_sheet(Path::new(&path), &pairs);
    }
    errors.sort_by(f64::total_cmp);
    let median = errors[errors.len() / 2];
    let close = errors.iter().filter(|&&e| e < 16.0).count();
    println!(
        "{} presets, median {median:.1}, {close} within 16",
        errors.len()
    );
    assert!(
        errors.len() >= 120,
        "found {} standard previews",
        errors.len()
    );
    // Measured when the preview scene was fitted: median 21.4, 37 within 16.
    assert!(median < 23.0, "median error {median:.1}");
    assert!(close >= 33, "{close} within 16");
}
