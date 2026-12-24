//! Background work for the UI. A [`Task`] runs a closure on its own thread; the closure sends
//! results (one, or a stream of progress messages) through a [`Sink`], and every send wakes the
//! UI. The UI picks messages up with [`Task::poll`] once per frame, never blocking. Dropping the
//! task tells the worker nobody is listening any more: its next [`Sink::send`] returns `false`,
//! so long jobs can stop early; [`Sink::alive`] asks the same without sending.

use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Weak};

use eframe::egui;

/// What [`Task::poll`] found.
#[derive(Debug, PartialEq)]
pub enum Status<T> {
    /// Nothing new yet; the worker is still going.
    Running,
    /// A message from the worker.
    Sent(T),
    /// The worker has finished (or panicked) and every message has been taken.
    Ended,
}

pub struct Task<T> {
    rx: Receiver<T>,
    ended: bool,
    /// Held only by the task, so the worker can see when it is dropped.
    _listening: Arc<()>,
}

/// The worker's end of a [`Task`].
pub struct Sink<T> {
    tx: Sender<T>,
    ctx: egui::Context,
    listening: Weak<()>,
}

impl<T> Sink<T> {
    /// Hands `value` to the UI and wakes it. Returns `false` once the task has been dropped:
    /// the result is unwanted, so the worker can stop.
    pub fn send(&self, value: T) -> bool {
        let ok = self.tx.send(value).is_ok();
        if ok {
            self.ctx.request_repaint();
        }
        ok
    }

    /// False once the task has been dropped, for long jobs to check between steps.
    pub fn alive(&self) -> bool {
        self.listening.strong_count() > 0
    }
}

impl<T: Send + 'static> Task<T> {
    /// Runs `work` on a new thread; it reports through the sink it's given.
    pub fn spawn(ctx: &egui::Context, work: impl FnOnce(Sink<T>) + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let listening = Arc::new(());
        let sink = Sink {
            tx,
            ctx: ctx.clone(),
            listening: Arc::downgrade(&listening),
        };
        std::thread::spawn(move || work(sink));
        Self {
            rx,
            ended: false,
            _listening: listening,
        }
    }

    /// Runs `work` on a new thread and delivers its return value.
    pub fn run(ctx: &egui::Context, work: impl FnOnce() -> T + Send + 'static) -> Self {
        Self::spawn(ctx, move |sink| {
            sink.send(work());
        })
    }
}

impl<T> Task<T> {
    /// The next message, if one has arrived.
    pub fn poll(&mut self) -> Status<T> {
        if self.ended {
            return Status::Ended;
        }
        match self.rx.try_recv() {
            Ok(v) => Status::Sent(v),
            Err(TryRecvError::Empty) => Status::Running,
            Err(TryRecvError::Disconnected) => {
                self.ended = true;
                Status::Ended
            }
        }
    }

    /// Every message that has arrived, and whether the worker has ended.
    pub fn drain(&mut self) -> (Vec<T>, bool) {
        let mut out = Vec::new();
        loop {
            match self.poll() {
                Status::Sent(v) => out.push(v),
                Status::Running => return (out, false),
                Status::Ended => return (out, true),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    /// Polls until the task reports something other than `Running` (or gives up).
    fn wait<T>(t: &mut Task<T>) -> Status<T> {
        let start = Instant::now();
        loop {
            match t.poll() {
                Status::Running if start.elapsed() < Duration::from_secs(10) => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                s => return s,
            }
        }
    }

    #[test]
    fn delivers_a_single_result_then_ends() {
        let ctx = egui::Context::default();
        let mut t = Task::run(&ctx, || 6 * 7);
        assert_eq!(wait(&mut t), Status::Sent(42));
        assert_eq!(wait(&mut t), Status::Ended);
        assert_eq!(t.poll(), Status::Ended, "stays ended");
    }

    #[test]
    fn streams_messages_in_order() {
        let ctx = egui::Context::default();
        let mut t = Task::spawn(&ctx, |sink| {
            for i in 0..5 {
                sink.send(i);
            }
        });
        let mut got = Vec::new();
        let start = Instant::now();
        loop {
            let (batch, ended) = t.drain();
            got.extend(batch);
            if ended || start.elapsed() > Duration::from_secs(10) {
                break;
            }
        }
        assert_eq!(got, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn a_panicking_worker_ends_without_a_result() {
        let ctx = egui::Context::default();
        let mut t: Task<u8> = Task::run(&ctx, || panic!("worker failed (expected in this test)"));
        assert_eq!(wait(&mut t), Status::Ended);
    }

    #[test]
    fn dropping_the_task_tells_the_worker_to_stop() {
        let ctx = egui::Context::default();
        let (go_tx, go_rx) = channel::<()>();
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = stopped.clone();
        let t = Task::spawn(&ctx, move |sink| {
            go_rx.recv().unwrap(); // Wait until the task has been dropped.
            if !sink.send(1) {
                flag.store(true, Ordering::SeqCst);
            }
        });
        drop(t);
        go_tx.send(()).unwrap();
        let start = Instant::now();
        while !stopped.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            stopped.load(Ordering::SeqCst),
            "send reported nobody listening"
        );
    }

    #[test]
    fn the_worker_can_ask_whether_anyone_is_listening() {
        let ctx = egui::Context::default();
        let (go_tx, go_rx) = channel::<()>();
        let (seen_tx, seen_rx) = channel::<(bool, bool)>();
        let t = Task::<()>::spawn(&ctx, move |sink| {
            let before = sink.alive();
            go_rx.recv().unwrap();
            seen_tx.send((before, sink.alive())).unwrap();
        });
        std::thread::sleep(Duration::from_millis(20));
        drop(t);
        go_tx.send(()).unwrap();
        let (before, after) = seen_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(before && !after);
    }
}
