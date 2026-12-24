//! Renders every `.brt` texture preset the way Bryce's flat preview does and compares it with
//! the preview Bryce saved. Skips without `re/extracted`. Set `VYBE_TEXTURE_SHEET=<dir>` to
//! also write each render next to Bryce's (PPM, for looking at by hand).

use std::path::{Path, PathBuf};
use vybe_ccmf::CcmfFile;
use vybe_formats::texture::read_library;
use vybe_materials::texture::{preview_color, preview_point};
use vybe_materials::{Tables, TextureEval};

fn extracted() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted")
}

#[test]
fn renders_match_bryces_previews() {
    let root = extracted();
    let Ok(exe) = std::fs::read(root.join("prog/Bryce 3D.exe")) else {
        eprintln!("skipping: no extracted CD");
        return;
    };
    let tables = Tables::from_bryce(&vybe_formats::pe::bryce_texture_tables(&exe).unwrap());
    let sheet = std::env::var_os("VYBE_TEXTURE_SHEET").map(PathBuf::from);
    let mut libs: Vec<_> = std::fs::read_dir(root.join("prog/Presets"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("brt")))
        .collect();
    libs.sort();
    let (mut exact, mut exact_close, mut rows) = (0, 0, Vec::new());
    for lib in libs {
        let f = CcmfFile::parse(std::fs::read(&lib).unwrap()).unwrap();
        for (i, p) in read_library(&f).unwrap().into_iter().enumerate() {
            let Some(pv) = p.preview else { continue };
            let eval = TextureEval::new(&p.texture);
            let n = pv.width;
            let mut err = 0.0;
            let mut ours = Vec::with_capacity(n * n);
            for y in 0..n {
                for x in 0..n {
                    let (pt, env) = preview_point(x, y, n);
                    let c = preview_color(&p.texture, &eval.sample(&tables, pt, &env));
                    let b = pv.pixel(x, y);
                    err += c
                        .iter()
                        .zip(b)
                        .map(|(&u, v)| f64::from(u.abs_diff(v)))
                        .sum::<f64>();
                    ours.push(c);
                }
            }
            let err = err / (n * n * 3) as f64;
            if eval.is_exact() {
                exact += 1;
                if err < 20.0 {
                    exact_close += 1;
                }
            }
            let stem = lib.file_stem().unwrap().to_string_lossy().to_string();
            rows.push((err, format!("{stem}/{i:02} {}", p.name), eval.is_exact()));
            if let Some(dir) = &sheet {
                std::fs::create_dir_all(dir).unwrap();
                let mut ppm = format!("P6 {} {} 255\n", 2 * n, n).into_bytes();
                for y in 0..n {
                    for x in 0..n {
                        ppm.extend_from_slice(&ours[y * n + x]);
                    }
                    for x in 0..n {
                        ppm.extend_from_slice(&pv.pixel(x, y));
                    }
                }
                let name = format!("{stem}-{i:02}.ppm");
                std::fs::write(dir.join(name), ppm).unwrap();
            }
        }
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (e, name, ex) in &rows {
        eprintln!("{e:6.1} {} {name}", if *ex { "exact" } else { "     " });
    }
    eprintln!("{exact_close} of {exact} exactly-reproduced presets within 20 levels");
    assert_eq!(rows.len(), 194);
    // 93 of 106 when written; the misses include stale Bryce previews (e.g. "clay rock" has
    // the very settings of "Rocky grey", which matches, but a different picture).
    assert!(exact_close >= 90, "only {exact_close} of {exact} match");
}

/// Every texture on the CD (presets, materials, objects, scenes) evaluates to finite values.
#[test]
fn every_cd_texture_evaluates() {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out)
            } else if p.extension().is_some_and(|e| {
                ["brt", "mat", "obp", "br3"]
                    .iter()
                    .any(|x| e.eq_ignore_ascii_case(x))
            }) {
                out.push(p)
            }
        }
    }
    let mut files = Vec::new();
    walk(&extracted(), &mut files);
    if files.is_empty() {
        eprintln!("skipping: no extracted CD");
        return;
    }
    let tables = Tables::fallback();
    let mut n = 0;
    for f in files {
        let c = CcmfFile::parse(std::fs::read(&f).unwrap()).unwrap();
        for r in c.resources().unwrap() {
            if r.type_name != "C3dTexture" {
                continue;
            }
            let t = vybe_formats::texture::Texture::decode(&c.resource_data(&r).unwrap()).unwrap();
            let eval = TextureEval::new(&t);
            for k in 0..16 {
                let (p, env) = preview_point(k * 6, (k * 13) % 96, 96);
                let s = eval.sample(&tables, p, &env);
                assert!(
                    s.value.is_finite() && s.gradient.iter().all(|g| g.is_finite()),
                    "{} #{}: {s:?}",
                    f.display(),
                    r.id
                );
            }
            n += 1;
        }
    }
    assert!(n >= 900, "only {n} textures");
}
