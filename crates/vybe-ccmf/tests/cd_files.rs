//! Parses every CCmF file extracted from the CD. Skips when `re/extracted` is absent
//! (run `vybe-tools extract` first).

use std::path::{Path, PathBuf};
use vybe_ccmf::CcmfFile;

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

#[test]
fn every_cd_container_parses() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted");
    if !root.exists() {
        eprintln!("skipping: {} not found", root.display());
        return;
    }
    let mut files = Vec::new();
    walk(&root, &mut files);
    let (mut n, mut resources) = (0, 0);
    for p in files {
        let data = std::fs::read(&p).unwrap();
        if !data.starts_with(b"CCmF") {
            continue;
        }
        let f = CcmfFile::parse(data).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        let res = f
            .resources()
            .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        for r in &res {
            f.resource_data(r)
                .unwrap_or_else(|e| panic!("{} {}#{:x}: {e}", p.display(), r.type_name, r.id));
        }
        n += 1;
        resources += res.len();
    }
    assert!(n >= 169, "expected every CCmF file on the CD, found {n}");
    eprintln!("{n} files, {resources} resources");
}
