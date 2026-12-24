//! Ray traces every CD scene (`.br3`) and compares it with the original's own render of it.
//!
//! The original's renders come from the user's own copy, rendered with `re/bryce-wine/` into the
//! git-ignored `re/wine/renders/scenes/` (one BMP per scene, the scene's path under the CD with
//! `/` written `__`). Skips without them. Set `VYBE_SCENE_SHEET=<file.ppm>` to also write each
//! render next to ours, for looking at by hand.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vybe_core::material::ObjectMaterial;
use vybe_materials::Tables;
use vybe_render::scene::RenderScene;
use vybe_render::{Image, Settings, render};

// Pictures are compared at half the size the reference renders were made at (640 wide, of
// the document's shape), to keep the test quick.

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A 24-bit uncompressed BMP as RGB rows, top first. `None` if it isn't one.
fn read_bmp(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let u32_at = |o: usize| Some(u32::from_le_bytes(data.get(o..o + 4)?.try_into().ok()?));
    let u16_at = |o: usize| Some(u16::from_le_bytes(data.get(o..o + 2)?.try_into().ok()?));
    if data.get(..2)? != b"BM" || u16_at(28)? != 24 || u32_at(30)? != 0 {
        return None;
    }
    let offset = u32_at(10)? as usize;
    let w = u32_at(18)?;
    let h = i32::from_le_bytes(data.get(22..26)?.try_into().ok()?);
    let (rows, bottom_up) = (h.unsigned_abs(), h > 0);
    let stride = (w as usize * 3).div_ceil(4) * 4;
    let mut rgb = vec![0u8; w as usize * rows as usize * 3];
    for y in 0..rows as usize {
        let src = offset + stride * if bottom_up { rows as usize - 1 - y } else { y };
        let row = data.get(src..src + w as usize * 3)?;
        for x in 0..w as usize {
            let (b, g, r) = (row[x * 3], row[x * 3 + 1], row[x * 3 + 2]);
            rgb[(y * w as usize + x) * 3..][..3].copy_from_slice(&[r, g, b]);
        }
    }
    Some((w, rows, rgb))
}

/// The reference render scaled down by averaging 2 × 2 blocks.
fn halve(w: u32, h: u32, rgb: &[u8]) -> Image {
    let (hw, hh) = (w / 2, h / 2);
    let mut out = vec![0u8; (hw * hh * 3) as usize];
    for y in 0..hh as usize {
        for x in 0..hw as usize {
            for c in 0..3 {
                let at = |dx: usize, dy: usize| {
                    u32::from(rgb[((2 * y + dy) * w as usize + 2 * x + dx) * 3 + c])
                };
                out[(y * hw as usize + x) * 3 + c] =
                    ((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8;
            }
        }
    }
    Image {
        width: hw,
        height: hh,
        rgb: out,
    }
}

/// Mean difference per colour channel (0–255) over the whole picture.
fn error(a: &Image, b: &Image) -> f64 {
    let sum: u64 = a
        .rgb
        .iter()
        .zip(&b.rgb)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum();
    sum as f64 / a.rgb.len() as f64
}

/// Each reference render beside ours, one pair per row.
fn write_sheet(path: &Path, pairs: &[(Image, Image)]) {
    let cell_w = pairs.iter().map(|p| p.0.width).max().unwrap_or(0) as usize;
    let w = cell_w * 2;
    let h: usize = pairs.iter().map(|p| p.0.height as usize).sum();
    let mut buf = vec![0u8; w * h * 3];
    let mut cy = 0;
    for (ours, theirs) in pairs {
        for y in 0..ours.height as usize {
            for x in 0..ours.width as usize {
                let i = ((cy + y) * w + x) * 3;
                buf[i..i + 3].copy_from_slice(&theirs.pixel(x as u32, y as u32));
                let j = i + cell_w * 3;
                buf[j..j + 3].copy_from_slice(&ours.pixel(x as u32, y as u32));
            }
        }
        cy += ours.height as usize;
    }
    let mut f = std::fs::File::create(path).unwrap();
    writeln!(f, "P6 {w} {h} 255").unwrap();
    f.write_all(&buf).unwrap();
}

/// Every scene on the CD that has a reference render: (scene, render).
fn cases(root: &Path) -> Vec<(PathBuf, PathBuf)> {
    let cd = root.join("re/extracted/cd");
    let renders = root.join("re/wine/renders/scenes");
    let mut out = Vec::new();
    let mut dirs = vec![cd.clone()];
    while let Some(d) = dirs.pop() {
        for p in std::fs::read_dir(&d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
        {
            if p.is_dir() {
                dirs.push(p);
            } else if vybe_core::br3::is_scene(&p) {
                let rel = p.strip_prefix(&cd).unwrap().with_extension("bmp");
                let name = rel.to_string_lossy().replace('/', "__");
                let render = renders.join(name);
                if render.exists() {
                    out.push((p, render));
                }
            }
        }
    }
    out.sort();
    out
}

#[test]
fn bmp_reader_handles_bad_input() {
    assert!(read_bmp(b"").is_none());
    assert!(read_bmp(b"BMxxxx").is_none());
    // A 1 × 1 24-bit picture: one blue pixel, padded to 4 bytes.
    let mut bmp = vec![0u8; 54];
    bmp[..2].copy_from_slice(b"BM");
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&1u32.to_le_bytes());
    bmp[22..26].copy_from_slice(&1i32.to_le_bytes());
    bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
    assert!(read_bmp(&bmp).is_none(), "pixel data missing");
    bmp.extend([255, 0, 0, 0]);
    assert_eq!(read_bmp(&bmp), Some((1, 1, vec![0, 0, 255])));
}

#[test]
fn renders_match_bryces_renders_of_the_cd_scenes() {
    let root = root();
    let cases = cases(&root);
    let Ok(exe) = std::fs::read(root.join("re/extracted/prog/Bryce 3D.exe")) else {
        eprintln!("skipping: no extracted CD");
        return;
    };
    if cases.is_empty() {
        eprintln!("skipping: no reference renders in re/wine/renders/scenes");
        return;
    }
    let tables = Arc::new(Tables::from_bryce(
        &vybe_formats::pe::bryce_texture_tables(&exe).unwrap(),
    ));
    let settings = Settings {
        samples: 1,
        ..Default::default()
    };
    let only = std::env::var("VYBE_SCENE").ok();
    let mut pairs = Vec::new();
    let mut errors = Vec::new();
    for (scene_path, render_path) in &cases {
        let name = scene_path
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .to_string();
        if only.as_ref().is_some_and(|o| !name.contains(o.as_str())) {
            continue;
        }
        let opened = vybe_core::br3::read_file(scene_path).unwrap();
        let Some(camera) = opened.camera else {
            continue;
        };
        let (w, h, rgb) = read_bmp(&std::fs::read(render_path).unwrap()).unwrap();
        let theirs = halve(w, h, &rgb);
        let lookup = |m: &ObjectMaterial, id: u32| m.texture(id).cloned();
        let rs = RenderScene::new(&opened.scene, &lookup, tables.clone());
        let ours = render(&rs, &camera, (theirs.width, theirs.height), &settings);
        let e = error(&ours, &theirs);
        assert!(e.is_finite());
        println!("{e:6.1}  {name}  ({} skipped)", opened.skipped.len());
        errors.push(e);
        pairs.push((ours, theirs));
    }
    if let Some(path) = std::env::var_os("VYBE_SCENE_SHEET") {
        write_sheet(Path::new(&path), &pairs);
    }
    if errors.is_empty() {
        return;
    }
    errors.sort_by(f64::total_cmp);
    let median = errors[errors.len() / 2];
    println!("{} scenes, median error {median:.1}", errors.len());
    if only.is_none() {
        // A ratchet, lowered as scenes improve. Measured 43.4 with meshes, picture textures,
        // volumes and the camera's pan still missing.
        assert!(median < 45.0, "median error {median:.1}");
    }
}
