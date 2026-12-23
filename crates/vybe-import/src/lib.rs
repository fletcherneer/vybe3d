//! Builds a vybe3d asset library from the user's **own** Bryce 3D CD.
//!
//! vybe3d ships no Bryce content. Users point this at their disc in whichever form they have it:
//! - a disc image (`.iso`, or a macOS `.cdr` "DVD/CD master"),
//! - the raw disc device (`/dev/sr0` on Linux),
//! - the mounted disc folder (`D:\`, `/media/<user>/<label>`, `/Volumes/<label>`).
//!
//! The library gets the disc's files in `cd/` and the program files unpacked from the
//! installer archive (`data.1`) in `prog/`. The library is private to the user's machine and
//! is never meant to be redistributed.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use vybe_is3::Is3Archive;
use vybe_iso::IsoImage;

/// Written into every library this crate creates, so a re-import never clobbers a folder of
/// someone else's files.
pub const MARKER: &str = ".vybe3d-library";

/// Top-level CD items that are other companies' redistributables, not Bryce content.
/// Users don't need them, so user imports leave them out.
const THIRD_PARTY: [&str; 3] = [
    "DirectX5",
    "Adobe Acrobat Reader 3",
    "QuickTime Installer.EXE",
];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}: {err}", path.display())]
    Io { path: PathBuf, err: io::Error },
    #[error("couldn't read the disc image: {0}")]
    Iso(#[from] vybe_iso::Error),
    #[error("couldn't unpack the installer archive (data.1): {0}")]
    Is3(#[from] vybe_is3::Error),
    #[error("{} doesn't look like the Bryce 3D CD: {reason}", path.display())]
    NotBryce { path: PathBuf, reason: &'static str },
    #[error(
        "{} already contains other files; choose an empty or new folder",
        .0.display()
    )]
    DestInUse(PathBuf),
    #[error("unsafe path on the disc: {0}")]
    UnsafePath(String),
}

pub type Result<T> = std::result::Result<T, Error>;

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> Error + '_ {
    move |err| Error::Io {
        path: path.to_path_buf(),
        err,
    }
}

/// Where the Bryce 3D CD is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A disc image file or a raw disc device.
    Image(PathBuf),
    /// The disc mounted as a folder.
    Folder(PathBuf),
}

impl Source {
    pub fn new(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let meta = fs::metadata(&path).map_err(io_err(&path))?;
        Ok(if meta.is_dir() {
            Self::Folder(path)
        } else {
            Self::Image(path)
        })
    }

    pub fn path(&self) -> &Path {
        match self {
            Self::Image(p) | Self::Folder(p) => p,
        }
    }
}

/// How much of the disc to take.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Also copy third-party redistributables (DirectX, Acrobat, QuickTime installers).
    pub third_party: bool,
    /// Also keep Mac resource forks as `<file>.rsrc` (disc images only).
    pub resource_forks: bool,
    /// Write into a non-empty folder even if it isn't a vybe3d library (developer extraction).
    pub any_destination: bool,
}

impl Options {
    /// What end users get: Bryce's own files only.
    pub const USER: Self = Self {
        third_party: false,
        resource_forks: false,
        any_destination: false,
    };
    /// A complete copy for reverse engineering (`vybe-tools extract`).
    pub const DEVELOPER: Self = Self {
        third_party: true,
        resource_forks: true,
        any_destination: true,
    };
}

pub enum Progress<'a> {
    Copying {
        done: u64,
        total: u64,
        path: &'a str,
    },
    Unpacking {
        done: usize,
        total: usize,
    },
}

#[derive(Debug, Default)]
pub struct Summary {
    pub cd_files: usize,
    pub prog_files: usize,
    pub skipped: usize,
}

/// The standard per-user library location:
/// - Linux: `$XDG_DATA_HOME/vybe3d/library` (`~/.local/share/vybe3d/library`)
/// - macOS: `~/Library/Application Support/vybe3d/library`
/// - Windows: `%APPDATA%\vybe3d\library`
pub fn default_library_dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    }?;
    Some(base.join("vybe3d").join("library"))
}

/// Whether `dir` holds an imported library.
pub fn is_library(dir: &Path) -> bool {
    dir.join("cd").is_dir()
        && fs::read_to_string(dir.join(MARKER)).is_ok_and(|s| s.contains("status: complete"))
}

/// Inserted Bryce 3D discs this machine can see: mounted folders, plus (Linux) disc drives.
pub fn find_discs() -> Vec<Source> {
    let mut found = Vec::new();
    for dir in mount_points() {
        if child_ci(&dir, "data.1").is_some_and(|p| p.is_file())
            && child_ci(&dir, "Sky Libraries").is_some_and(|p| p.is_dir())
        {
            found.push(Source::Folder(dir));
        }
    }
    if found.is_empty() && cfg!(target_os = "linux") {
        for dev in ["/dev/sr0", "/dev/sr1", "/dev/sr2", "/dev/sr3"] {
            if IsoImage::open(dev).is_ok_and(|img| img.find("data.1").is_some()) {
                found.push(Source::Image(dev.into()));
            }
        }
    }
    found
}

fn mount_points() -> Vec<PathBuf> {
    let subdirs = |p: &Path| -> Vec<PathBuf> {
        fs::read_dir(p)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect()
    };
    let mut out = Vec::new();
    if cfg!(windows) {
        for letter in b'C'..=b'Z' {
            let root = PathBuf::from(format!("{}:\\", letter as char));
            if root.is_dir() {
                out.push(root);
            }
        }
    } else if cfg!(target_os = "macos") {
        out.extend(subdirs(Path::new("/Volumes")));
    } else {
        // /media/<label>, /media/<user>/<label>, /run/media/<user>/<label>, /mnt/<label>.
        for base in ["/media", "/run/media"] {
            for d in subdirs(Path::new(base)) {
                out.extend(subdirs(&d));
                out.push(d);
            }
        }
        out.extend(subdirs(Path::new("/mnt")));
    }
    out
}

/// Case-insensitive lookup of `name` directly inside `dir`.
fn child_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        .map(|e| e.path())
}

/// Joins a disc-relative `/`-separated path onto `root`, refusing anything that could escape it.
fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel.trim_start_matches('/'));
    if p.as_os_str().is_empty() || !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(Error::UnsafePath(rel.into()));
    }
    Ok(root.join(p))
}

fn is_third_party(rel: &str) -> bool {
    let top = rel.trim_start_matches('/').split('/').next().unwrap_or("");
    THIRD_PARTY.iter().any(|t| t.eq_ignore_ascii_case(top))
}

/// One file to copy from the disc.
struct CdFile {
    /// `/`-separated path relative to the disc root.
    rel: String,
    size: u64,
    from: From,
}

enum From {
    Iso(vybe_iso::Entry),
    Disk(PathBuf),
}

enum Disc {
    Iso(IsoImage),
    Folder(PathBuf),
}

impl Disc {
    fn open(source: &Source) -> Result<Self> {
        Ok(match source {
            Source::Image(p) => Self::Iso(IsoImage::open(p)?),
            Source::Folder(p) => Self::Folder(p.clone()),
        })
    }

    fn files(&self, opts: &Options) -> Result<Vec<CdFile>> {
        match self {
            Self::Iso(img) => Ok(img
                .entries()
                .iter()
                .filter(|e| !e.is_dir && (opts.resource_forks || !e.associated))
                .map(|e| CdFile {
                    rel: if e.associated {
                        format!("{}.rsrc", e.path)
                    } else {
                        e.path.clone()
                    },
                    size: u64::from(e.size),
                    from: From::Iso(e.clone()),
                })
                .collect()),
            Self::Folder(root) => {
                let mut out = Vec::new();
                walk(root, "", &mut out, 0)?;
                Ok(out)
            }
        }
    }

    fn read(&mut self, f: &CdFile) -> Result<Vec<u8>> {
        match (self, &f.from) {
            (Self::Iso(img), From::Iso(e)) => Ok(img.read(e)?),
            (_, From::Disk(p)) => fs::read(p).map_err(io_err(p)),
            (Self::Folder(_), From::Iso(_)) => unreachable!("folder discs list disk files"),
        }
    }
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<CdFile>, depth: usize) -> Result<()> {
    if depth > 32 {
        return Ok(());
    }
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(io_err(dir))?
        .collect::<io::Result<_>>()
        .map_err(io_err(dir))?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let kind = e.file_type().map_err(io_err(&path))?;
        let rel = format!("{prefix}/{}", e.file_name().to_string_lossy());
        if kind.is_symlink() {
            continue; // Discs don't have links; don't follow any off the disc.
        } else if kind.is_dir() {
            walk(&path, &rel, out, depth + 1)?;
        } else if kind.is_file() {
            let size = e.metadata().map_err(io_err(&path))?.len();
            out.push(CdFile {
                rel,
                size,
                from: From::Disk(path),
            });
        }
    }
    Ok(())
}

/// Checks `source` is the Bryce 3D CD without copying anything; returns the installer archive.
fn verify(disc: &mut Disc, files: &[CdFile], source: &Path) -> Result<Vec<u8>> {
    let not_bryce = |reason| Error::NotBryce {
        path: source.to_path_buf(),
        reason,
    };
    let data1 = files
        .iter()
        .find(|f| f.rel.trim_start_matches('/').eq_ignore_ascii_case("data.1"))
        .ok_or_else(|| not_bryce("there is no data.1 installer archive at its top level"))?;
    let raw = disc.read(data1)?;
    let arc =
        Is3Archive::parse(&raw).map_err(|_| not_bryce("data.1 isn't an InstallShield archive"))?;
    let has_program = arc.files().iter().any(|f| {
        f.path
            .rsplit('/')
            .next()
            .is_some_and(|n| n.eq_ignore_ascii_case("Bryce 3D.exe"))
    });
    if !has_program {
        return Err(not_bryce("its installer doesn't contain Bryce 3D"));
    }
    Ok(raw)
}

fn prepare_destination(dest: &Path, opts: &Options) -> Result<()> {
    if dest.exists() {
        let mut items = fs::read_dir(dest).map_err(io_err(dest))?;
        let empty = items.next().is_none();
        if !empty && !opts.any_destination && !dest.join(MARKER).is_file() {
            return Err(Error::DestInUse(dest.to_path_buf()));
        }
    }
    fs::create_dir_all(dest).map_err(io_err(dest))?;
    write_marker(dest, "importing")
}

fn write_marker(dest: &Path, status: &str) -> Result<()> {
    let path = dest.join(MARKER);
    let text = format!(
        "vybe3d library\nstatus: {status}\n\
         Contents come from your own Bryce 3D CD and remain copyrighted by their owners.\n\
         For your own use only: don't share or upload this folder.\n"
    );
    fs::write(&path, text).map_err(io_err(&path))
}

fn write(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io_err(dir))?;
    }
    fs::write(path, data).map_err(io_err(path))
}

/// Builds a library in `dest` from the Bryce 3D CD at `source`: the disc's files go in
/// `dest/cd`, and the program files from its installer go in `dest/prog`. Importing again
/// into the same library refreshes it.
pub fn import(
    source: &Source,
    dest: &Path,
    opts: Options,
    progress: &mut dyn FnMut(Progress),
) -> Result<Summary> {
    let mut disc = Disc::open(source)?;
    let all = disc.files(&opts)?;
    let data1 = verify(&mut disc, &all, source.path())?;
    prepare_destination(dest, &opts)?;

    let mut summary = Summary::default();
    let files: Vec<&CdFile> = all
        .iter()
        .filter(|f| {
            let keep = opts.third_party || !is_third_party(&f.rel);
            summary.skipped += usize::from(!keep);
            keep
        })
        .collect();
    let total = files.iter().map(|f| f.size).sum();
    let cd = dest.join("cd");
    let mut done = 0;
    for f in files {
        progress(Progress::Copying {
            done,
            total,
            path: &f.rel,
        });
        let out = safe_join(&cd, &f.rel)?;
        match &f.from {
            From::Disk(p) => {
                if let Some(dir) = out.parent() {
                    fs::create_dir_all(dir).map_err(io_err(dir))?;
                }
                fs::copy(p, &out).map_err(io_err(p))?;
            }
            From::Iso(_) => write(&out, &disc.read(f)?)?,
        }
        done += f.size;
        summary.cd_files += 1;
    }

    let arc = Is3Archive::parse(&data1)?;
    let n = arc.files().len();
    for (i, f) in arc.files().iter().enumerate() {
        progress(Progress::Unpacking { done: i, total: n });
        write(&safe_join(dest, &f.path)?, &arc.extract(f)?)?;
        summary.prog_files += 1;
    }
    progress(Progress::Unpacking { done: n, total: n });
    write_marker(dest, "complete")?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vybe-import-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn paths() {
        assert!(safe_join(Path::new("r"), "/Sky Libraries/a.bsk").is_ok());
        for bad in ["", "/", "../x", "a/../../x"] {
            assert!(safe_join(Path::new("r"), bad).is_err(), "{bad}");
        }
        assert!(is_third_party("/DirectX5/setup.exe"));
        assert!(is_third_party("/quicktime installer.exe"));
        assert!(!is_third_party("/Sky Libraries/x.bsk"));
    }

    #[test]
    fn refuses_folders_that_arent_the_bryce_cd() {
        let src = temp("notbryce");
        fs::write(src.join("readme.txt"), "hi").unwrap();
        let dest = temp("notbryce-out").join("lib");
        let err = import(
            &Source::new(&src).unwrap(),
            &dest,
            Options::USER,
            &mut |_| {},
        );
        assert!(matches!(err, Err(Error::NotBryce { .. })), "{err:?}");
        assert!(!dest.exists(), "nothing is written for a wrong disc");

        fs::write(src.join("DATA.1"), "not an archive").unwrap();
        let err = import(
            &Source::new(&src).unwrap(),
            &dest,
            Options::USER,
            &mut |_| {},
        );
        assert!(matches!(err, Err(Error::NotBryce { .. })), "{err:?}");
    }

    #[test]
    fn never_writes_into_someone_elses_folder() {
        let dest = temp("inuse");
        fs::write(dest.join("thesis.doc"), "precious").unwrap();
        assert!(matches!(
            prepare_destination(&dest, &Options::USER),
            Err(Error::DestInUse(_))
        ));
        // An existing library (or an empty folder) is fine.
        fs::write(dest.join(MARKER), "vybe3d library").unwrap();
        prepare_destination(&dest, &Options::USER).unwrap();
        assert!(!is_library(&dest));
        fs::create_dir(dest.join("cd")).unwrap();
        write_marker(&dest, "complete").unwrap();
        assert!(is_library(&dest));
    }

    /// The real thing, when the developer has the CD image (`VYBE_ISO`, default
    /// `./Bryce3DCD.iso`): it must be recognised (skips otherwise).
    #[test]
    fn recognises_the_bryce_cd() {
        let iso = std::env::var_os("VYBE_ISO")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Bryce3DCD.iso"));
        if !iso.is_file() {
            eprintln!("skipping: no CD image at {}", iso.display());
            return;
        }
        let source = Source::new(&iso).unwrap();
        let mut disc = Disc::open(&source).unwrap();
        let files = disc.files(&Options::USER).unwrap();
        verify(&mut disc, &files, &iso).unwrap();
        assert!(files.iter().any(|f| f.rel.contains("Sky Libraries/")));
        assert!(files.iter().any(|f| is_third_party(&f.rel)));
    }
}
