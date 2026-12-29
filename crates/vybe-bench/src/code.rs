//! Runs `cargo test` and follows its output, test by test.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// The accuracy tests `cargo test` runs on its own; the bench measures the same and more, so it
/// leaves them out.
const LEAVE_OUT: [&str; 2] = ["--skip", "bryce_accuracy_"];
/// How many finished tests to keep for the live view.
const RECENT: usize = 8;
/// How much of the build's output to keep if nothing compiled, in lines.
const BUILD_TAIL: usize = 60;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Failure {
    pub name: String,
    pub output: String,
}

/// How far the code tests are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tests {
    /// Zero until they've been counted, which means building them.
    pub total: usize,
    pub passed: usize,
    pub ignored: usize,
    pub failed: Vec<Failure>,
    /// The last few to finish, newest last.
    pub recent: Vec<String>,
    pub finished: bool,
}

impl Tests {
    pub fn done(&self) -> usize {
        self.passed + self.ignored + self.failed.len()
    }
}

/// Reads libtest's output a line at a time.
#[derive(Default)]
struct Reader {
    /// The failed test whose output is being printed.
    printing: Option<usize>,
}

impl Reader {
    fn line(&mut self, line: &str, t: &mut Tests) {
        if let Some(name) = line
            .strip_prefix("---- ")
            .and_then(|l| l.strip_suffix(" stdout ----"))
        {
            // The newest of that name: other crates may have one too.
            self.printing = t.failed.iter().rposition(|f| f.name == name);
            return;
        }
        // The list of names after the output.
        if line == "failures:" || line.starts_with("test result:") {
            self.printing = None;
            return;
        }
        if let Some(i) = self.printing {
            let out = &mut t.failed[i].output;
            out.push_str(line);
            out.push('\n');
            return;
        }
        let Some((name, result)) = line
            .strip_prefix("test ")
            .and_then(|l| l.rsplit_once(" ... "))
        else {
            return;
        };
        let name = name.trim_end_matches(" - should panic");
        match result.split([',', ' ']).next().unwrap_or("") {
            "ok" => t.passed += 1,
            "ignored" => t.ignored += 1,
            "FAILED" => t.failed.push(Failure {
                name: name.to_owned(),
                output: String::new(),
            }),
            _ => return,
        }
        t.recent.push(name.to_owned());
        if t.recent.len() > RECENT {
            t.recent.remove(0);
        }
    }
}

fn cargo(root: &Path) -> Command {
    let mut c = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    c.current_dir(root)
        .args(["test", "--workspace", "--no-fail-fast"]);
    // `cargo run` sets these for us; passed on, they'd make the tests' crates rebuild.
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("CARGO_PKG_") || k == "CARGO_MANIFEST_DIR" {
            c.env_remove(k);
        }
    }
    c
}

/// Runs every test in the workspace, telling `news` whenever the count moves.
pub fn run(root: &Path, mut news: impl FnMut(&Tests)) -> Result<Tests> {
    let mut t = Tests::default();
    news(&t);
    let list = cargo(root)
        .args(["--", "--list"])
        .args(LEAVE_OUT)
        .stdin(Stdio::null())
        .output()
        .context("can't run cargo")?;
    if !list.status.success() {
        t.failed.push(Failure {
            name: "building the tests".into(),
            output: tail(&String::from_utf8_lossy(&list.stderr)),
        });
        t.finished = true;
        news(&t);
        return Ok(t);
    }
    t.total = count(&String::from_utf8_lossy(&list.stdout));
    news(&t);

    let mut child = cargo(root)
        .arg("--")
        .args(LEAVE_OUT)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("can't run cargo")?;
    // Read beside the output, or a full pipe would stop cargo.
    let mut errors = child.stderr.take().context("no output from cargo")?;
    let errors = std::thread::spawn(move || {
        let mut all = Vec::new();
        errors.read_to_end(&mut all).ok();
        String::from_utf8_lossy(&all).into_owned()
    });
    let mut reader = Reader::default();
    let mut output = BufReader::new(child.stdout.take().context("no output from cargo")?);
    let mut line = Vec::new();
    while output.read_until(b'\n', &mut line)? > 0 {
        let before = t.done();
        reader.line(String::from_utf8_lossy(&line).trim_end(), &mut t);
        line.clear();
        if t.done() != before {
            news(&t);
        }
    }
    let status = child.wait()?;
    let errors = errors.join().unwrap_or_default();
    // Something other than a test went wrong: a crash, or running out of memory.
    if !status.success() && t.failed.is_empty() {
        t.failed.push(Failure {
            name: format!("cargo test ({status})"),
            output: tail(&errors),
        });
    }
    t.finished = true;
    news(&t);
    Ok(t)
}

/// How many tests `--list` names.
fn count(list: &str) -> usize {
    list.lines().filter(|l| l.ends_with(": test")).count()
}

fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(BUILD_TAIL)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Tests {
        let (mut r, mut t) = (Reader::default(), Tests::default());
        for l in text.lines() {
            r.line(l, &mut t);
        }
        t
    }

    #[test]
    fn follows_the_output_of_cargo_test() {
        let t = read(
            "\nrunning 5 tests\n\
             test a::works ... ok\n\
             test a::slow has been running for over 60 seconds\n\
             test a::breaks ... FAILED\n\
             test a::later ... ignored, needs a GPU\n\
             test a::panics - should panic ... ok\n\
             test src/lib.rs - doc (line 5) ... ok\n\
             \nfailures:\n\n\
             ---- a::breaks stdout ----\n\
             thread 'a::breaks' panicked at x.rs:1:\n\
             test looks like ... ok\n\
             \nfailures:\n    a::breaks\n\
             \ntest result: FAILED. 3 passed; 1 failed\n\
             \nrunning 1 test\ntest b::works ... ok\n",
        );
        assert_eq!(
            (t.passed, t.ignored, t.failed.len(), t.done()),
            (4, 1, 1, 6)
        );
        assert_eq!(t.failed[0].name, "a::breaks");
        assert!(t.failed[0].output.contains("panicked at x.rs:1"));
        assert!(
            t.failed[0].output.contains("looks like"),
            "output isn't a result"
        );
        assert_eq!(t.recent.last().unwrap(), "b::works");
    }

    #[test]
    fn only_the_latest_are_kept_as_recent() {
        let many: String = (0..20).map(|i| format!("test t{i} ... ok\n")).collect();
        let t = read(&many);
        assert_eq!(t.passed, 20);
        assert_eq!(t.recent.len(), RECENT);
        assert_eq!(t.recent[RECENT - 1], "t19");
    }

    #[test]
    fn counts_listed_tests_and_keeps_the_end_of_long_output() {
        assert_eq!(
            count("a::b: test\nc: test\nd: benchmark\n\n2 tests, 1 benchmark\n"),
            2
        );
        let long: String = (0..100).map(|i| format!("{i}\n")).collect();
        assert!(tail(&long).starts_with("40\n") && tail(&long).ends_with("99"));
        assert_eq!(tail(""), "");
    }
}
