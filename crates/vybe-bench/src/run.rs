//! One run of the bench: does the work, and keeps `run.js` and the pictures in the run's folder
//! up to date so its `index.html` can show it live. The page reloads `run.js` twice a second
//! as a script, which works straight from disk: there's no server. When the run is over, the
//! same page is the report.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use vybe_render::Image;

use crate::baseline::{self, Baseline};
use crate::cases::{self, Assets, Case, Suite, Watch};
use crate::code::{self, Tests};
use crate::library::{Library, Status};
use crate::metric::{self, Scores};
use crate::{Paths, now, picture, time_name};

const PAGE: &str = include_str!("page.html");
/// How often the page's data is written.
const TICK: Duration = Duration::from_millis(400);
/// How many earlier runs the report lists.
const EARLIER: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Waiting,
    Running,
    Done,
    /// Couldn't be rendered or compared.
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Row {
    pub id: String,
    pub suite: Suite,
    pub name: String,
    pub group: String,
    pub state: State,
    /// Its pictures are `<files>-ours.png`, `-bryce.png` and `-diff.png`.
    pub files: String,
    pub scores: Option<Scores>,
    /// The accepted score, and whether this one is worse.
    pub accepted: Option<f64>,
    pub worse: bool,
    pub seconds: f64,
    pub skipped: usize,
    /// Why its reference can't be trusted, if so.
    pub flag: Option<String>,
    pub error: Option<String>,
}

/// A suite's figures, over the cases with a trusted reference.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub suite: Suite,
    /// How many cases the averages are over.
    pub cases: usize,
    pub mean: f64,
    pub median: f64,
    pub lowest: f64,
    /// Mean of the older, lenient figure ([`Scores::pixel`]).
    pub pixel: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Earlier {
    pub id: String,
    pub started: u64,
    pub commit: String,
    pub summaries: Vec<Summary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferenceRow {
    pub id: String,
    pub state: String,
    pub origin: String,
    pub size: String,
    pub added: u64,
    pub flag: Option<String>,
}

/// Everything the page shows; also kept as `run.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub metric: u32,
    /// `full` or `quick`: they aren't comparable with each other.
    pub mode: String,
    /// Whether every case ran, rather than a chosen few.
    pub whole: bool,
    pub commit: String,
    pub started: u64,
    /// When this was written: the page tells from it whether the run is still alive.
    pub updated: u64,
    pub finished: Option<u64>,
    pub tests: Option<Tests>,
    pub cases: Vec<Row>,
    pub summaries: Vec<Summary>,
    /// Counts up as the picture being rendered (`live.png`) changes.
    pub live: u64,
    pub notes: Vec<String>,
    pub references: Vec<ReferenceRow>,
    pub earlier: Vec<Earlier>,
}

impl Run {
    /// Whether nothing failed or got worse.
    pub fn passed(&self) -> bool {
        self.tests.as_ref().is_none_or(|t| t.failed.is_empty())
            && !self
                .cases
                .iter()
                .any(|c| c.worse || c.state == State::Error)
    }
}

pub struct Options {
    pub suites: Vec<Suite>,
    pub code: bool,
    pub quick: bool,
    /// Only cases with one of these in their id (any case); empty for all.
    pub only: Vec<String>,
}

impl Options {
    fn wants(&self, id: &str) -> bool {
        let id = id.to_lowercase();
        self.only.is_empty() || self.only.iter().any(|o| id.contains(&o.to_lowercase()))
    }
}

/// What the page's writer and the renderer share.
struct Shared {
    run: Mutex<Run>,
    /// The picture as far as it's drawn, if it has changed since it was last written.
    live: Mutex<Option<Image>>,
    dir: PathBuf,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn write(&self) -> Result<()> {
        let live = lock(&self.live).take();
        if let Some(img) = &live {
            picture::write_png(&self.dir.join("live.png"), img)?;
        }
        let json = {
            let mut run = lock(&self.run);
            run.live += u64::from(live.is_some());
            run.updated = now();
            serde_json::to_string(&*run)?
        };
        crate::write_whole(
            &self.dir.join("run.js"),
            format!("show({json});\n").as_bytes(),
        )?;
        Ok(())
    }
}

struct Watcher<'a> {
    shared: &'a Shared,
    bryce: PathBuf,
}

impl Watch for Watcher<'_> {
    fn reference(&self, img: &Image) {
        // If this fails, so will writing the rest, which is reported.
        picture::write_png(&self.bryce, img).ok();
        *lock(&self.shared.live) = Some(Image::new(img.width, img.height));
    }
    fn drawn(&self, img: &Image) {
        *lock(&self.shared.live) = Some(img.clone());
    }
}

/// Runs the bench. `ready` is told where the page is as soon as there's something to see.
pub fn run(paths: &Paths, options: &Options, ready: impl FnOnce(&Path)) -> Result<(Run, PathBuf)> {
    let library = Library::open(&paths.bench.join("references"), &paths.cd())?;
    let accepted = Baseline::load(&paths.bench.join("baseline.json"))?;
    let assets = Assets::load(paths)?;
    let mut notes = Vec::new();
    let mut cases = match &assets {
        Some(_) => cases::find(paths, &library, &options.suites)?,
        None => {
            notes.push(
                "The CD isn't extracted, so there's nothing to compare: run `make extract`.".into(),
            );
            Vec::new()
        }
    };
    cases.retain(|c| options.wants(&c.id));
    ensure!(
        options.only.is_empty() || !cases.is_empty(),
        "nothing matches {}",
        options.only.join(", ")
    );
    let mode = if options.quick { "quick" } else { "full" };
    let started = now();
    let (id, dir) = new_folder(&paths.runs(), started)?;
    let rows = cases.iter().enumerate().map(|(i, c)| Row {
        id: c.id.clone(),
        suite: c.suite,
        name: c.name.clone(),
        group: c.group.clone(),
        state: State::Waiting,
        files: format!("{}-{i:03}", c.suite.name()),
        scores: None,
        accepted: accepted.get(mode, &c.id),
        worse: false,
        seconds: 0.0,
        skipped: 0,
        flag: library.flag(&c.id).map(str::to_owned),
        error: None,
    });
    let references = reference_rows(&library);
    let missing = references.iter().filter(|r| r.state == "missing").count();
    if options.suites.contains(&Suite::Scenes) && missing > 0 {
        notes.push(format!(
            "{missing} CD scene(s) have no reference render yet, so they weren't compared."
        ));
    }
    let shared = Shared {
        run: Mutex::new(Run {
            id,
            metric: metric::VERSION,
            mode: mode.into(),
            whole: options.only.is_empty(),
            commit: commit(&paths.root),
            started,
            updated: started,
            finished: None,
            tests: options.code.then(Tests::default),
            cases: rows.collect(),
            summaries: Vec::new(),
            live: 0,
            notes,
            references,
            earlier: earlier(&paths.runs(), mode),
        }),
        live: Mutex::new(None),
        dir: dir.clone(),
    };
    crate::write_whole(&dir.join("index.html"), PAGE.as_bytes())?;
    shared.write()?;
    ready(&dir.join("index.html"));

    let over = AtomicBool::new(false);
    let result = std::thread::scope(|s| {
        s.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                std::thread::sleep(TICK);
                // A full disk or the like comes up again at the end, where it's reported.
                shared.write().ok();
            }
        });
        // Set even if the work panics, or the scope would wait for the writer forever.
        struct Finish<'a>(&'a AtomicBool);
        impl Drop for Finish<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let _finish = Finish(&over);
        work(paths, options, &library, assets.as_ref(), &cases, &shared)
    });
    result?;
    lock(&shared.run).finished = Some(now());
    shared.write()?;
    std::fs::remove_file(dir.join("live.png")).ok();
    let run = lock(&shared.run).clone();
    crate::write_whole(&dir.join("run.json"), &serde_json::to_vec(&run)?)?;
    Ok((run, dir))
}

fn work(
    paths: &Paths,
    options: &Options,
    library: &Library,
    assets: Option<&Assets>,
    cases: &[Case],
    shared: &Shared,
) -> Result<()> {
    if options.code {
        println!("code tests: building…");
        let t = code::run(&paths.root, |t| lock(&shared.run).tests = Some(t.clone()))?;
        println!("code tests: {} passed, {} failed", t.passed, t.failed.len());
        for f in &t.failed {
            println!("  FAILED {}", f.name);
        }
    }
    let Some(assets) = assets else {
        return Ok(());
    };
    cases::each(cases, library, assets, options.quick, |i, prepared| {
        let files = {
            let mut run = lock(&shared.run);
            run.cases[i].state = State::Running;
            run.cases[i].files.clone()
        };
        let file = |what: &str| shared.dir.join(format!("{files}-{what}.png"));
        let start = Instant::now();
        let watcher = Watcher {
            shared,
            bryce: file("bryce"),
        };
        let mut seconds = 0.0;
        let result = prepared.and_then(|p| {
            seconds = p.seconds;
            let pair = p.draw(&watcher);
            let scores = metric::compare(&pair.ours, &pair.theirs, pair.mask.as_deref())?;
            picture::write_png(&file("ours"), &pair.ours)?;
            picture::write_png(&file("diff"), &metric::difference(&pair.ours, &pair.theirs))?;
            Ok((scores, pair.skipped))
        });
        let mut run = lock(&shared.run);
        let row = &mut run.cases[i];
        row.seconds = seconds + start.elapsed().as_secs_f64();
        match result {
            Ok((scores, skipped)) => {
                row.state = State::Done;
                row.worse = baseline::worse(scores.score, row.accepted);
                row.scores = Some(scores);
                row.skipped = skipped;
                println!(
                    "{:5.1}  {}{}",
                    scores.score,
                    row.id,
                    if row.worse { "  WORSE" } else { "" }
                );
            }
            Err(e) => {
                row.state = State::Error;
                row.error = Some(format!("{e:#}"));
                println!("ERROR  {}: {e:#}", row.id);
            }
        }
        run.summaries = summarize(&run.cases);
    });
    Ok(())
}

/// Each suite's figures so far.
pub fn summarize(rows: &[Row]) -> Vec<Summary> {
    Suite::ALL
        .into_iter()
        .filter_map(|suite| {
            let of: Vec<Scores> = rows
                .iter()
                .filter(|r| r.suite == suite && r.flag.is_none())
                .filter_map(|r| r.scores)
                .collect();
            let mut scores: Vec<f64> = of.iter().map(|s| s.score).collect();
            scores.sort_by(f64::total_cmp);
            let n = scores.len();
            (n > 0).then(|| Summary {
                suite,
                cases: n,
                mean: scores.iter().sum::<f64>() / n as f64,
                median: (scores[(n - 1) / 2] + scores[n / 2]) / 2.0,
                lowest: scores[0],
                pixel: of.iter().map(|s| s.pixel).sum::<f64>() / n as f64,
            })
        })
        .collect()
}

fn reference_rows(library: &Library) -> Vec<ReferenceRow> {
    library
        .status()
        .into_iter()
        .map(|(id, status)| {
            let r = library.get(&id);
            ReferenceRow {
                state: match status {
                    Status::Good => "good".into(),
                    Status::Missing => "missing".into(),
                    Status::Broken(why) => why,
                },
                origin: r.map(|r| r.origin.clone()).unwrap_or_default(),
                size: r.map_or(String::new(), |r| format!("{} × {}", r.width, r.height)),
                added: r.map_or(0, |r| r.added),
                flag: library.flag(&id).map(str::to_owned),
                id,
            }
        })
        .collect()
}

/// Makes the run's folder; two runs in one second get different ones.
fn new_folder(runs: &Path, started: u64) -> Result<(String, PathBuf)> {
    std::fs::create_dir_all(runs).with_context(|| format!("making {}", runs.display()))?;
    for n in 1.. {
        let mut id = time_name(started);
        if n > 1 {
            id = format!("{id}-{n}");
        }
        let dir = runs.join(&id);
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok((id, dir)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).with_context(|| format!("making {}", dir.display())),
        }
    }
    unreachable!("ran out of numbers")
}

/// The commit being tested, with a + if there are changes on top.
fn commit(root: &Path) -> String {
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let Some(id) = git(&["rev-parse", "--short", "HEAD"]) else {
        return "unknown".into();
    };
    let changed = git(&["status", "--porcelain"]).is_some_and(|s| !s.is_empty());
    if changed { format!("{id}+") } else { id }
}

/// The ids of the runs kept, oldest first.
pub fn list(runs: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(runs)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("index.html").exists())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

/// A finished run's results.
pub fn load(runs: &Path, id: &str) -> Result<Run> {
    let path = runs.join(id).join("run.json");
    let data = std::fs::read(&path)
        .with_context(|| format!("{id} isn't a finished run ({})", path.display()))?;
    serde_json::from_slice(&data).with_context(|| format!("in {}", path.display()))
}

/// Earlier whole runs whose figures can be compared with this mode's, newest first.
fn earlier(runs: &Path, mode: &str) -> Vec<Earlier> {
    list(runs)
        .iter()
        .rev()
        .filter_map(|id| load(runs, id).ok())
        .filter(|r| r.whole && r.mode == mode && r.metric == metric::VERSION)
        .filter(|r| !r.summaries.is_empty())
        .take(EARLIER)
        .map(|r| Earlier {
            id: r.id,
            started: r.started,
            commit: r.commit,
            summaries: r.summaries,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(suite: Suite, score: f64) -> Row {
        Row {
            id: format!("{score}"),
            suite,
            name: String::new(),
            group: String::new(),
            state: State::Done,
            files: String::new(),
            scores: Some(Scores {
                score,
                colour: score,
                structure: score,
                area: score,
                delta_e: 0.0,
                pixel: 99.0,
            }),
            accepted: None,
            worse: false,
            seconds: 0.0,
            skipped: 0,
            flag: None,
            error: None,
        }
    }

    /// Paths in an empty folder: no CD, no references.
    fn nowhere(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!("vybe-bench-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        Paths {
            data: root.join("data"),
            bench: root.join("bench"),
            root,
        }
    }

    fn options(only: &[&str]) -> Options {
        Options {
            suites: Suite::ALL.to_vec(),
            code: false,
            quick: true,
            only: only.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn summaries_leave_flagged_and_unfinished_cases_out() {
        let mut rows = vec![
            row(Suite::Scenes, 90.0),
            row(Suite::Scenes, 70.0),
            row(Suite::Scenes, 80.0),
            row(Suite::Scenes, 5.0),
            row(Suite::Textures, 50.0),
        ];
        rows[3].flag = Some("bad reference".into());
        let mut waiting = row(Suite::Materials, 0.0);
        waiting.scores = None;
        rows.push(waiting);
        let s = summarize(&rows);
        assert_eq!(s.len(), 2);
        assert_eq!(
            (s[0].cases, s[0].mean, s[0].median, s[0].lowest),
            (3, 80.0, 80.0, 70.0)
        );
        assert_eq!((s[1].suite, s[1].cases), (Suite::Textures, 1));
        assert!(summarize(&[]).is_empty());
    }

    #[test]
    fn a_run_fails_if_anything_broke_or_got_worse() {
        let paths = nowhere("verdict");
        let (mut run, _) = super::run(&paths, &options(&[]), |_| {}).unwrap();
        assert!(run.passed());
        run.cases = vec![row(Suite::Scenes, 90.0)];
        assert!(run.passed());
        run.cases[0].worse = true;
        assert!(!run.passed());
        run.cases[0].worse = false;
        run.cases[0].state = State::Error;
        assert!(!run.passed());
        run.cases.clear();
        run.tests = Some(Tests {
            failed: vec![Default::default()],
            ..Default::default()
        });
        assert!(!run.passed());
        std::fs::remove_dir_all(paths.root).unwrap();
    }

    #[test]
    fn without_the_cd_a_run_still_leaves_a_report_that_says_so() {
        let paths = nowhere("empty");
        let mut page = None;
        let (run, dir) = super::run(&paths, &options(&[]), |p| {
            page = Some(p.to_path_buf());
            assert!(p.exists() && p.with_file_name("run.js").exists());
        })
        .unwrap();
        assert_eq!(page.unwrap(), dir.join("index.html"));
        assert!(run.finished.is_some() && run.notes[0].contains("make extract"));
        let js = std::fs::read_to_string(dir.join("run.js")).unwrap();
        assert!(js.starts_with("show({") && js.ends_with("});\n"));
        assert_eq!(list(&paths.runs()), [run.id.as_str()]);
        assert_eq!(load(&paths.runs(), &run.id).unwrap().id, run.id);
        assert!(load(&paths.runs(), "nothing").is_err());
        // One straight after gets its own folder.
        let (second, _) = super::run(&paths, &options(&[]), |_| {}).unwrap();
        assert_ne!(second.id, run.id);
        assert!(super::run(&paths, &options(&["no such scene"]), |_| {}).is_err());
        std::fs::remove_dir_all(paths.root).unwrap();
    }

    #[test]
    fn cases_are_chosen_by_part_of_their_name() {
        assert!(options(&[]).wants("Folder__Storm"));
        assert!(options(&["storm", "x"]).wants("Folder__Storm"));
        assert!(!options(&["vlx"]).wants("Folder__Storm"));
    }
}
