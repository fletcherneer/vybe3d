//! Evaluates every texture on the CD. How well they match Bryce's previews is measured by
//! `vybe-bench`. Skips without `re/extracted`.

use std::path::{Path, PathBuf};
use vybe_ccmf::CcmfFile;
use vybe_materials::texture::preview_point;
use vybe_materials::{Tables, TextureEval};

fn extracted() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted")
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
