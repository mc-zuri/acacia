//! Notices a run that stopped getting anywhere. It only reports (the report says what the player
//! was doing and what failed); it never stops the work.

use std::collections::HashMap;

/// Ticks without progress before the first stall report; each later one waits twice as long.
pub const STALL_TICKS: u64 = 6000;
/// The same step failing this many times in a row is reported.
pub const STEP_REPEATS: u32 = 5;

#[derive(Debug, Default)]
pub struct Watchdog {
    /// The most of each item the player has had.
    high: HashMap<String, u32>,
    last_progress: u64,
    /// Ticks without progress before the next report.
    threshold: u64,
    /// Failures in a row per step.
    fails: HashMap<String, u32>,
    started: bool,
    /// Times progress was made, so a death can tell whether the run got anywhere since the last.
    pub marks: u64,
}

impl Watchdog {
    /// Something counts as progress (a milestone, a deliberate wait's end).
    pub fn progressed(&mut self, tick: u64) {
        self.marks += 1;
        self.last_progress = tick;
        self.threshold = STALL_TICKS;
    }

    /// Looks at the player's things: more of any item than ever is progress. Returns a stall report
    /// when there has been none for long.
    pub fn check(&mut self, tick: u64, owned: &[(String, u32)]) -> Option<(&'static str, String)> {
        if !self.started {
            self.started = true;
            self.progressed(tick);
        }
        let mut more = false;
        for (name, count) in owned {
            let high = self.high.entry(name.clone()).or_insert(0);
            if count > high {
                *high = *count;
                more = true;
            }
        }
        if more {
            self.progressed(tick);
            return None;
        }
        let idle = tick.saturating_sub(self.last_progress);
        if idle >= self.threshold {
            self.threshold *= 2;
            return Some(("stall", format!("no progress in {idle} ticks")));
        }
        None
    }

    /// Ticks since the last progress.
    pub fn idle(&self, tick: u64) -> u64 {
        tick.saturating_sub(self.last_progress)
    }

    /// A step's outcome; returns a report when it keeps failing.
    pub fn step(&mut self, step: &str, ok: bool) -> Option<(&'static str, String)> {
        if ok {
            self.fails.remove(step);
            return None;
        }
        let n = self.fails.entry(step.to_owned()).or_insert(0);
        *n += 1;
        (*n == STEP_REPEATS || (*n > STEP_REPEATS && n.is_power_of_two())).then(|| ("step_repeat", format!("{step} failed {n} times in a row")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stall_is_reported_then_reported_again_twice_as_late() {
        let mut w = Watchdog::default();
        let bag = vec![("minecraft:dirt".to_owned(), 1)];
        assert!(w.check(0, &bag).is_none());
        assert!(w.check(STALL_TICKS - 1, &bag).is_none());
        assert!(w.check(STALL_TICKS, &bag).is_some());
        assert!(w.check(STALL_TICKS * 2 - 1, &bag).is_none());
        assert!(w.check(STALL_TICKS * 2, &bag).is_some());
        let more = vec![("minecraft:dirt".to_owned(), 2)];
        assert!(w.check(STALL_TICKS * 3, &more).is_none(), "more of an item is progress");
        assert!(w.check(STALL_TICKS * 4 - 1, &more).is_none());
    }

    #[test]
    fn a_step_failing_again_and_again_is_reported() {
        let mut w = Watchdog::default();
        for _ in 1..STEP_REPEATS {
            assert!(w.step("mine diamond", false).is_none());
        }
        assert!(w.step("mine diamond", false).is_some());
        assert!(w.step("mine diamond", true).is_none());
        assert!(w.step("mine diamond", false).is_none(), "a success starts the count again");
    }
}
