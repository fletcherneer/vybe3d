use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use vybe_ccmf::CcmfFile;
use vybe_iso::IsoImage;

#[derive(Parser)]
#[command(about = "Extraction tools for the Bryce 3D CD image")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List every file on the ISO.
    Ls { iso: PathBuf },
    /// Extract the whole CD (image, device or mounted folder) into <out>/cd, plus the installed
    /// program from data.1 into <out>/prog. Keeps everything, resource forks included.
    Extract { iso: PathBuf, out: PathBuf },
    /// List the resources in a CCmF container (.br3/.mat/.obp/.bsk/.brt/.dat).
    Ccmf {
        file: PathBuf,
        /// Write each resource payload to <dump>/<type>/<id>_<entry>.bin
        #[arg(long)]
        dump: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Ls { iso } => {
            let img = IsoImage::open(&iso)?;
            for e in img.entries() {
                let kind = if e.is_dir {
                    'd'
                } else if e.associated {
                    'a'
                } else {
                    '-'
                };
                println!("{kind} {:>10} {}", e.size, e.path);
            }
        }
        Cmd::Extract { iso, out } => extract(&iso, &out)?,
        Cmd::Ccmf { file, dump } => ccmf(&file, dump.as_deref())?,
    }
    Ok(())
}

/// Joins an archive-relative path onto `root`, refusing anything that could escape it.
fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel = Path::new(rel.trim_start_matches('/'));
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        bail!("unsafe path in archive: {}", rel.display());
    }
    Ok(root.join(rel))
}

fn write(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, data).with_context(|| format!("writing {}", path.display()))
}

fn extract(source: &Path, out: &Path) -> Result<()> {
    let source = vybe_import::Source::new(source)?;
    let s = vybe_import::import(&source, out, vybe_import::Options::DEVELOPER, &mut |_| {})?;
    println!(
        "cd: {} files -> {}\ndata.1: {} files -> {}",
        s.cd_files,
        out.join("cd").display(),
        s.prog_files,
        out.join("prog").display()
    );
    Ok(())
}

fn ccmf(file: &Path, dump: Option<&Path>) -> Result<()> {
    let f = CcmfFile::parse(fs::read(file)?)?;
    println!("format: {:?}, {} entries", f.format(), f.entry_count());
    for r in f.resources()? {
        let data = f.resource_data(&r)?;
        println!(
            "{:<16} id={:08x} entry={:<5} aux={:<5} size={:<7} user={:?} {:?}",
            r.type_name,
            r.id,
            r.data_entry,
            r.aux_entry,
            data.len(),
            r.user,
            r.name
        );
        if let Some(root) = dump {
            let dir = safe_join(root, &r.type_name.replace(['/', '\\'], "_"))?;
            write(
                &dir.join(format!("{:08x}_{}.bin", r.id, r.data_entry)),
                &data,
            )?;
        }
    }
    Ok(())
}
