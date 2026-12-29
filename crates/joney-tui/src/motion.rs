//! Things that move, moved by springs.
//!
//! The drawing code asks for a value by name and says where it should end up.
//! The spring behind that name is pulled there a little every frame, so changing
//! where it is going half way needs no special case: it just turns round, with
//! the speed it had. With motion off every answer is the finished one.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

struct Spring {
    at: f32,
    speed: f32,
    goal: f32,
    /// Higher arrives sooner.
    pull: f32,
    asked: bool,
}

pub struct Motion {
    pub on: Cell<bool>,
    springs: RefCell<HashMap<String, Spring>>,
}

impl Default for Motion {
    fn default() -> Self {
        Motion { on: Cell::new(false), springs: RefCell::default() }
    }
}

pub const QUICK: f32 = 26.0;
pub const SOFT: f32 = 13.0;

impl Motion {
    /// The value called `name`, on its way to `goal`. The first time it is asked
    /// for, it starts from `start`.
    pub fn spring(&self, name: &str, start: f32, goal: f32, pull: f32) -> f32 {
        if !self.on.get() {
            return goal;
        }
        let mut springs = self.springs.borrow_mut();
        if let Some(s) = springs.get_mut(name) {
            (s.goal, s.pull, s.asked) = (goal, pull, true);
            return s.at;
        }
        springs.insert(name.to_owned(), Spring { at: start, speed: 0.0, goal, pull, asked: true });
        start
    }

    /// The same, for something that is already where it belongs when first seen.
    pub fn follow(&self, name: &str, goal: f32, pull: f32) -> f32 {
        self.spring(name, goal, goal, pull)
    }

    /// Give a value a knock: it jumps to one and falls back to nothing.
    pub fn knock(&self, name: &str, pull: f32) {
        if self.on.get() {
            let spring = Spring { at: 1.0, speed: 0.0, goal: 0.0, pull, asked: true };
            self.springs.borrow_mut().insert(name.to_owned(), spring);
        }
    }

    /// How much of a knock is left.
    pub fn knocked(&self, name: &str) -> f32 {
        if self.springs.borrow().contains_key(name) { self.follow(name, 0.0, SOFT) } else { 0.0 }
    }

    /// Move everything on by `dt` seconds, and forget what was not asked for since
    /// the last time.
    pub fn step(&self, dt: f32) {
        let mut springs = self.springs.borrow_mut();
        springs.retain(|_, s| std::mem::take(&mut s.asked));
        // short steps, so a slow frame cannot throw a spring past its goal
        let steps = (dt / 0.008).ceil().clamp(1.0, 12.0);
        let h = (dt / steps).min(0.008);
        for s in springs.values_mut() {
            for _ in 0..steps as usize {
                // critically damped: it arrives, and does not wobble
                let push = (s.goal - s.at) * s.pull * s.pull - 2.0 * s.pull * s.speed;
                s.speed += push * h;
                s.at += s.speed * h;
            }
            if (s.goal - s.at).abs() < 0.004 && s.speed.abs() < 0.05 {
                (s.at, s.speed) = (s.goal, 0.0);
            }
        }
    }

    pub fn moving(&self) -> bool {
        self.on.get() && self.springs.borrow().values().any(|s| s.at != s.goal)
    }
}

/// The wallpaper's clock. It runs whenever somebody is looking.
pub struct Clock {
    /// The moment the scene is at. It goes round once an hour.
    pub time: f32,
    /// How long it has been running, which never jumps.
    pub run: f32,
    /// How long ago a message landed, and how long the theme has been on.
    landed: f32,
    worn: f32,
}

/// An hour, after which a scene starts again.
const ROUND: f32 = 3600.0;
/// Seconds a scene takes to come up out of its paper, and to go out and come back on the hour.
const ENTER: f32 = 1.1;
const TURN: f32 = 1.5;
/// Seconds a message that lands stirs whatever is in the scene.
const STIR: f32 = 2.6;

impl Default for Clock {
    fn default() -> Self {
        // not from nought, where several scenes have everything lined up
        Clock { time: 50.0, run: 0.0, landed: STIR, worn: ENTER }
    }
}

/// Quick at first and slow to arrive.
fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(4)
}

impl Clock {
    /// A scene comes up out of its paper.
    pub fn enter(&mut self) {
        self.worn = 0.0;
    }

    /// A message landed: everything goes a few times as fast for a moment, and settles.
    pub fn stir(&mut self) {
        self.landed = 0.0;
    }

    pub fn step(&mut self, dt: f32) {
        let stir = 1.0 - ease(self.landed / STIR);
        let dt = dt.min(0.1);
        self.time = (self.time + dt * (1.0 + stir * 2.5)) % ROUND;
        self.run += dt;
        self.landed += dt;
        self.worn += dt;
    }

    /// How much of the scene there is to see.
    pub fn shown(&self) -> f32 {
        let turn = (self.time / TURN).min((ROUND - self.time) / TURN).clamp(0.0, 1.0);
        ease(self.worn / ENTER) * turn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_motion_off_everything_has_arrived() {
        let m = Motion::default();
        assert_eq!(m.spring("a", 0.0, 1.0, QUICK), 1.0);
        assert!(!m.moving());
    }

    #[test]
    fn a_spring_arrives_and_never_goes_past() {
        let m = Motion::default();
        m.on.set(true);
        let mut last = m.spring("a", 0.0, 1.0, QUICK);
        for _ in 0..90 {
            m.step(1.0 / 60.0);
            let now = m.spring("a", 0.0, 1.0, QUICK);
            assert!(now >= last - 1e-4 && now <= 1.001, "{last} {now}");
            last = now;
        }
        assert_eq!(last, 1.0);
        assert!(!m.moving());
    }

    #[test]
    fn a_long_pause_does_not_throw_a_spring() {
        let m = Motion::default();
        m.on.set(true);
        m.spring("a", 0.0, 1.0, QUICK);
        m.step(5.0);
        let at = m.spring("a", 0.0, 1.0, QUICK);
        assert!((0.0..=1.001).contains(&at), "{at}");
    }

    #[test]
    fn a_message_stirs_the_wallpaper_and_it_settles_again() {
        let ten = |c: &mut Clock| {
            let from = c.time;
            (0..10).for_each(|_| c.step(1.0 / 60.0));
            c.time - from
        };
        let mut c = Clock::default();
        let calm = ten(&mut c);
        c.stir();
        assert!(ten(&mut c) > calm * 2.0);
        (0..200).for_each(|_| c.step(1.0 / 60.0));
        assert!((ten(&mut c) - calm).abs() < 0.001);
    }

    #[test]
    fn the_hour_turns_out_of_sight() {
        let mut c = Clock { time: ROUND - 0.05, ..Clock::default() };
        assert!(c.shown() < 0.05);
        c.step(0.1);
        assert!(c.time < 0.1 && c.shown() < 0.05);
    }

    #[test]
    fn a_theme_comes_up_out_of_its_paper() {
        let mut c = Clock::default();
        c.enter();
        assert_eq!(c.shown(), 0.0);
        (0..80).for_each(|_| c.step(1.0 / 60.0));
        assert_eq!(c.shown(), 1.0);
    }
}
