//! Every TIFF and DXF on the CD decodes. Skips when the CD isn't extracted.

use std::path::{Path, PathBuf};

fn root() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted/cd");
    p.is_dir().then_some(p)
}

fn walk(dir: &Path, ext: &[&str], out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, ext, out);
        } else if p
            .extension()
            .is_some_and(|x| ext.iter().any(|e| x.eq_ignore_ascii_case(e)))
        {
            out.push(p);
        }
    }
}

#[test]
fn every_cd_tiff_decodes() {
    let Some(root) = root() else {
        return eprintln!("skipped: no extracted CD");
    };
    let mut files = Vec::new();
    walk(&root, &["tif", "tiff"], &mut files);
    assert!(files.len() >= 140, "found {}", files.len());
    for f in files {
        let img = vybe_formats::tiff::decode(&std::fs::read(&f).unwrap())
            .unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        assert_eq!(img.rgba.len(), (img.width * img.height * 4) as usize);
    }
}

#[test]
fn every_cd_dxf_parses() {
    let Some(root) = root() else {
        return eprintln!("skipped: no extracted CD");
    };
    let mut files = Vec::new();
    walk(&root, &["dxf"], &mut files);
    assert!(files.len() >= 29, "found {}", files.len());
    for f in files {
        let m = vybe_formats::dxf::parse(&std::fs::read(&f).unwrap())
            .unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        assert_eq!(m.positions.len(), m.colors.len() * 3);
    }
}
