//! Command-line actions that run instead of opening the window: `vybe3d import`, `--help`.

use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use vybe_import::{Options, Progress, Source};

const HELP: &str = "\
vybe3d: a 3D landscape editor (work in progress)

USAGE:
    vybe3d [FILES…] [--data DIR] [--sky NAME] [--material NAME] [--face-sun]
    vybe3d import [SOURCE] [--to DIR]

Opening FILES: a .vybe project opens; OBJ, DXF and TIFF files are added as layers.

    --data DIR    use the Bryce library in DIR instead of the default one
    --sky NAME    start with this sky preset selected
    --material NAME   put this material preset on FILES (or on a new sphere)
    --face-sun    point the camera at the sun
    --export FILE.png   render the scene to a PNG image, then quit
    --size WxH          the image size for --export (default 1920x1080)
    --render            ray trace the --export image instead of using the preview renderer

import: copy the Bryce 3D assets from YOUR OWN Bryce 3D CD into your library
(vybe3d ships none). SOURCE is any of:
    a disc image                 Bryce3DCD.iso, or a macOS .cdr \"DVD/CD master\"
    the mounted disc             D:\\   /media/you/BRYCE3D   /Volumes/BRYCE3D
    the disc drive (Linux)       /dev/sr0
Leave SOURCE out to use the Bryce 3D disc in your drive.
    --to DIR      put the library in DIR (default: the standard location below)

Default library: ";

/// Handles a command-line action if there is one, returning `Some(exit code)`.
pub fn run() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("import") => import(&args[1..]),
        Some("-h" | "--help" | "help") => {
            help();
            Ok(())
        }
        _ => return None,
    };
    Some(match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e:#}");
            1
        }
    })
}

fn help() {
    let lib = vybe_import::default_library_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_else(|| "(none: set --to)".into());
    println!("{HELP}{lib}");
}

fn import(args: &[String]) -> Result<()> {
    let mut source = None;
    let mut dest = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--to" => dest = Some(PathBuf::from(it.next().context("--to needs a folder")?)),
            "-h" | "--help" => {
                help();
                return Ok(());
            }
            s if s.starts_with("--") => bail!("unknown option {s} (see vybe3d --help)"),
            s if source.is_none() => source = Some(PathBuf::from(s)),
            s => bail!("unexpected argument {s} (see vybe3d --help)"),
        }
    }

    let source = match source {
        Some(p) => Source::new(p)?,
        None => pick_disc()?,
    };
    let dest = match dest {
        Some(d) => d,
        None => vybe_import::default_library_dir()
            .context("couldn't work out where to put the library; pass --to DIR")?,
    };

    println!("Importing from {}", source.path().display());
    println!("Into           {}", dest.display());
    let mut last = String::new();
    let mut show = |p: Progress| {
        let line = match p {
            Progress::Copying { done, total, .. } => {
                format!("Copying disc files   {:>3}%", done * 100 / total.max(1))
            }
            Progress::Unpacking { done, total } => {
                format!("Unpacking program    {:>3}%", done * 100 / total.max(1))
            }
        };
        if line != last {
            print!("\r{line}");
            let _ = std::io::stdout().flush();
            last = line;
        }
    };
    let summary = vybe_import::import(&source, &dest, Options::USER, &mut show)?;
    println!(
        "\rDone: {} disc files and {} program files imported{}.",
        summary.cd_files,
        summary.prog_files,
        match summary.skipped {
            0 => String::new(),
            n => format!(" ({n} third-party installer files left out)"),
        }
    );
    if Some(&dest) == vybe_import::default_library_dir().as_ref() {
        println!("Start vybe3d and it will find the library automatically.");
    } else {
        println!("Start vybe3d with: vybe3d --data \"{}\"", dest.display());
    }
    println!("This library is for your own use: please don't share or upload it.");
    Ok(())
}

fn pick_disc() -> Result<Source> {
    let discs = vybe_import::find_discs();
    match discs.len() {
        0 => bail!(
            "no Bryce 3D disc found. Insert the CD (and make sure it's mounted), or name the \
             disc or a disc image: vybe3d import <path> (see vybe3d --help)"
        ),
        1 => Ok(discs.into_iter().next().expect("one disc")),
        _ => {
            let list: Vec<String> = discs
                .iter()
                .map(|d| format!("    vybe3d import \"{}\"", d.path().display()))
                .collect();
            bail!(
                "more than one Bryce 3D disc found; pick one:\n{}",
                list.join("\n")
            )
        }
    }
}
