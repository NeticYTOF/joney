//! Sixty frames a second, evenly. This is janem's.

/// when the next frame is due
///
/// waiting on the terminal for a key is only good to about sixteen milliseconds on windows,
/// which is a whole frame, so while something moves the wait is made of short sleeps instead
pub struct Pace {
    started: std::time::Instant,
    due: std::time::Instant,
    /// what a frame has been costing, in milliseconds
    cost: f32,
    /// a terminal that cannot keep up is given every other frame, evenly
    half: bool,
}

impl Pace {
    pub const FRAME: std::time::Duration = std::time::Duration::from_micros(16_667);
    /// anything the motion clock asks for sooner than this is something moving
    pub const SLOW: std::time::Duration = std::time::Duration::from_millis(40);

    pub fn new() -> Self {
        // the first frame is due at once
        let now = std::time::Instant::now();
        Self { started: now, due: now, cost: 0.0, half: false }
    }

    /// whether the last frame is so recent that another would hardly be seen
    pub fn early(&self) -> bool {
        std::time::Instant::now() < self.due
    }

    pub fn start(&mut self) {
        self.started = std::time::Instant::now();
        let frame = if self.half { Self::FRAME * 2 } else { Self::FRAME };
        // counted from when the last was due, so a sleep that runs over is made up for, and
        // from now when that has already gone by
        self.due = (self.due + frame).max(self.started + frame / 2).min(self.started + frame);
    }

    pub fn finish(&mut self) {
        let took = self.started.elapsed().as_secs_f32() * 1000.0;
        self.cost += (took - self.cost) * 0.05;
        self.half = self.cost > if self.half { 9.0 } else { 14.0 };
    }

    /// wait for a key or for the next frame, whichever is first. true is a key
    pub fn key_or_frame(&self) -> std::io::Result<bool> {
        loop {
            if crossterm::event::poll(std::time::Duration::ZERO)? {
                return Ok(true);
            }
            let left = self.due.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            std::thread::sleep(left.min(std::time::Duration::from_millis(4)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_due_a_sixtieth_of_a_second_after_the_last() {
        let mut pace = Pace::new();
        pace.start();
        assert!(pace.early() && pace.due - pace.started <= Pace::FRAME);
        // one that is slow every time gets every other frame, and all of them again when it is not
        pace.cost = 15.0;
        pace.finish();
        assert!(pace.half);
        pace.cost = 5.0;
        pace.finish();
        assert!(!pace.half);
    }
}
