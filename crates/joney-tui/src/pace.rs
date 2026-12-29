//! Sixty frames a second, evenly.
//!
//! The runtime's own timer rounds up to the system's tick, which on Windows turns
//! sixty frames into thirty. So a thread that does nothing else sleeps until the
//! next frame is due, a little at a time, and says so.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use tokio::sync::mpsc as wake;

const FRAME: Duration = Duration::from_micros(16_667);
/// Past this many milliseconds a frame a terminal cannot keep up, and gets every other
/// one, evenly. Under the second it is given them all again.
const SLOW: f32 = 14.0;
const FAST: f32 = 9.0;

pub struct Pace {
    started: Instant,
    due: Instant,
    /// What a frame has been costing, in milliseconds.
    cost: f32,
    half: bool,
    asked: Option<Instant>,
    ask: mpsc::Sender<Instant>,
    rung: wake::UnboundedReceiver<Instant>,
}

impl Pace {
    pub fn new() -> Self {
        let (ask, asks) = mpsc::channel::<Instant>();
        let (ring, rung) = wake::unbounded_channel();
        // it ends when the pace is dropped
        std::thread::spawn(move || {
            for due in asks {
                while let Some(left) = due.checked_duration_since(Instant::now()).filter(|l| !l.is_zero()) {
                    std::thread::sleep(left.min(Duration::from_millis(4)));
                }
                if ring.send(due).is_err() {
                    return;
                }
            }
        });
        let now = Instant::now();
        Pace { started: now, due: now, cost: 0.0, half: false, asked: None, ask, rung }
    }

    pub fn start(&mut self) {
        self.started = Instant::now();
        let frame = if self.half { FRAME * 2 } else { FRAME };
        // counted from when the last was due, so a sleep that runs over is made up for, and
        // from now when that has already gone by
        self.due = (self.due + frame).max(self.started + frame / 2).min(self.started + frame);
    }

    pub fn finish(&mut self) {
        let took = self.started.elapsed().as_secs_f32() * 1000.0;
        self.cost += (took - self.cost) * 0.05;
        self.half = self.cost > if self.half { FAST } else { SLOW };
    }

    /// Whether the last frame is so recent that another would hardly be seen.
    pub fn early(&self) -> bool {
        Instant::now() < self.due
    }

    /// Wait for the next frame. It can be dropped and asked for again.
    pub async fn due(&mut self) {
        let due = self.due;
        if self.asked != Some(due) {
            self.asked = Some(due);
            let _ = self.ask.send(due);
        }
        while let Some(rung) = self.rung.recv().await {
            if rung >= due {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frames_come_sixty_times_a_second() {
        let mut pace = Pace::new();
        let from = Instant::now();
        for _ in 0..30 {
            pace.start();
            pace.finish();
            pace.due().await;
        }
        let each = from.elapsed().as_secs_f32() * 1000.0 / 30.0;
        // a busy machine can be late, but it is never early
        assert!((15.5..24.0).contains(&each), "{each} ms");
    }
}
