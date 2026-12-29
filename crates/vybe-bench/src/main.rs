use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use vybe_bench::baseline::Baseline;
use vybe_bench::cases::Suite;
use vybe_bench::library::{Library, Status};
use vybe_bench::run::{self, Options};
use vybe_bench::{Paths, metric, oracle, picture};

/// Tests vybe3d and measures its renders against Bryce's own (docs/testing.md).
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the code tests and the comparisons, watching live in the browser (the default).
    Run(RunArgs),
    /// Open a run's report: the latest, or the one named.
    Open { run: Option<String> },
    /// List the runs kept.
    Runs,
    /// Take a run's scores as the standard later runs are held to: the latest, or the one named.
    Accept { run: Option<String> },
    /// Delete all but the newest runs.
    Prune {
        #[arg(long, default_value_t = 10)]
        keep: usize,
    },
    /// Manage the reference renders.
    Refs {
        #[command(subcommand)]
        cmd: Refs,
    },
}

#[derive(clap::Args, Default)]
struct RunArgs {
    /// Only cases with one of these in their name. Leaves the code tests out.
    only: Vec<String>,
    /// Only these suites. Leaves the code tests out.
    #[arg(long, value_enum)]
    suite: Vec<Suite>,
    /// Only the code tests.
    #[arg(long, conflicts_with_all = ["only", "suite", "no_code"])]
    code: bool,
    /// Leave the code tests out.
    #[arg(long)]
    no_code: bool,
    /// Render scenes at half size without anti-aliasing: a rough check in seconds.
    #[arg(long)]
    quick: bool,
    /// Don't open the page in the browser.
    #[arg(long)]
    no_open: bool,
}

#[derive(Subcommand)]
enum Refs {
    /// Show every reference, and the CD scenes that have none.
    List,
    /// Add pictures the original rendered. Without --scene, each picture's name says which CD
    /// scene it's of (`Folder__Scene.bmp`).
    Add {
        #[arg(required = true)]
        pictures: Vec<PathBuf>,
        /// The scene file it's of; one that isn't on the CD is copied into the library.
        #[arg(long)]
        scene: Option<PathBuf>,
        /// How it was made.
        #[arg(long, default_value = "Bryce 3D under Wine")]
        origin: String,
        /// Replace the reference there is (the old picture moves to `old/`).
        #[arg(long)]
        replace: bool,
    },
    /// Take a reference out (its picture moves to `old/`).
    Remove { name: String },
    /// Mark a reference as not to be trusted: still shown, but left out of the averages.
    Flag { name: String, why: String },
    /// Trust it again.
    Unflag { name: String },
    /// Capture the Materials Lab's picture of every installed preset, with your own Bryce under
    /// Wine (re/bryce-wine/materials.sh). Takes about an hour; stopped, it carries on where it
    /// was.
    Materials {
        /// Capture them all again, not only the missing ones.
        #[arg(long)]
        again: bool,
    },
    /// Draw every texture preset with your own Bryce's texture evaluator (re/texture-oracle).
    Textures,
    /// Render CD scenes with your own Bryce under Wine (re/bryce-wine) and add them: the
    /// missing ones, or those named.
    Render {
        names: Vec<String>,
        #[arg(long, default_value_t = 640)]
        width: u32,
        /// Render those that already have a reference again, and replace it if it differs.
        #[arg(long)]
        again: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = Paths::of_repository();
    let result = match cli.cmd.unwrap_or(Cmd::Run(RunArgs::default())) {
        Cmd::Run(args) => start(&paths, args),
        Cmd::Open { run } => open_report(&paths, run).map(|()| true),
        Cmd::Runs => list_runs(&paths).map(|()| true),
        Cmd::Accept { run } => accept(&paths, run).map(|()| true),
        Cmd::Prune { keep } => prune(&paths, keep).map(|()| true),
        Cmd::Refs { cmd } => refs(&paths, cmd),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::from(2)
        }
    }
}

fn start(paths: &Paths, args: RunArgs) -> Result<bool> {
    let some = !args.only.is_empty() || !args.suite.is_empty();
    let options = Options {
        code: args.code || (!some && !args.no_code),
        suites: match (args.code, args.suite.is_empty()) {
            (true, _) => Vec::new(),
            (_, true) => Suite::ALL.to_vec(),
            _ => args.suite,
        },
        quick: args.quick,
        only: args.only,
    };
    let (run, dir) = run::run(paths, &options, |page| {
        println!("live view and report: {}", page.display());
        if !args.no_open {
            open(page);
        }
    })?;
    println!();
    for s in &run.summaries {
        println!(
            "{:<10} {:5.1} mean  {:5.1} median  {:5.1} lowest  ({} cases; {:.1} by the old pixel figure)",
            s.suite.name(),
            s.mean,
            s.median,
            s.lowest,
            s.cases,
            s.pixel
        );
    }
    for n in &run.notes {
        println!("note: {n}");
    }
    if run
        .cases
        .iter()
        .any(|c| c.accepted.is_none() && c.scores.is_some())
    {
        println!(
            "note: some scores have no baseline to be held to; `accept` makes these the standard"
        );
    }
    println!(
        "{}: {}",
        if run.passed() { "PASSED" } else { "FAILED" },
        dir.join("index.html").display()
    );
    Ok(run.passed())
}

/// Shows a file in the user's browser. The path was printed, so failing isn't worth stopping for.
fn open(page: &Path) {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let started = Command::new(program)
        .arg(page)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Err(e) = started {
        eprintln!("can't open the browser ({program}: {e}); open the page yourself");
    }
}

/// The run named, or the latest.
fn pick(paths: &Paths, run: Option<String>) -> Result<String> {
    let runs = run::list(&paths.runs());
    match run {
        Some(r) => {
            ensure!(runs.contains(&r), "no run called {r} (see `runs`)");
            Ok(r)
        }
        None => runs.last().cloned().context("no runs yet"),
    }
}

fn open_report(paths: &Paths, run: Option<String>) -> Result<()> {
    let page = paths.runs().join(pick(paths, run)?).join("index.html");
    println!("{}", page.display());
    open(&page);
    Ok(())
}

fn list_runs(paths: &Paths) -> Result<()> {
    for id in run::list(&paths.runs()) {
        let Ok(r) = run::load(&paths.runs(), &id) else {
            println!("{id}  unfinished");
            continue;
        };
        let figures: Vec<String> = r
            .summaries
            .iter()
            .map(|s| format!("{} {:.1}", s.suite.name(), s.mean))
            .collect();
        println!(
            "{id}  {:<6} {:<5} {:<9} {}{}",
            if r.passed() { "passed" } else { "FAILED" },
            r.mode,
            r.commit,
            figures.join("  "),
            if r.whole { "" } else { "  (a selection)" }
        );
    }
    Ok(())
}

fn accept(paths: &Paths, run: Option<String>) -> Result<()> {
    let r = run::load(&paths.runs(), &pick(paths, run)?)?;
    let path = paths.bench.join("baseline.json");
    let mut b = Baseline::load(&path)?;
    let scores = r
        .cases
        .iter()
        .filter_map(|c| Some((c.id.clone(), c.scores?.score)));
    let n = b.accept(&r.mode, r.metric, scores)?;
    ensure!(n > 0, "run {} has no scores", r.id);
    b.save(&path)?;
    println!("{n} {} scores from {} are the standard now", r.mode, r.id);
    Ok(())
}

fn prune(paths: &Paths, keep: usize) -> Result<()> {
    let runs = run::list(&paths.runs());
    for id in &runs[..runs.len().saturating_sub(keep)] {
        std::fs::remove_dir_all(paths.runs().join(id)).with_context(|| format!("deleting {id}"))?;
        println!("deleted {id}");
    }
    Ok(())
}

fn refs(paths: &Paths, cmd: Refs) -> Result<bool> {
    let mut lib = Library::open(&paths.bench.join("references"), &paths.cd())?;
    match cmd {
        Refs::List => return Ok(list_refs(&lib)),
        Refs::Add {
            pictures,
            scene,
            origin,
            replace,
        } => {
            ensure!(
                scene.is_none() || pictures.len() == 1,
                "--scene goes with one picture"
            );
            for p in &pictures {
                let scene = match &scene {
                    Some(s) => s.clone(),
                    None => lib.scene_named(p).with_context(|| {
                        format!(
                            "no CD scene is called {}: say which with --scene",
                            p.display()
                        )
                    })?,
                };
                println!("added {}", lib.add(p, &scene, &origin, replace)?);
            }
        }
        Refs::Remove { name } => {
            let id = one(&lib, &name)?;
            lib.remove(&id)?;
            println!("removed {id}");
        }
        Refs::Flag { name, why } => {
            // Preset thumbnails can be flagged too, by their whole id.
            let id = if name.starts_with("material/") || name.starts_with("texture/") {
                name
            } else {
                one(&lib, &name)?
            };
            lib.set_flag(&id, Some(&why))?;
            println!("flagged {id}");
        }
        Refs::Unflag { name } => {
            let id = one(&lib, &name).unwrap_or(name);
            lib.set_flag(&id, None)?;
            println!("trusting {id}");
        }
        Refs::Materials { again } => return capture_materials(paths, &lib, again),
        Refs::Textures => oracle::capture(paths, &lib)?,
        Refs::Render {
            names,
            width,
            again,
        } => return render_refs(paths, &mut lib, &names, width, again),
    }
    Ok(true)
}

/// Prints the library's state; true if nothing is broken.
fn list_refs(lib: &Library) -> bool {
    let all = lib.status();
    let mut counts = [0; 3];
    for (id, s) in &all {
        let (i, state) = match s {
            Status::Good => (0, "good".to_owned()),
            Status::Missing => (1, "MISSING".to_owned()),
            Status::Broken(why) => (2, format!("BROKEN: {why}")),
        };
        counts[i] += 1;
        let size = lib
            .get(id)
            .map_or(String::new(), |r| format!("{}×{}", r.width, r.height));
        println!("{size:>9}  {id}  {state}");
        if let Some(why) = lib.flag(id) {
            println!("{:>9}  flagged: {why}", "");
        }
    }
    let [good, missing, broken] = counts;
    println!("{good} good, {missing} missing, {broken} broken");
    broken == 0
}

/// The one reference `name` means: its id, or a part only it has.
fn one(lib: &Library, name: &str) -> Result<String> {
    if lib.get(name).is_some() {
        return Ok(name.to_owned());
    }
    let ids: Vec<&str> = lib.references().map(|(id, _)| id).collect();
    choose(&ids, name)
}

fn choose(ids: &[&str], name: &str) -> Result<String> {
    let has = |id: &&&str| id.to_lowercase().contains(&name.to_lowercase());
    let found: Vec<&&str> = ids.iter().filter(has).collect();
    match found[..] {
        [id] => Ok(id.to_string()),
        [] => bail!("no reference called {name}"),
        _ => bail!(
            "{name} could be any of {} references: be more exact",
            found.len()
        ),
    }
}

fn render_refs(
    paths: &Paths,
    lib: &mut Library,
    names: &[String],
    width: u32,
    again: bool,
) -> Result<bool> {
    let named = |id: &str| {
        let id = id.to_lowercase();
        names.is_empty() || names.iter().any(|n| id.contains(&n.to_lowercase()))
    };
    let scenes: Vec<(String, String)> = lib
        .cd_scenes()
        .into_iter()
        .filter(|(id, _)| named(id) && (again || lib.get(id).is_none()))
        .collect();
    if scenes.is_empty() {
        println!("nothing to render (--again renders scenes that have a reference)");
        return Ok(true);
    }
    // Bryce writes a BMP here; the library keeps its own copy.
    let work = paths.bench.join("work");
    std::fs::create_dir_all(&work)?;
    let mut failed = 0;
    for (i, (id, rel)) in scenes.iter().enumerate() {
        print!("[{}/{}] {id}… ", i + 1, scenes.len());
        std::io::stdout().flush()?;
        let (scene, bmp) = (paths.cd().join(rel), work.join("render.bmp"));
        let result = render_with_bryce(paths, &scene, &bmp, width).and_then(|()| {
            let Some(old) = lib.get(id) else {
                lib.add(&bmp, &scene, "Bryce 3D under Wine", false)?;
                return Ok("added".to_owned());
            };
            let (old, new) = (lib.picture(id, old), picture::read(&bmp)?);
            // Broken or another size: nothing to compare with.
            let score = old.and_then(|old| {
                Ok(if old == new {
                    None
                } else {
                    Some(metric::compare(&new, &old, None)?.score)
                })
            });
            if let Ok(None) = score {
                return Ok("the same as before".to_owned());
            }
            lib.add(&bmp, &scene, "Bryce 3D under Wine", true)?;
            Ok(match score {
                Ok(Some(s)) => format!("replaced: it scores {s:.1} against the old one"),
                _ => "replaced".to_owned(),
            })
        });
        match result {
            Ok(what) => println!("{what}"),
            Err(e) => {
                failed += 1;
                println!("FAILED: {e:#}");
            }
        }
        std::fs::remove_file(&bmp).ok();
    }
    println!("{} rendered, {failed} failed", scenes.len() - failed);
    Ok(failed == 0)
}

/// The preset libraries in the order Bryce's preset browser lists them.
const BROWSER_ORDER: [&str; 13] = [
    "Simple&Fast",
    "Planes&Terrains",
    "Rocks&Stones",
    "Waters&Liquids",
    "Clouds&Fogs",
    "Wild&Fun",
    "Complex fx",
    "Miscellaneous",
    "Glasses",
    "Metals",
    "Volume",
    "Tutorial",
    "User",
];

fn capture_materials(paths: &Paths, lib: &Library, again: bool) -> Result<bool> {
    let mut counts = Vec::new();
    let mut alone = Vec::new();
    for (row, name) in BROWSER_ORDER.iter().enumerate() {
        let file = paths.data.join(format!("prog/Presets/{name}.mat"));
        let data = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
        let presets = vybe_formats::material::read_library(&vybe_ccmf::CcmfFile::parse(data)?)
            .with_context(|| format!("in {name}"))?;
        counts.push((row, *name, presets.len()));
        alone.extend(
            presets
                .iter()
                .enumerate()
                .filter(|(_, m)| {
                    m.textures
                        .iter()
                        .any(|(_, t)| vybe_materials::TextureEval::new(t).history_bound())
                })
                .map(|(i, _)| (row, i)),
        );
    }
    // The script writes here and skips what's there, so it can be stopped and run again.
    let work = paths.bench.join("work/materials");
    if again && work.exists() {
        std::fs::remove_dir_all(&work)?;
    }
    // A few presets look different depending on what Bryce drew before them: each of those
    // gets a session to itself, first, so the rest of the run finds it done.
    let mut ran = true;
    for (row, i) in alone {
        if !capture_path(&work, row, i).is_file() {
            ran &= run_capture_script(paths, &work, &[format!("{row}@{i}")])?;
        }
    }
    // Bryce is only started if there's something to capture.
    if missing_captures(&work, &counts) > 0 {
        let specs: Vec<String> = counts
            .iter()
            .filter(|c| c.2 > 0)
            .map(|(row, _, n)| format!("{row}:{n}"))
            .collect();
        ran &= run_capture_script(paths, &work, &specs)?;
    }
    let (kept, wanted) = keep_captures(lib, &work, &counts)?;
    println!("{kept} of {wanted} presets have a reference");
    Ok(ran && kept == wanted)
}

/// Runs one Bryce session: `ROW:COUNT` captures a whole library, `ROW@N` one preset.
fn run_capture_script(paths: &Paths, work: &Path, specs: &[String]) -> Result<bool> {
    let script = paths.root.join("re/bryce-wine/materials.sh");
    let status = Command::new(&script)
        .arg(work)
        .args(specs)
        .stdin(Stdio::null())
        .status()
        .with_context(|| format!("running {}", script.display()))?;
    Ok(status.success())
}

/// The script's render of preset `i` of the library in the browser's `row`.
fn capture_path(work: &Path, row: usize, i: usize) -> PathBuf {
    work.join(format!("{row}_{i}-lab.png"))
}

fn missing_captures(work: &Path, counts: &[(usize, &str, usize)]) -> usize {
    counts
        .iter()
        .flat_map(|&(row, _, n)| (0..n).map(move |i| capture_path(work, row, i)))
        .filter(|p| !p.is_file())
        .count()
}

/// Copies the script's renders into the library. Returns how many there were and should be.
fn keep_captures(
    lib: &Library,
    work: &Path,
    counts: &[(usize, &str, usize)],
) -> Result<(usize, usize)> {
    let (mut kept, mut wanted) = (0, 0);
    for &(row, name, count) in counts {
        for i in 0..count {
            wanted += 1;
            let from = capture_path(work, row, i);
            if !from.is_file() {
                continue;
            }
            let img = picture::read(&from)?;
            ensure!(
                !picture::blank(&img),
                "{} is one flat colour, so the capture failed",
                from.display()
            );
            picture::write_png(&lib.material_path(name, i), &img)?;
            kept += 1;
        }
    }
    Ok((kept, wanted))
}

fn render_with_bryce(paths: &Paths, scene: &Path, bmp: &Path, width: u32) -> Result<()> {
    let script = paths.root.join("re/bryce-wine/render.sh");
    let out = Command::new(&script)
        .args([scene, bmp])
        .arg(width.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("running {}", script.display()))?;
    let log = String::from_utf8_lossy(&out.stderr);
    ensure!(
        out.status.success(),
        "{}",
        log.lines().last().unwrap_or("Bryce's script failed")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_is_sound() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        assert!(Cli::try_parse_from(["b", "run", "--code", "storm"]).is_err());
        assert!(Cli::try_parse_from(["b", "refs", "add"]).is_err());
        let c = Cli::try_parse_from(["b", "run", "--suite", "scenes", "--quick", "storm"]).unwrap();
        assert!(matches!(c.cmd, Some(Cmd::Run(a)) if a.quick && a.only == ["storm"]));
    }

    #[test]
    fn captures_go_into_the_library_by_preset() {
        let dir = std::env::temp_dir().join(format!("vybe-bench-captures-{}", std::process::id()));
        let lib = Library::open(&dir.join("references"), &dir).unwrap();
        let mut img = vybe_render::Image::new(2, 1);
        img.rgb.copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        picture::write_png(&dir.join("work/3_1-lab.png"), &img).unwrap();
        let counts = [(3, "Waters", 2)];
        assert_eq!(missing_captures(&dir.join("work"), &counts), 1);
        assert_eq!(
            keep_captures(&lib, &dir.join("work"), &counts).unwrap(),
            (1, 2)
        );
        assert!(picture::read(&lib.material_path("Waters", 1)).unwrap() == img);
        assert!(!lib.material_path("Waters", 0).exists());
        // A flat picture means Bryce drew nothing.
        picture::write_png(
            &dir.join("work/3_0-lab.png"),
            &vybe_render::Image::new(2, 1),
        )
        .unwrap();
        assert!(keep_captures(&lib, &dir.join("work"), &counts).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_part_of_a_name_must_mean_one_reference() {
        let ids = ["A__Storm", "A__Stormy", "B__Lake"];
        assert_eq!(choose(&ids, "lake").unwrap(), "B__Lake");
        assert!(choose(&ids, "storm").is_err());
        assert!(choose(&ids, "nothing").is_err());
    }
}
