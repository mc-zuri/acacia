//! How the vanilla client follows an entity the server moves (its predicted-movement service, interpolating): every
//! move and motion goes into a history stamped with the client's clock, and each tick the entity is lerped towards the
//! point of that history a window behind the tick's clock, then stepped a third of the way there. Positions only
//! (which the replay needs for a boat the player stepped off).
//!
//! The clock: a recorder that steps the client in lockstep reads 50 ms a tick, and the packets handled before a
//! tick are stamped 25 ms earlier.

use acacia_physics::Vec3;

const NS_PER_MS: i64 = 1_000_000;
pub(super) const TICK_NS: i64 = 50_000_000;
pub(super) const PACKET_OFFSET_NS: i64 = 25_000_000;

#[derive(Clone, Copy, Debug)]
struct Item {
    time: i64,
    seq: u64,
    motion: bool,
    went_backwards: bool,
    pos: Vec3,
    full: bool,
    valid_start: bool,
    total_motion: Option<Vec3>,
}

impl Item {
    fn after(&self, than: &Item) -> bool {
        self.time > than.time || (self.time == than.time && self.seq > than.seq)
    }

    fn before(&self, than: &Item) -> bool {
        self.time < than.time || (self.time == than.time && self.seq < than.seq)
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Interval {
    start: i64,
    end: i64,
    current: i64,
    step: i64,
}

impl Interval {
    fn take(&mut self, value: i64) {
        if self.end == value {
            return;
        }
        self.start = self.end;
        self.end = value;
        self.step = 0;
    }
}

fn to_ms(ns: i64) -> i64 {
    ns / NS_PER_MS
}

/// An entity the client follows.
#[derive(Clone, Debug)]
pub(super) struct Follower {
    items: Vec<Item>,
    seq: u64,
    last_start: Option<Item>,
    last_end: Option<Item>,
    last_move: Option<Item>,
    last_motion: Option<Item>,
    completed_seq: u64,
    last_move_time: i64,
    last_motion_time: i64,
    pair_gap: i64,
    intervals: [Interval; 3],
    /// Where the interpolator heads and the steps left.
    target: Vec3,
    steps: u32,
    /// Where the client has the entity.
    pub(super) pos: Vec3,
    /// The client simulated it itself last tick: this tick its own position goes into the history first.
    resumed: Option<bool>,
}

impl Follower {
    /// An entity the client simulated until now, at `pos` (on the ground or not), its history cleared at `now`.
    pub(super) fn resumed(pos: Vec3, on_ground: bool, now: i64) -> Self {
        Self {
            items: Vec::new(),
            seq: 0,
            last_start: None,
            last_end: None,
            last_move: None,
            last_motion: None,
            completed_seq: 0,
            last_move_time: now,
            last_motion_time: now,
            pair_gap: 0,
            intervals: [Interval::default(); 3],
            target: pos,
            steps: 0,
            pos,
            resumed: Some(on_ground),
        }
    }

    fn head(&mut self, time: i64) -> (i64, u64, bool) {
        self.seq += 1;
        match self.items.last() {
            Some(back) => (time.max(back.time), self.seq, time < back.time),
            None => (time, self.seq, false),
        }
    }

    fn push(&mut self, item: Item) {
        self.items.push(item);
        if item.motion {
            self.last_motion = Some(item);
        } else {
            self.last_move = Some(item);
        }
        let n = self.items.len();
        if n < 2 {
            return;
        }
        let (last, prev) = (self.items[n - 1], self.items[n - 2]);
        if !last.went_backwards && !prev.went_backwards {
            if last.motion {
                let gap = to_ms(last.time - self.last_motion_time);
                self.intervals[2].take(gap);
                self.last_motion_time = last.time;
            } else {
                let gap = to_ms(last.time - self.last_move_time);
                self.intervals[1].take(gap);
                self.last_move_time = last.time;
            }
            self.pair_gap = to_ms(last.time - prev.time);
            self.intervals[0].take(self.pair_gap);
        }
    }

    /// A move of the entity to `pos`, stamped `time` (`full`: its force-completion bit).
    pub(super) fn add_move(&mut self, pos: Vec3, full: bool, time: i64) {
        let (time, seq, went_backwards) = self.head(time);
        self.push(Item { time, seq, motion: false, went_backwards, pos, full, valid_start: true, total_motion: None });
    }

    /// A motion of the entity (not on the ground), stamped `time`.
    pub(super) fn add_motion(&mut self, motion: Vec3, time: i64) {
        let (time, seq, went_backwards) = self.head(time);
        let mut total = motion;
        if let (Some(m), Some(prev)) = (self.last_move, self.last_motion)
            && prev.after(&m)
            && let Some(t) = prev.total_motion
        {
            total = [total[0] + t[0], total[1] + t[1], total[2] + t[2]];
        }
        let pos = self.last_move.map_or([0.0; 3], |m| m.pos);
        let valid_start = self.last_move.is_some();
        self.push(Item { time, seq, motion: true, went_backwards, pos, full: false, valid_start, total_motion: Some(total) });
    }

    /// One tick at `now`: the step toward the target the last tick set (before which the colliders were gathered),
    /// then the lerp the history decides.
    pub(super) fn tick(&mut self, now: i64) {
        // MovementInterpolatorSystem: z, then x, then y.
        if self.steps > 0 {
            if self.steps == 1 {
                self.pos = self.target;
            } else {
                let t = 1.0 / self.steps as f32;
                self.pos[2] += (self.target[2] - self.pos[2]) * t;
                self.pos[0] += (self.target[0] - self.pos[0]) * t;
                self.pos[1] += (self.target[1] - self.pos[1]) * t;
            }
            self.steps -= 1;
        }
        if let Some(on_ground) = self.resumed.take() {
            let pos = self.pos;
            self.add_move(pos, on_ground, now);
        }
        for interval in &mut self.intervals {
            interval.step += 1;
            if interval.step < 3 {
                interval.current = interval.start + (((interval.end - interval.start) as f32) * (interval.step as f32 / 3.0)) as i64;
            } else {
                interval.step = 3;
                interval.current = interval.end;
            }
        }
        if !self.interpolate(now) {
            return;
        }
        if self.last_start.is_some() {
            let seq = self.completed_seq;
            self.items.retain(|i| i.seq >= seq);
        }
    }

    /// The window (ms) the lerp plays the history behind the clock: two ticks, stretched by the lerped gap between moves
    /// over 50 ms, 1 to 8 times.
    fn window_ms(&self) -> i64 {
        let base = 100i64;
        let gap = self.intervals[1].current;
        let mut scale = 0.0f32;
        if gap != 0 {
            let scaled = gap as i32 as f32 / 50.0;
            scale = if scaled > 8.0 { 8.0 } else { scaled.max(1.0) };
        }
        base.max((base as f32 * scale) as i64)
    }

    /// `_tryInterpolate`; false where it reads past the history (undecided).
    fn interpolate(&mut self, now: i64) -> bool {
        let floor = self.last_start.map_or(i64::MIN, |s| s.time);
        let edge = floor.max(now - self.window_ms() * NS_PER_MS);
        let items = self.items.clone();
        let mut found = None;
        for item in &items {
            if !item.valid_start {
                continue;
            }
            if item.time > edge {
                break;
            }
            found = Some(*item);
        }
        if found.is_none() {
            if let Some(s) = self.last_start
                && s.time < edge
            {
                found = Some(s);
            }
            if found.is_none() && items.len() == 2 && items[0].valid_start {
                found = Some(items[0]);
            }
            if found.is_none() {
                return true;
            }
        }
        let Some(mut start) = found else { return true };
        let mut end = None;
        for item in &items {
            if !item.after(&start) {
                continue;
            }
            end = Some(*item);
            if item.time >= edge {
                break;
            }
        }
        if end.is_none()
            && let Some(last_end) = self.last_end
            && !items.is_empty()
        {
            let mut i = 0;
            while i < items.len() && items[i].before(&last_end) && !items[i].valid_start {
                i += 1;
            }
            if i < items.len() {
                start = items[i];
                if i + 1 < items.len() {
                    end = Some(items[i + 1]);
                }
            }
        }
        if end.is_none() && !items.is_empty() {
            let (mut i, mut left) = (0, items.len());
            while left != 0 && items[i].before(&start) {
                i += 1;
                left -= 1;
            }
            if left == 0 {
                return false;
            }
            if i + 1 < items.len() {
                end = Some(items[i + 1]);
            }
        }
        if end.is_none() && self.last_start.is_none() && self.last_end.is_none() && items.len() >= 2 && items[0].valid_start {
            start = items[0];
            end = Some(items[1]);
        }
        let Some(end) = end else { return true };
        let (t0, t1) = (start.time, end.time);
        let mut factor = 1.0f32;
        if !end.full {
            let span = to_ms(t1 - t0);
            let lo = to_ms(edge - t0);
            let ratio = if lo <= span { lo as f32 / span as f32 } else { 1.0 };
            factor = if t1 - t0 + 999_999 >= 1_999_999 || t1 - t0 + 999_999 < 0 { ratio } else { 1.0 };
        }
        let mut d = [end.pos[0] - start.pos[0], end.pos[1] - start.pos[1], end.pos[2] - start.pos[2]];
        if !end.full {
            d = d.map(|v| v * factor);
        }
        self.target = [start.pos[0] + d[0], start.pos[1] + d[1], start.pos[2] + d[2]];
        self.steps = 3;
        self.completed_seq = start.seq + u64::from((factor + 1.192_092_9e-7) >= 1.0);
        self.last_start = Some(start);
        self.last_end = Some(end);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Resumed after the client simulated it, the entity stays where the client had it until the server's moves
    /// reach it through the history, a window (two ticks) behind the clock, three steps to each lerp.
    #[test]
    fn a_resumed_entity_follows_the_servers_moves_a_window_behind() {
        let mut f = Follower::resumed([0.0, 64.0, 0.0], true, 0);
        f.tick(TICK_NS);
        assert_eq!(f.pos, [0.0, 64.0, 0.0]);
        for tick in 2..=12 {
            f.add_move([0.0, 64.0, tick as f32], false, tick * TICK_NS - PACKET_OFFSET_NS);
            f.tick(tick * TICK_NS);
        }
        assert!(f.pos[2] > 5.0 && f.pos[2] < 12.0, "trails the server: {:?}", f.pos);
        let before = f.pos[2];
        for tick in 13..=30 {
            f.tick(tick * TICK_NS);
        }
        assert!(f.pos[2] > before && f.pos[2] <= 12.0, "catches up: {:?}", f.pos);
    }
}
