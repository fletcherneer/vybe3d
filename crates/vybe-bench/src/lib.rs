//! vybe3d's test bench. It runs the code tests and renders every case we have Bryce's own
//! picture of (CD scenes, material and texture presets), shows it happening on a page that
//! ends up as the report, and scores each render by a fixed formula (`docs/testing.md`).
//!
//! Everything it writes (references, runs, baseline) shows Bryce content, so it all lives in
//! the git-ignored `re/bench/`.

pub mod baseline;
pub mod cases;
pub mod code;
pub mod library;
pub mod metric;
pub mod oracle;
pub mod picture;
pub mod run;

use std::path::{Path, PathBuf};

/// Where the bench finds and keeps things.
#[derive(Debug, Clone)]
pub struct Paths {
    /// The repository.
    pub root: PathBuf,
    /// The extracted CD (`cd/`) and installed program (`prog/`).
    pub data: PathBuf,
    /// The bench's own folder: `references/`, `runs/`, `baseline.json`.
    pub bench: PathBuf,
}

impl Paths {
    /// The usual places in the repository this was built from.
    pub fn of_repository() -> Self {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = here.ancestors().nth(2).unwrap_or(here).to_path_buf();
        Self {
            data: root.join("re/extracted"),
            bench: root.join("re/bench"),
            root,
        }
    }

    pub fn cd(&self) -> PathBuf {
        self.data.join("cd")
    }

    pub fn runs(&self) -> PathBuf {
        self.bench.join("runs")
    }
}

/// Writes a file so that nobody ever reads half of it.
pub fn write_whole(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    std::fs::write(&part, data)?;
    std::fs::rename(&part, path)
}

/// Seconds since 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `2026-12-28_141503`, in UTC: names that sort by time.
pub fn time_name(secs: u64) -> String {
    // Days to a date, counting years from March so that leap days come last.
    let days = secs / 86_400 + 719_468;
    let era = days / 146_097;
    let of_era = days % 146_097;
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let m = (5 * of_year + 2) / 153;
    let day = of_year - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = year + era * 400 + u64::from(month <= 2);
    let (h, min, s) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
    format!("{year:04}-{month:02}-{day:02}_{h:02}{min:02}{s:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_names_are_dates() {
        assert_eq!(time_name(0), "1970-01-01_000000");
        assert_eq!(time_name(951_782_400), "2000-02-29_000000");
        assert_eq!(time_name(1_798_675_199), "2026-12-30_235959");
    }
}
