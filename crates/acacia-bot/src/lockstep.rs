//! Lockstep ticks: the server runs a tick only when the bot asks, and the bot runs its next one only
//! once the server's is done, so both go as fast as the slower of the two allows (docs/survival.md).
//!
//! The protocol rides on `ScriptMessage` (id 177) on the channel [`CHANNEL`], one ASCII message of
//! words separated by spaces, which a BDS with the lockstep plugin answers:
//!
//! ```text
//! hello 1                      C->S  opt in, protocol version 1
//! hello 1 <tps> <gate>         S->C  the answer: the server's tick rate, whether it gates
//! start <k>                    C->S  the bot ran its tick k: run the server's
//! ended <k> <level> <auth>     S->C  the server's tick for k is done; every packet of it came before
//! gate <0|1>                   S->C  0: tick in real time and send no start; 1: gate again
//! ```
//!
//! A server without the plugin never answers the hello, and the bot stays on its own clock. A server
//! that stops answering (a missed `ended` for [`ENDED_TIMEOUT`]) has the bot tick in real time,
//! sending each tick's `start`, until an `ended` for its latest start comes back.

use std::time::Duration;

use acacia_client::proto::packets::ScriptMessage;
use tokio::time::Instant;

pub(crate) const CHANNEL: &str = "lockstep:v1";
const VERSION: u32 = 1;
/// How long the bot waits for the answer to its hello before it gives up on lockstep.
pub(crate) const HELLO_TIMEOUT: Duration = Duration::from_secs(3);
/// How long the bot waits for an `ended` before it ticks in real time.
pub(crate) const ENDED_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest a granted tick waits for terrain or background work: well inside the server's 5 s.
const HOLD_LIMIT: Duration = Duration::from_secs(3);

/// Background work in flight (path searches) that the game would have had time for between ticks.
#[derive(Debug, Clone, Default)]
pub(crate) struct Busy(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Busy {
    pub fn start(&self) -> Working {
        self.0.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Working(self.0.clone())
    }

    pub fn idle(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Acquire) == 0
    }
}

/// One piece of [`Busy`] work; done when dropped.
pub(crate) struct Working(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Drop for Working {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// One server message on the lockstep channel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Message {
    Hello { version: u32, tps: f32, gate: bool },
    Ended { tick: u64, level_tick: u64 },
    Gate(bool),
    Rate(f32),
}

impl Message {
    pub fn parse(value: &str) -> Option<Message> {
        let mut words = value.split(' ');
        let name = words.next()?;
        let mut number = || words.next().and_then(|w| w.parse::<f64>().ok());
        Some(match name {
            "hello" => Message::Hello { version: number()? as u32, tps: number().unwrap_or(20.0) as f32, gate: number().unwrap_or(1.0) != 0.0 },
            "ended" => Message::Ended { tick: number()? as u64, level_tick: number().unwrap_or(0.0) as u64 },
            "gate" => Message::Gate(number()? != 0.0),
            "rate" => Message::Rate(number()? as f32),
            _ => return None,
        })
    }
}

pub(crate) fn hello() -> ScriptMessage {
    message(format!("hello {VERSION}"))
}

pub(crate) fn start(tick: u64) -> ScriptMessage {
    message(format!("start {tick}"))
}

fn message(data: String) -> ScriptMessage {
    ScriptMessage { message_id: CHANNEL.to_owned(), data }
}

/// Where the bot is with the server's gate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LockstepState {
    /// Not asked for, or the server never answered: the bot's own clock.
    Off,
    /// Hello sent, waiting for the answer (own clock meanwhile).
    Hello,
    /// Gated: each tick waits for the server's `ended`.
    Running,
    /// Gated, but the server went quiet or turned the gate off: own clock until it is back.
    RealTime,
}

/// The bot's half of the lockstep gate.
pub(crate) struct Lockstep {
    state: LockstepState,
    wanted: bool,
    /// The last tick sent as `start` (0 before the first).
    sent: u64,
    /// The `ended` for [`Self::sent`] came: the next tick may run.
    granted: bool,
    /// When the hello or the last start went out.
    since: Instant,
    /// The server's level tick in its last `ended`.
    pub level_tick: u64,
    /// The server's tick rate while not gated.
    pub tps: f32,
    /// Ticks run gated, for the rate reports.
    pub gated_ticks: u64,
    /// The server turned its gate off: no starts until it turns it on.
    server_off: bool,
    /// When the last `ended` came, and the time from each `ended` to the bot's next `start`.
    ended_at: Option<Instant>,
    pub turnaround: Duration,
    /// The time from each `start` to its `ended`: the server's tick and both ways on the wire.
    pub round_trip: Duration,
}

impl Lockstep {
    pub fn new(wanted: bool) -> Self {
        Self { state: LockstepState::Off, wanted, sent: 0, granted: false, since: Instant::now(), level_tick: 0, tps: 20.0, gated_ticks: 0, server_off: false, ended_at: None, turnaround: Duration::ZERO, round_trip: Duration::ZERO }
    }

    pub fn state(&self) -> LockstepState {
        self.state
    }

    /// The hello to send now the player is in the world, once per connection.
    pub fn hello(&mut self, now: Instant) -> Option<ScriptMessage> {
        if !std::mem::take(&mut self.wanted) {
            return None;
        }
        self.state = LockstepState::Hello;
        self.since = now;
        Some(hello())
    }

    /// The gate holds the ticks: they run as `ended`s come, not on the bot's clock.
    pub fn gating(&self) -> bool {
        self.state == LockstepState::Running
    }

    /// Gated and the server's tick for the last start is done.
    pub fn granted(&self) -> bool {
        self.gating() && self.granted
    }

    /// A granted tick held back (for terrain) as long as it may be: well inside the server's timeout.
    pub fn held_too_long(&self, now: Instant) -> bool {
        self.ended_at.is_some_and(|ended| now >= ended + HOLD_LIMIT)
    }

    /// When a gated bot stops waiting for its `ended`.
    pub fn deadline(&self) -> Instant {
        self.since + ENDED_TIMEOUT
    }

    /// A message on the lockstep channel.
    pub fn on_message(&mut self, value: &str) {
        let Some(message) = Message::parse(value) else {
            tracing::debug!(value, "unknown lockstep message");
            return;
        };
        match message {
            Message::Hello { version, tps, gate } => {
                if version != VERSION || self.state != LockstepState::Hello {
                    tracing::warn!(version, "lockstep hello answered for another protocol version or out of turn");
                    return;
                }
                self.tps = tps;
                self.server_off = !gate;
                self.state = if gate { LockstepState::Running } else { LockstepState::RealTime };
                // The first tick needs no ended: nothing was started yet. It is granted now, as an ended
                // would grant it: a hold for terrain gives up on it in time too.
                self.granted = true;
                self.ended_at = Some(Instant::now());
                tracing::info!(tps, gate, "lockstep: the server answered");
            }
            Message::Ended { tick, level_tick } => {
                if tick != self.sent || self.sent == 0 {
                    return;
                }
                self.level_tick = level_tick;
                self.granted = true;
                let now = Instant::now();
                self.round_trip += now.saturating_duration_since(self.since);
                self.ended_at = Some(now);
                if self.state == LockstepState::RealTime {
                    tracing::info!(tick, "lockstep: the server is back, gated again");
                    self.state = LockstepState::Running;
                }
            }
            Message::Gate(on) => {
                if matches!(self.state, LockstepState::Running | LockstepState::RealTime) {
                    self.server_off = !on;
                    self.state = if on { LockstepState::Running } else { LockstepState::RealTime };
                    self.granted = true;
                }
            }
            Message::Rate(tps) => self.tps = tps,
        }
    }

    /// The bot ran a tick: the `start` asking the server for its own, if one is due.
    pub fn ticked(&mut self, now: Instant) -> Option<ScriptMessage> {
        match self.state {
            LockstepState::Off | LockstepState::Hello => None,
            LockstepState::RealTime if self.server_off => None,
            LockstepState::Running | LockstepState::RealTime => {
                if self.state == LockstepState::Running {
                    self.gated_ticks += 1;
                    if let Some(ended) = self.ended_at.take() {
                        self.turnaround += now.saturating_duration_since(ended);
                    }
                }
                self.sent += 1;
                self.granted = false;
                self.since = now;
                Some(start(self.sent))
            }
        }
    }

    /// Checks the waits: a hello never answered turns lockstep off, an `ended` that is late has the bot
    /// tick in real time. Returns whether the state changed.
    pub fn check(&mut self, now: Instant) -> bool {
        match self.state {
            LockstepState::Hello if now >= self.since + HELLO_TIMEOUT => {
                tracing::warn!("lockstep: no answer to the hello, ticking in real time");
                self.state = LockstepState::Off;
                true
            }
            LockstepState::Running if !self.granted && now >= self.deadline() => {
                tracing::warn!(tick = self.sent, "lockstep: no ended from the server, ticking in real time until it comes");
                self.state = LockstepState::RealTime;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_messages_parse() {
        assert_eq!(Message::parse("hello 1 20 1"), Some(Message::Hello { version: 1, tps: 20.0, gate: true }));
        assert_eq!(Message::parse("ended 7 1234 7"), Some(Message::Ended { tick: 7, level_tick: 1234 }));
        assert_eq!(Message::parse("gate 0"), Some(Message::Gate(false)));
        assert_eq!(Message::parse("rate 40"), Some(Message::Rate(40.0)));
        assert_eq!(Message::parse("queued 3"), None);
        assert_eq!(Message::parse("ended x"), None);
    }

    #[test]
    fn the_bot_sends_its_messages() {
        assert_eq!(hello().data, "hello 1");
        assert_eq!(start(12).data, "start 12");
        assert_eq!(start(12).message_id, CHANNEL);
    }

    #[test]
    fn one_tick_runs_per_ended() {
        let now = Instant::now();
        let mut gate = Lockstep::new(true);
        assert!(gate.hello(now).is_some());
        assert!(gate.hello(now).is_none(), "one hello per connection");
        assert!(!gate.gating());
        gate.on_message("hello 1 20 1");
        assert!(gate.granted(), "the first tick needs no ended");
        assert_eq!(gate.ticked(now).unwrap().data, "start 1");
        assert!(!gate.granted());
        gate.on_message("ended 0 10 0");
        assert!(!gate.granted(), "an ended for another start grants nothing");
        gate.on_message("ended 1 11 1");
        assert!(gate.granted());
        assert_eq!(gate.level_tick, 11);
        assert_eq!(gate.ticked(now).unwrap().data, "start 2");
        assert_eq!(gate.gated_ticks, 2);
    }

    #[test]
    fn an_unanswered_hello_turns_lockstep_off() {
        let now = Instant::now();
        let mut gate = Lockstep::new(true);
        gate.hello(now);
        assert!(!gate.check(now + Duration::from_secs(1)));
        assert!(gate.check(now + HELLO_TIMEOUT));
        assert_eq!(gate.state(), LockstepState::Off);
        assert!(gate.ticked(now).is_none(), "no start without the gate");
    }

    #[test]
    fn a_late_ended_ticks_in_real_time_until_it_comes() {
        let now = Instant::now();
        let mut gate = Lockstep::new(true);
        gate.hello(now);
        gate.on_message("hello 1 20 1");
        gate.ticked(now);
        assert!(gate.check(now + ENDED_TIMEOUT));
        assert_eq!(gate.state(), LockstepState::RealTime);
        assert!(!gate.gating());
        // Real-time ticks still ask for the server's.
        assert_eq!(gate.ticked(now).unwrap().data, "start 2");
        gate.on_message("ended 1 5 1");
        assert_eq!(gate.state(), LockstepState::RealTime, "only the latest start's ended brings the gate back");
        gate.on_message("ended 2 6 2");
        assert_eq!(gate.state(), LockstepState::Running);
        assert!(gate.granted());
    }

    #[test]
    fn the_server_turns_the_gate_off_and_on() {
        let now = Instant::now();
        let mut gate = Lockstep::new(true);
        gate.hello(now);
        gate.on_message("hello 1 20 0");
        assert_eq!(gate.state(), LockstepState::RealTime);
        gate.on_message("gate 1");
        assert!(gate.granted());
        gate.on_message("gate 0");
        assert!(!gate.gating());
        assert!(gate.ticked(now).is_none(), "no start while the server's gate is off");
    }

    #[test]
    fn a_bot_that_does_not_want_it_sends_nothing() {
        let mut gate = Lockstep::new(false);
        assert!(gate.hello(Instant::now()).is_none());
        assert_eq!(gate.state(), LockstepState::Off);
    }
}
