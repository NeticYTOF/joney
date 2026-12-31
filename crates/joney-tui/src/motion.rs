//! Motion: how a value gets from where it was to where it is.
//!
//! The draw pass is a function of the app, and it stays one. What moves asks this
//! module for a number between two states by name, and gets the finished number when
//! motion is off, which it is until the event loop turns it on: a dumped frame, a test
//! and a person who asked for stillness all see the end of every animation.
//!
//! Three rules keep it out of the way. Nothing here delays a key: the row under the
//! cursor lights on the frame the key lands, and what is animated is the place it left.
//! Every track starts from the value on screen, so a change of mind half way turns
//! round instead of jumping. And a track nobody asked about last frame is forgotten, so
//! a popup that opens again opens again.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// how long the loop may sleep while something is moving
const MOVING: Duration = Duration::from_millis(16);
/// how long it may sleep when nothing is
const RESTING: Duration = Duration::from_millis(80);

/// one value on its way somewhere
#[derive(Debug, Clone, Copy)]
struct Track {
    from: f32,
    to: f32,
    /// when it set off, in milliseconds of this clock
    start: f64,
    /// how long it takes
    ms: f32,
    /// the last frame anything asked for it
    frame: u64,
}

impl Track {
    fn at(&self, now: f64) -> f32 {
        if self.ms <= 0.0 {
            return self.to;
        }
        let t = ((now - self.start) as f32 / self.ms).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * ease(t)
    }

    fn done(&self, now: f64) -> bool {
        (now - self.start) as f32 >= self.ms
    }
}

/// a strong ease out: most of the distance is covered in the first third, so a thing
/// answers at once and then settles
fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(4)
}

/// the clock and every value that is moving
#[derive(Debug)]
pub struct Motion {
    on: Cell<bool>,
    origin: Instant,
    /// set by a harness that steps time by hand instead of living in it
    by_hand: Cell<bool>,
    now: Cell<f64>,
    step: Cell<f64>,
    frame: Cell<u64>,
    busy: Cell<bool>,
    tracks: RefCell<HashMap<String, Track>>,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            on: Cell::new(false),
            origin: Instant::now(),
            by_hand: Cell::new(false),
            now: Cell::new(0.0),
            step: Cell::new(0.0),
            frame: Cell::new(0),
            busy: Cell::new(false),
            tracks: RefCell::new(HashMap::new()),
        }
    }
}

impl Motion {
    /// turn motion on or off. off means every value is already where it is going
    pub fn set(&self, on: bool) {
        self.on.set(on);
        if !on {
            self.tracks.borrow_mut().clear();
        }
    }

    /// whether anything is allowed to move
    pub fn on(&self) -> bool {
        self.on.get()
    }

    /// step the clock by hand, which is how a harness looks at the middle of a movement
    pub fn advance(&self, ms: f64) {
        self.by_hand.set(true);
        self.on.set(true);
        self.step.set(ms);
        self.now.set(self.now.get() + ms);
    }

    /// how long the clock has run, in seconds, for scenery that never arrives anywhere.
    /// when still it is one chosen moment, so every dump of a screen is the same
    pub fn seconds(&self) -> f32 {
        if self.on.get() { (self.now.get() / 1000.0 % 3600.0) as f32 } else { 4.0 }
    }

    /// the start of a frame
    pub(crate) fn begin(&self) {
        self.frame.set(self.frame.get() + 1);
        self.busy.set(false);
        if !self.by_hand.get() {
            let now = self.origin.elapsed().as_secs_f64() * 1000.0;
            self.step.set(now - self.now.get());
            self.now.set(now);
        }
    }

    /// the end of a frame: what nobody asked about is forgotten
    pub(crate) fn finish(&self) {
        let frame = self.frame.get();
        self.tracks.borrow_mut().retain(|_, track| track.frame == frame);
    }

    /// how long the loop can wait for a key before the next frame is worth drawing
    pub fn wait(&self) -> Duration {
        if self.on.get() && self.busy.get() { MOVING } else { RESTING }
    }

    /// a value heading for `target`. the first time it is asked about it is already there
    pub fn to(&self, key: &str, target: f32, ms: f32) -> f32 {
        self.follow(key, target, target, ms)
    }

    /// nought to one from the first frame this is asked about
    pub fn enter(&self, key: &str, ms: f32) -> f32 {
        self.follow(key, 0.0, 1.0, ms)
    }

    /// a value heading for `target` that sets off from `first` when nobody has asked before
    pub fn from(&self, key: &str, first: f32, target: f32, ms: f32) -> f32 {
        self.follow(key, first, target, ms)
    }

    /// how much of a row is still to come when a list opens: the rows come one after the
    /// other, and the last of them is no later than the ninth
    pub fn unfold(&self, key: &str, row: usize) -> f32 {
        let open = self.enter(key, 260.0);
        1.0 - (open * 1.6 - row.min(8) as f32 * 0.075).clamp(0.0, 1.0)
    }

    fn follow(&self, key: &str, first: f32, target: f32, ms: f32) -> f32 {
        if !self.on.get() {
            return target;
        }
        let now = self.now.get();
        let mut tracks = self.tracks.borrow_mut();
        let track = tracks.entry(key.to_owned()).or_insert(Track {
            from: first,
            to: target,
            start: if first == target { f64::MIN } else { now },
            ms,
            frame: 0,
        });
        if track.to != target {
            *track = Track { from: track.at(now), to: target, start: now, ms, frame: 0 };
        }
        track.frame = self.frame.get();
        if !track.done(now) {
            self.busy.set(true);
        }
        track.at(now)
    }

    /// start something that happens once, like a message landing
    pub fn fire(&self, key: &str, ms: f32) {
        if self.on.get() {
            self.tracks.borrow_mut().insert(
                key.to_owned(),
                Track {
                    from: 0.0,
                    to: 1.0,
                    start: self.now.get(),
                    ms,
                    frame: self.frame.get(),
                },
            );
        }
    }

    /// how far along a fired thing is; one when it never happened or is over
    pub fn fired(&self, key: &str) -> f32 {
        let now = self.now.get();
        let mut tracks = self.tracks.borrow_mut();
        let Some(track) = tracks.get_mut(key) else {
            return 1.0;
        };
        track.frame = self.frame.get();
        if !track.done(now) {
            self.busy.set(true);
        }
        track.at(now)
    }

    /// close the gap to a target by a share of what is left, for a thing that is pushed
    /// again before it has arrived, like a list being walked with a held key
    pub fn chase(&self, from: f32, target: f32, settle_ms: f32) -> f32 {
        let gap = target - from;
        if !self.on.get() || gap.abs() < 0.5 {
            return target;
        }
        self.busy.set(true);
        let share = 1.0 - (-(self.step.get() as f32) / settle_ms).exp();
        from + gap * share
    }

    /// where in a loop of `ms` this moment falls, nought to one, or `None` when still
    ///
    /// a loop does not keep the frame rate up: it is a background thing, and the resting
    /// tick is enough for a dot that breathes
    pub fn cycle(&self, ms: f64) -> Option<f32> {
        self.on.get().then(|| ((self.now.get() % ms) / ms) as f32)
    }

    /// a slow breath between nought and one, resting at one
    pub fn breath(&self, ms: f64, lag: f32) -> f32 {
        match self.cycle(ms) {
            Some(at) => ((at - lag) * std::f32::consts::TAU).sin() * 0.5 + 0.5,
            None => 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(motion: &Motion, ms: f64, draw: impl FnOnce(&Motion)) {
        motion.advance(ms);
        motion.begin();
        draw(motion);
        motion.finish();
    }

    #[test]
    fn a_still_clock_gives_the_finished_value() {
        let motion = Motion::default();
        motion.begin();
        assert_eq!(motion.enter("box", 200.0), 1.0);
        assert_eq!(motion.to("row", 0.3, 200.0), 0.3);
        assert_eq!(motion.chase(0.0, 40.0, 50.0), 40.0);
        assert_eq!(motion.wait(), RESTING);
    }

    #[test]
    fn a_change_of_mind_turns_round_from_where_it_is() {
        let motion = Motion::default();
        frame(&motion, 0.0, |m| assert_eq!(m.to("row", 0.0, 100.0), 0.0));
        frame(&motion, 10.0, |m| assert_eq!(m.to("row", 1.0, 100.0), 0.0));
        let mut half = 0.0;
        frame(&motion, 20.0, |m| half = m.to("row", 1.0, 100.0));
        assert!(half > 0.2 && half < 1.0, "{half}");
        // sent back before it arrived, it leaves from where it was
        frame(&motion, 0.0, |m| assert_eq!(m.to("row", 0.0, 100.0), half));
        frame(&motion, 200.0, |m| assert_eq!(m.to("row", 0.0, 100.0), 0.0));
    }

    #[test]
    fn a_thing_that_went_away_enters_again() {
        let motion = Motion::default();
        frame(&motion, 0.0, |m| assert_eq!(m.enter("box", 100.0), 0.0));
        frame(&motion, 500.0, |m| assert_eq!(m.enter("box", 100.0), 1.0));
        frame(&motion, 16.0, |_| {});
        frame(&motion, 16.0, |m| assert_eq!(m.enter("box", 100.0), 0.0));
    }

    #[test]
    fn the_loop_only_hurries_while_something_moves() {
        let motion = Motion::default();
        frame(&motion, 0.0, |m| {
            m.enter("box", 100.0);
        });
        assert_eq!(motion.wait(), MOVING);
        frame(&motion, 200.0, |m| {
            m.enter("box", 100.0);
        });
        assert_eq!(motion.wait(), RESTING);
    }

    #[test]
    fn a_chase_arrives() {
        let motion = Motion::default();
        let mut at = 0.0;
        for _ in 0..40 {
            frame(&motion, 16.0, |m| at = m.chase(at, 30.0, 45.0));
        }
        assert_eq!(at, 30.0);
    }
}
