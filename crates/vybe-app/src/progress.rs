//! The progress bar at the bottom of the window, for work that takes long enough to wait
//! for. Like other editors, quick actions show nothing. Slow ones run in the background, with
//! the app locked until they're done.

use std::time::{Duration, Instant};

use eframe::egui;

use crate::app::App;
use crate::task::{Status, Task};
use crate::ui::theme;

/// Work quicker than this never shows the bar.
const SHOW_AFTER: Duration = Duration::from_millis(250);
/// How long one sweep of the bar takes while the length of a job isn't known.
const SWEEP: Duration = Duration::from_millis(1200);

/// What a background job hands back: the change to make to the app.
pub type Apply = Box<dyn FnOnce(&mut App) + Send>;

struct Job {
    label: String,
    task: Task<Apply>,
}

#[derive(Default)]
pub struct Progress {
    job: Option<Job>,
    /// Since when something has been under way.
    since: Option<Instant>,
}

impl Progress {
    /// A slow action is running: nothing else may be done until it's finished.
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
}

/// Whether an input event may reach the app while a job runs: the pointer can move and
/// buttons can come back up, but nothing can be pressed, typed or scrolled.
pub fn allowed_while_busy(e: &egui::Event) -> bool {
    use egui::Event;
    match e {
        Event::PointerButton { pressed, .. } | Event::Key { pressed, .. } => !pressed,
        Event::Text(_)
        | Event::Paste(_)
        | Event::Cut
        | Event::Copy
        | Event::MouseWheel { .. }
        | Event::Zoom(_)
        | Event::Touch { .. } => false,
        _ => true,
    }
}

/// The texture stage's label and how far it is, from how many textures are done.
fn textures_work((done, total): (usize, usize)) -> (String, Option<f32>) {
    let label = format!("Preparing textures for the live view ({done} of {total})");
    (label, Some(done as f32 / total.max(1) as f32))
}

/// What the bar shows: its label and how full it is, 0..1. `None` hides it.
///
/// `work` is something under way: its name and how far it is, if known. `waited` is how long
/// there has been work to wait for.
fn bar(work: Option<(&str, Option<f32>)>, waited: Duration) -> Option<(String, f32)> {
    let (label, fraction) = work.filter(|_| waited >= SHOW_AFTER)?;
    let fraction = fraction.unwrap_or_else(|| (waited.as_secs_f32() / SWEEP.as_secs_f32()).fract());
    Some((label.to_owned(), fraction.clamp(0.0, 1.0)))
}

impl App {
    /// Runs `work` in the background; what it returns is applied when it's done.
    pub(crate) fn start_job(
        &mut self,
        ctx: &egui::Context,
        label: impl Into<String>,
        work: impl FnOnce() -> Apply + Send + 'static,
    ) {
        self.progress.job = Some(Job {
            label: label.into(),
            task: Task::run(ctx, work),
        });
    }

    /// Applies a finished job.
    pub(crate) fn job_frame(&mut self) {
        let Some(job) = &mut self.progress.job else {
            return;
        };
        let apply = match job.task.poll() {
            Status::Running => return,
            Status::Sent(apply) => Some(apply),
            Status::Ended => None,
        };
        let label = self
            .progress
            .job
            .take()
            .map(|j| j.label)
            .unwrap_or_default();
        match apply {
            Some(apply) => apply(self),
            None => self.file.error = Some(format!("{label} failed unexpectedly.")),
        }
    }

    /// Draws the bar (in the status strip).
    pub(crate) fn progress_bar(&mut self, ui: &mut egui::Ui) {
        let textures = self.library.textures.progress();
        let realtime = ui.input(|i| i.pointer.any_down());
        let work = if let Some(j) = &self.progress.job {
            Some((j.label.clone(), None))
        } else if let Some(r) = self.ui_state.render.as_ref().filter(|r| r.rendering()) {
            Some(match r.preparing() {
                true => ("Preparing the scene for rendering".to_owned(), None),
                false => ("Rendering".to_owned(), Some(r.progress())),
            })
        } else {
            // Painting re-bakes every frame: not something to wait for.
            textures.filter(|_| !realtime).map(textures_work)
        };
        if work.is_none() {
            self.progress.since = None;
            return;
        }
        let waited = self
            .progress
            .since
            .get_or_insert_with(Instant::now)
            .elapsed();
        // Keep looking until the bar is due, then keep it moving.
        ui.ctx().request_repaint();
        let work = work.as_ref().map(|(label, f)| (label.as_str(), *f));
        let Some((label, fraction)) = bar(work, waited) else {
            return;
        };
        ui.add(
            egui::ProgressBar::new(fraction)
                .desired_width(theme::PROGRESS_WIDTH)
                .desired_height(theme::PROGRESS_HEIGHT),
        );
        ui.label(label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn quick_work_shows_nothing() {
        assert_eq!(bar(None, MS(5000)), None);
        assert_eq!(bar(Some(("Opening", None)), MS(100)), None);
    }

    #[test]
    fn slow_work_fills_or_sweeps_when_its_length_is_unknown() {
        let (label, f) = bar(Some(("Opening", Some(0.25))), MS(5000)).unwrap();
        assert_eq!((label.as_str(), f), ("Opening", 0.25));
        let sweep = |t| bar(Some(("x", None)), MS(t)).unwrap().1;
        assert!((sweep(600) - 0.5).abs() < 1e-3 && (sweep(1800) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn the_texture_stage_says_how_many_are_done() {
        let (label, f) = textures_work((3, 12));
        assert_eq!(label, "Preparing textures for the live view (3 of 12)");
        assert_eq!(f, Some(0.25));
        assert_eq!(textures_work((0, 0)).1, Some(0.0));
    }

    fn key(key: egui::Key, pressed: bool, command: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers {
                command,
                ..Default::default()
            },
        }
    }

    #[test]
    fn nothing_can_be_pressed_while_a_job_runs() {
        assert!(!allowed_while_busy(&key(egui::Key::Z, true, true)));
        assert!(allowed_while_busy(&key(egui::Key::Z, false, true)));
        assert!(!allowed_while_busy(&egui::Event::Text("a".into())));
        assert!(allowed_while_busy(&egui::Event::PointerGone));
    }
}
