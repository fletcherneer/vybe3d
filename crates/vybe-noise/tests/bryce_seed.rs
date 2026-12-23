//! With the extracted CD present, builds the tables from the real Axiom.dll seed.
use std::path::Path;

#[test]
fn builds_tables_from_users_axiom_dll() {
    let dll = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted/prog/Axiom.dll");
    let Ok(bytes) = std::fs::read(&dll) else {
        eprintln!("skipping: {} not found", dll.display());
        return;
    };
    let seed = vybe_formats::pe::bryce_noise_seed(&bytes).unwrap();
    let t = vybe_noise::Tables::from_seed(&seed);
    let mut seen = [false; 256];
    for i in 0..256 {
        seen[t.uiu(i) as usize] = true;
    }
    assert!(seen.iter().all(|&s| s));
}
