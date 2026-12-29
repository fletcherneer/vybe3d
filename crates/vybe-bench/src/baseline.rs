//! The scores we've accepted: a run that falls below them has made something worse.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::metric;

/// How far a score may fall before it counts as worse. Renders repeat exactly, so this only
/// forgives changes nobody could see.
pub const TOLERANCE: f64 = 0.25;

/// Accepted scores by mode (`full`, `quick`), then by case.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Baseline {
    metric: u32,
    modes: BTreeMap<String, BTreeMap<String, f64>>,
}

impl Baseline {
    /// Empty if there's no file yet, or its scores came from another formula.
    pub fn load(path: &Path) -> Result<Self> {
        let data = match std::fs::read(path) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let b: Self =
            serde_json::from_slice(&data).with_context(|| format!("in {}", path.display()))?;
        Ok(if b.metric == metric::VERSION {
            b
        } else {
            Self::default()
        })
    }

    pub fn get(&self, mode: &str, case: &str) -> Option<f64> {
        self.modes.get(mode)?.get(case).copied()
    }

    /// Takes these scores as the new standard, leaving cases that aren't among them alone.
    pub fn accept(
        &mut self,
        mode: &str,
        version: u32,
        scores: impl IntoIterator<Item = (String, f64)>,
    ) -> Result<usize> {
        ensure!(
            version == metric::VERSION,
            "that run was scored with formula {version}, not {}",
            metric::VERSION
        );
        self.metric = version;
        let known = self.modes.entry(mode.to_owned()).or_default();
        let mut n = 0;
        for (id, s) in scores {
            known.insert(id, s);
            n += 1;
        }
        Ok(n)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crate::write_whole(path, &serde_json::to_vec_pretty(self)?)
            .with_context(|| format!("writing {}", path.display()))
    }
}

/// Whether `score` is worse than what was accepted.
pub fn worse(score: f64, accepted: Option<f64>) -> bool {
    accepted.is_some_and(|a| score < a - TOLERANCE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepted_scores_are_kept_per_mode() {
        let dir = std::env::temp_dir().join(format!("vybe-bench-baseline-{}", std::process::id()));
        let path = dir.join("baseline.json");
        let mut b = Baseline::load(&path).unwrap();
        let v = metric::VERSION;
        b.accept("full", v, [("a".into(), 90.0), ("b".into(), 80.0)])
            .unwrap();
        b.accept("full", v, [("a".into(), 95.0)]).unwrap();
        assert!(b.accept("full", v + 1, []).is_err());
        b.save(&path).unwrap();
        let b = Baseline::load(&path).unwrap();
        assert_eq!(b.get("full", "a"), Some(95.0));
        assert_eq!(b.get("full", "b"), Some(80.0));
        assert_eq!(b.get("quick", "a"), None);
        // Another formula's scores mean nothing here; a broken file is reported.
        std::fs::write(&path, r#"{"metric":0,"modes":{"full":{"a":1.0}}}"#).unwrap();
        assert_eq!(Baseline::load(&path).unwrap().get("full", "a"), None);
        std::fs::write(&path, "{").unwrap();
        assert!(Baseline::load(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_a_real_drop_is_worse() {
        assert!(!worse(10.0, None));
        assert!(!worse(90.0, Some(90.2)));
        assert!(worse(89.0, Some(90.0)));
        assert!(!worse(99.0, Some(90.0)));
    }
}
