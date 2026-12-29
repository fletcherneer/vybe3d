//! Holds the renders to a minimum accuracy under plain `cargo test`. The bench itself
//! (`make bench`) measures the same things in more detail and against per-case baselines, so it
//! skips these by name. They skip themselves without the CD or the reference renders.

use vybe_bench::Paths;
use vybe_bench::cases::{Assets, Suite, each, find};
use vybe_bench::library::Library;
use vybe_bench::metric::{Scores, compare};

/// Every trusted case's scores, rendered the quick way.
fn scores(suite: Suite) -> Vec<Scores> {
    let paths = Paths::of_repository();
    let library = Library::open(&paths.bench.join("references"), &paths.cd()).unwrap();
    let Some(assets) = Assets::load(&paths).unwrap() else {
        eprintln!("skipping: no extracted CD");
        return Vec::new();
    };
    let cases = find(&paths, &library, &[suite]).unwrap();
    if cases.is_empty() {
        eprintln!("skipping: no {} to compare with", suite.name());
    }
    let mut out = Vec::new();
    each(&cases, &library, &assets, true, |i, prepared| {
        let id = &cases[i].id;
        let p = prepared.unwrap_or_else(|e| panic!("{id}: {e:#}")).draw(&());
        let s = compare(&p.ours, &p.theirs, p.mask.as_deref()).unwrap();
        println!("{:5.1}  {id}", s.score);
        if library.flag(id).is_none() {
            out.push(s);
        }
    });
    out
}

fn mean(of: &[Scores], f: impl Fn(&Scores) -> f64) -> f64 {
    let m = of.iter().map(f).sum::<f64>() / of.len() as f64;
    println!("mean {m:.2} over {}", of.len());
    m
}

// The floors below are ratchets: raise them as renders improve.

#[test]
fn bryce_accuracy_of_scenes() {
    let s = scores(Suite::Scenes);
    if !s.is_empty() {
        assert!(mean(&s, |s| s.score) > 86.0);
    }
}

#[test]
fn bryce_accuracy_of_materials() {
    let s = scores(Suite::Materials);
    if !s.is_empty() {
        assert!(s.len() >= 388, "only {} presets are captured", s.len());
        assert!(mean(&s, |s| s.score) > 80.0);
    }
}

#[test]
fn bryce_accuracy_of_textures() {
    let s = scores(Suite::Textures);
    if !s.is_empty() {
        assert_eq!(s.len(), 194);
        // Against the evaluator's own pictures (`refs textures`); the CD's saved thumbnails,
        // used where those haven't been drawn, are often out of date.
        let drawn = Paths::of_repository().bench.join("references/textures");
        assert!(mean(&s, |s| s.score) > if drawn.is_dir() { 99.0 } else { 85.0 });
    }
}

/// The score has to tell a good render from any old picture: different scenes score low
/// against each other.
#[test]
fn unrelated_pictures_score_low() {
    let paths = Paths::of_repository();
    let library = Library::open(&paths.bench.join("references"), &paths.cd()).unwrap();
    let pictures: Vec<_> = library
        .references()
        .map(|(id, r)| vybe_bench::picture::halve(&library.picture(id, r).unwrap()))
        .collect();
    // Tutorials come in near-identical pairs side by side, so compare across the library.
    let half = pictures.len() / 2;
    let s: Vec<Scores> = (0..half)
        .filter_map(|i| compare(&pictures[i], &pictures[i + half], None).ok())
        .collect();
    if s.is_empty() {
        eprintln!("skipping: no reference renders");
        return;
    }
    assert!(mean(&s, |s| s.score) < 15.0);
    mean(&s, |s| s.pixel);
}
