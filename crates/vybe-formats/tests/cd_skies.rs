//! Decodes every sky on the CD (libraries and scenes). Skips without `re/extracted`.

use std::path::{Path, PathBuf};
use vybe_ccmf::CcmfFile;
use vybe_formats::sky::{Sky, SkyMode, SunLight, read_library};

fn files(ext: &str) -> Vec<PathBuf> {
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
    let mut v = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted"),
        &mut v,
    );
    v.retain(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)));
    v
}

fn in_unit(c: vybe_formats::Rgb) -> bool {
    c.0.iter().all(|v| (-1e-3..=1.001).contains(v))
}

fn check(sky: &Sky, sun: Option<&SunLight>, what: &str) {
    for (n, c) in [
        ("base", sky.base_color),
        ("horizon", sky.horizon_color),
        ("haze", sky.haze_color),
        ("fog", sky.fog_color),
    ] {
        assert!(in_unit(c), "{what}: {n} colour out of range {c:?}");
    }
    assert!(
        (0.0..=1.0).contains(&sky.fog_amount),
        "{what}: fog amount {}",
        sky.fog_amount
    );
    assert!((0.0..=360.0).contains(&sky.moon_phase_angle), "{what}");
    if let Some(s) = sun {
        let len = s.direction.iter().map(|v| v * v).sum::<f64>().sqrt();
        assert!(
            (len - 1.0).abs() < 1e-3,
            "{what}: sun vector not unit ({len})"
        );
    }
}

#[test]
fn every_sky_library_decodes() {
    let bsk = files("bsk");
    if bsk.is_empty() {
        eprintln!("skipping: no extracted CD");
        return;
    }
    let mut n = 0;
    for p in bsk {
        let f = CcmfFile::parse(std::fs::read(&p).unwrap()).unwrap();
        for preset in read_library(&f).unwrap_or_else(|e| panic!("{}: {e}", p.display())) {
            check(
                &preset.sky,
                preset.sun.as_ref(),
                &format!("{} / {}", p.display(), preset.name),
            );
            assert!(preset.sun.is_some() && preset.preview.is_some());
            assert!(
                matches!(preset.sky.flags & 0xf, 0 | 3 | 5 | 9),
                "{}: unexpected mode bits {:#x}",
                preset.name,
                preset.sky.flags
            );
            n += 1;
        }
    }
    assert!(n >= 147, "expected all sky presets, got {n}");
}

#[test]
fn every_scene_sky_decodes() {
    let mut n = 0;
    for p in files("br3") {
        let f = CcmfFile::parse(std::fs::read(&p).unwrap()).unwrap();
        let presets = read_library(&f).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        for preset in &presets {
            check(&preset.sky, preset.sun.as_ref(), &p.display().to_string());
        }
        n += presets.len();
    }
    eprintln!("{n} scene skies");
}

/// Bryce's own thumbnails are ground truth: in Atmosphere Off mode with no haze the sky is
/// exactly the background colour, so the decoded colour must match the rendered pixels.
/// (With haze, the haze colour blends in: "Because the Night" has black haze and renders darker.)
#[test]
fn atmosphere_off_thumbnails_match_decoded_colour() {
    let mut checked = 0;
    for p in files("bsk") {
        let f = CcmfFile::parse(std::fs::read(&p).unwrap()).unwrap();
        for preset in read_library(&f).unwrap() {
            if preset.sky.mode() != SkyMode::AtmosphereOff || preset.sky.haze_amount > 0.0 {
                continue;
            }
            let img = preset.preview.as_ref().unwrap();
            let want = preset
                .sky
                .default_color
                .0
                .map(|v| (v * 255.0).round() as i32);
            let got = img.pixel(img.width / 2, 1).map(i32::from);
            let diff = (0..3).map(|i| (want[i] - got[i]).abs()).max().unwrap();
            assert!(
                diff <= 2,
                "{}: rendered {got:?}, decoded {want:?}",
                preset.name
            );
            checked += 1;
        }
    }
    if !files("bsk").is_empty() {
        assert!(
            checked >= 5,
            "only {checked} haze-free atmosphere-off presets"
        );
    }
}

#[test]
fn the_moon_picture_decodes() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../re/extracted/prog/Data");
    let parse = |name: &str| {
        let bytes = std::fs::read(data.join(name)).ok()?;
        Some(vybe_ccmf::CcmfFile::parse(bytes).unwrap())
    };
    let (Some(moon), Some(other)) = (parse("moonimage.dat"), parse("menus.dat")) else {
        eprintln!("skipping: no extracted CD");
        return;
    };
    let picture = vybe_formats::picture::moon_image(&moon).unwrap();
    assert_eq!((picture.width, picture.height), (256, 256));
    assert_eq!(picture.rgb.len(), 256 * 256);
    assert!(vybe_formats::picture::moon_image(&other).is_err());
}
