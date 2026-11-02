use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use acacia_client::proto::types::InputData;
use acacia_client::proto::RawPacket;
use acacia_client::{Client, ClientBuilder, ConnectError, DisconnectReason, Event, MemoryBlobStore, PacketFilter, PacketTraceSummary};
use crate::cadence::Ticker;
use crate::events::{BotEvent, EventSource, Events};
use crate::governor::Governor;
use crate::human::Human;
use crate::interact::closing::PendingClose;
use crate::lag::LagLine;
use crate::lockstep::Lockstep;
use crate::items::RequestIds;
use crate::movement::{Controls, Idle, Movement};
use crate::prediction_sync::PredictionSync;
use crate::reflex::Reflexes;
use crate::riding::Ride;
use crate::sleep::Bed;
use crate::subchunks::SubChunkRequester;
use crate::spawn::SpawnSequence;
use crate::state::{GameState, PlayerState};
use crate::survival::Survival;
use crate::trace::{self, Recorder};
use crate::world::WorldTracker;
use crate::BotConfig;

mod dimension;
mod tick;

/// A vanilla tick of game time ([`Bot::now`]).
const GAME_TICK: Duration = Duration::from_millis(50);

/// Columns around the player a gated tick waits for.
const TERRAIN_RADIUS: i32 = 4;
/// How often a tick held for terrain looks again.
const TERRAIN_POLL: Duration = Duration::from_millis(2);

/// One unit of work done by [`Bot::step`].
pub(crate) enum Step {
    Packet(RawPacket),
    Tick,
    /// Nothing for an action to react to (an event was queued).
    Idle,
    Disconnected(DisconnectReason),
}

/// A connected client plus the game state tracked from its packets.
pub struct Bot {
    pub(crate) client: Client,
    pub(crate) state: GameState,
    pub(crate) subscribe: PacketFilter,
    pub(crate) world: Option<WorldTracker>,
    pub(crate) movement: Option<Movement>,
    /// Bots without physics: standing-still input and the loading-screen sequence.
    pub(crate) idle: Option<(Idle, SpawnSequence)>,
    /// Bots without physics: vanilla's sub-chunk requests (physics bots request through `world`).
    subchunks: Option<SubChunkRequester>,
    sync: PredictionSync,
    ticker: Ticker,
    pub(crate) auto_respawn: bool,
    /// Ticks until the scheduled respawn (respawn.rs).
    pub(crate) respawn_in: Option<u32>,
    recorder: Option<Recorder>,
    events: EventSource,
    pub(crate) human: Human,
    pub(crate) survival: Survival,
    /// Events not yet returned by [`Bot::next`] (queued while stepping or while an action waited).
    pub(crate) pending: VecDeque<BotEvent>,
    /// Flags for the next `PlayerAuthInput` (item use, gliding, dismount sneak).
    pub(crate) queued_flags: Vec<InputData>,
    pub(crate) ride: Ride,
    pub(crate) bed: Bed,
    pub(crate) request_ids: RequestIds,
    pub(crate) reflexes: Reflexes,
    pub(crate) mining: Option<crate::interact::Mining>,
    /// A dimension change in progress.
    travel: Option<dimension::Travel>,
    /// Physics bots: the simulation has started once, and the spawn packets went out with it.
    spawned: bool,
    strict: bool,
    /// A client container close still settling (interact/closing.rs).
    pub(crate) closing: Option<PendingClose>,
    closed: Option<DisconnectReason>,
    pub(crate) governor: Governor,
    pub(crate) act_timing: crate::act_timing::ActTiming,
    pub(crate) in_flight: crate::interact::pipeline::Pipeline<crate::interact::pipeline::StackUndo>,
    lag: Option<LagLine>,
    pub(crate) cancel: crate::cancel::CancelState,
    lockstep: Lockstep,
    /// Client ticks run since the connection.
    ticks: u64,
    /// Game time ([`Bot::now`]): 50 ms a tick while gated, never behind the wall clock otherwise.
    game: tokio::time::Instant,
    /// Background work a gated tick waits for (path searches).
    pub(crate) busy: crate::lockstep::Busy,
}

impl Bot {
    /// Connects and spawns. Tracked packets are added to `builder`'s subscription automatically.
    pub async fn connect(builder: ClientBuilder, mut config: BotConfig) -> Result<Bot, ConnectError> {
        config.trackers.block_entities = config.trackers.block_entities.resolve(config.physics);
        let events = EventSource::new(config.events, config.chat_patterns);
        let mut tracked: PacketFilter = config.trackers.packet_ids().into_iter().chain(events.packet_ids()).collect();
        tracked = PredictionSync::PACKETS.iter().chain(crate::sleep::PACKETS).chain(dimension::PACKETS).fold(tracked, |f, &id| f.with(id));
        tracked = WorldTracker::PACKETS.iter().fold(tracked, |f, &id| f.with(id));
        let mode = if config.physics { Movement::PACKETS } else { SubChunkRequester::PACKETS };
        tracked = mode.iter().fold(tracked, |f, &id| f.with(id));
        if config.lockstep {
            tracked = tracked.with(<acacia_client::proto::packets::ScriptMessage as acacia_client::proto::Packet>::ID);
        }
        if config.physics && config.record.is_some() {
            tracked = trace::ANALYSIS_PACKETS.iter().fold(tracked, |f, &id| f.with(id));
        }
        let server = builder.server().to_owned();
        // Physics reads terrain from blobs; a trace must hold every blob it uses, so it gets a fresh store.
        let mut builder = builder.keep_blob_payloads(config.physics).mouse_input(config.mouse_input);
        if config.physics && config.record.is_some() {
            builder = builder.blob_store(Arc::new(MemoryBlobStore::with_payloads()));
        }
        // The bot sends SetLocalPlayerAsInitialized itself, when it leaves the loading screen (spawn.rs).
        let client = builder.filter(tracked.union(&config.subscribe)).initialize_on_spawn(false).strict(config.strict).connect().await?;
        let state = GameState::new(config.trackers, client.runtime_entity_id());
        let recorder = config.record.as_deref().filter(|_| config.physics).and_then(|path| {
            Recorder::create(path).inspect_err(|e| tracing::warn!(error = %e, "cannot record trace")).ok()
        });
        let mut world = WorldTracker::new(server, config.shared_worlds);
        if let Some(store) = client.blob_store() {
            world.set_blob_store(store.clone());
        }
        let (world, movement, idle) = if config.physics {
            let mut movement = Movement::new();
            movement.mouse_input = config.mouse_input;
            movement.rotation_noise = Some(crate::movement::RotationNoise::new(crate::cadence::seed()));
            (world, Some(movement), None)
        } else {
            (world.nearby(), None, Some((Idle::default(), SpawnSequence::default())))
        };
        Ok(Bot {
            client,
            state,
            subscribe: config.subscribe,
            world: Some(world),
            movement,
            subchunks: idle.is_some().then(SubChunkRequester::default),
            idle,
            sync: PredictionSync::default(),
            ticker: Ticker::new(),
            auto_respawn: config.auto_respawn,
            respawn_in: None,
            recorder,
            events,
            human: Human::default(),
            survival: Survival::new(config.auto_eat),
            pending: VecDeque::new(),
            queued_flags: Vec::new(),
            ride: Ride::default(),
            bed: Bed::default(),
            request_ids: RequestIds::default(),
            reflexes: Reflexes::default(),
            mining: None,
            travel: None,
            spawned: false,
            strict: config.strict,
            closing: None,
            closed: None,
            governor: Governor::default(),
            act_timing: Default::default(),
            in_flight: Default::default(),
            lag: config.lag.map(LagLine::new),
            cancel: Default::default(),
            lockstep: Lockstep::new(config.lockstep),
            ticks: 0,
            game: tokio::time::Instant::now(),
            busy: Default::default(),
        })
    }

    /// Why the connection ended, once it has.
    pub fn disconnect_reason(&self) -> Option<&DisconnectReason> {
        self.closed.as_ref()
    }

    /// Labels the recorded trace from here on (no-op when not recording).
    pub fn trace_mark(&mut self, label: &str) {
        if let Some(r) = &mut self.recorder {
            r.write(&trace::Event::Mark(label.to_owned()));
        }
    }

    /// Where the bot is with the server's lockstep gate ([`BotConfig::lockstep`]).
    pub fn lockstep(&self) -> crate::LockstepState {
        self.lockstep.state()
    }

    /// The server's level tick in its last lockstep `ended`, and the ticks the bot ran gated.
    pub fn lockstep_ticks(&self) -> (u64, u64) {
        (self.lockstep.level_tick, self.lockstep.gated_ticks)
    }

    /// Game time: the wall clock, except while lockstep gates the ticks, when it runs 50 ms a tick
    /// (and stands still between ticks) however fast they come. Waits meant in game time (an action's
    /// timeout, a human pause between clicks) read it, so a gated bot waits as many ticks as a real-time
    /// one would.
    pub(crate) fn now(&self) -> tokio::time::Instant {
        if self.lockstep.gating() { self.game } else { self.game.max(tokio::time::Instant::now()) }
    }

    pub(crate) fn lockstep_gating(&self) -> bool {
        self.lockstep.gating()
    }

    /// Lockstep timing so far: the bot's part (from each `ended` to its next `start`) and the server's
    /// (from each `start` to its `ended`), summed over the gated ticks.
    pub fn lockstep_timing(&self) -> (std::time::Duration, std::time::Duration) {
        (self.lockstep.turnaround, self.lockstep.round_trip)
    }

    /// The events queued so far ([`BotEvent`]s that came while actions ran, which [`Bot::next`] would
    /// return), taken without waiting: for a caller that drives the bot through actions only.
    pub fn take_events(&mut self) -> Vec<BotEvent> {
        self.pending.drain(..).collect()
    }

    /// Client ticks run since the connection, gated or not.
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Recent inbound packets (filtered ones too) and the server's silence, for stall diagnostics.
    pub fn packet_trace(&self) -> PacketTraceSummary {
        self.client.packet_trace()
    }

    pub fn state(&self) -> &GameState {
        &self.state
    }

    pub fn world(&self) -> Option<&WorldTracker> {
        self.world.as_ref()
    }

    /// Movement intent (physics bots only); applied from the next tick on.
    pub fn controls(&mut self) -> Option<&mut Controls> {
        self.movement.as_mut().map(|m| &mut m.controls)
    }

    pub fn movement(&self) -> Option<&Movement> {
        self.movement.as_ref()
    }

    /// Closes the connection and waits (up to 2 s) for the disconnect to be sent, so the server
    /// frees the session at once instead of timing it out ("already logged in" on a quick relog).
    pub async fn disconnect(&mut self) {
        self.client.close();
        let closed = async {
            while let Some(event) = self.next().await {
                if matches!(event, BotEvent::Disconnected(_)) {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(2), closed).await;
    }

    /// Processes incoming packets and ticks until an event (typed or a subscribed packet) is ready or
    /// the connection ends. Must be polled continuously for state, input and movement to run.
    pub async fn next(&mut self) -> Option<BotEvent> {
        self.idle_again();
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Some(event);
            }
            self.survival.idle = true;
            match self.step().await? {
                Step::Packet(packet) => self.keep_for_caller(packet),
                Step::Tick if self.events.wants(Events::TICKS) => return Some(BotEvent::Tick),
                Step::Tick | Step::Idle => {}
                Step::Disconnected(reason) => return Some(BotEvent::Disconnected(reason)),
            }
        }
    }

    /// Handles one incoming packet or movement tick, updating state. `None` once the connection is gone.
    pub(crate) async fn step(&mut self) -> Option<Step> {
        if let Some(world) = &mut self.world {
            for request in world.outgoing.drain(..) {
                self.client.send(&request);
            }
            let rejected = world.rejected.drain(..).filter(|_| self.strict);
            self.pending.extend(rejected.map(BotEvent::Violation));
        }
        if let Some(packet) = self.lag.as_mut().and_then(|l| l.pop_due(tokio::time::Instant::now())) {
            self.apply(&packet);
            return Some(Step::Packet(packet));
        }
        // A queued event with no tick due skips the select!, whose tick timer was registered and cleared per packet.
        if self.lockstep.check(tokio::time::Instant::now()) {
            self.ticker.resync();
        }
        let gating = self.lockstep.gating();
        // Gated, the next tick runs once the server's last is done: every packet of that tick came
        // before its `ended`, so they are all applied first.
        if gating && self.lockstep.granted() {
            if (self.busy.idle() && self.terrain_settled()) || self.lockstep.held_too_long(tokio::time::Instant::now()) {
                self.run_ticks(1);
                return Some(Step::Tick);
            }
            // Holding for terrain or a search: packets, or a look again in a moment.
            return tokio::select! {
                event = self.client.recv() => self.on_event(event?),
                _ = tokio::time::sleep(TERRAIN_POLL) => Some(Step::Idle),
            };
        }
        if self.lag.is_none()
            && (gating || !self.ticker.due())
            && let Some(event) = self.client.try_recv()
        {
            return self.on_event(event);
        }
        let lagged = self.lag.as_ref().and_then(LagLine::next_at);
        let deadline = self.lockstep.deadline();
        tokio::select! {
            event = self.client.recv() => self.on_event(event?),
            // In an async block: select! builds a disabled branch's future too, and a bare sleep looks up the timer.
            _ = async { tokio::time::sleep_until(lagged.unwrap_or_else(tokio::time::Instant::now)).await }, if lagged.is_some() => Some(Step::Idle),
            _ = async { tokio::time::sleep_until(deadline).await }, if gating => Some(Step::Idle),
            ticks = self.ticker.wait(), if !gating => {
                self.run_ticks(ticks);
                Some(Step::Tick)
            }
        }
    }

    /// Runs client ticks, each followed by its lockstep `start` when the server takes part.
    fn run_ticks(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.on_tick();
            self.ticks += 1;
            self.game = if self.lockstep.gating() { self.game + GAME_TICK } else { self.game.max(tokio::time::Instant::now()) };
            if let Some(start) = self.lockstep.ticked(tokio::time::Instant::now()) {
                self.client.send(&start);
            }
        }
    }

    /// Moving bots under lockstep: the terrain around the player has come (see
    /// [`WorldTracker::settled_around`]).
    fn terrain_settled(&self) -> bool {
        if self.movement.as_ref().is_none_or(|m| !m.is_started()) {
            return true;
        }
        let p = &self.state.player.position;
        self.world.as_ref().is_none_or(|w| w.settled_around(p.x, p.z, TERRAIN_RADIUS))
    }

    /// The player is in the world: ask for lockstep ticks if wanted.
    pub(crate) fn lockstep_hello(&mut self) {
        if let Some(hello) = self.lockstep.hello(tokio::time::Instant::now()) {
            self.client.send(&hello);
        }
    }

    fn on_event(&mut self, event: Event) -> Option<Step> {
        match event {
            Event::Packet(packet) if self.lag.is_some() => {
                self.lag.as_mut()?.push(tokio::time::Instant::now(), packet);
                Some(Step::Idle)
            }
            Event::Packet(packet) => {
                self.apply(&packet);
                Some(Step::Packet(packet))
            }
            Event::Violation(violation) => {
                self.pending.push_back(BotEvent::Violation(violation));
                Some(Step::Idle)
            }
            Event::Disconnected(reason) => {
                self.closed = Some(reason.clone());
                Some(Step::Disconnected(reason))
            }
        }
    }

    fn apply(&mut self, packet: &RawPacket) {
        if let Some(r) = &mut self.recorder
            && (PlayerState::PACKETS.contains(&packet.id)
                || WorldTracker::PACKETS.contains(&packet.id)
                || Movement::PACKETS.contains(&packet.id)
                || trace::ANALYSIS_PACKETS.contains(&packet.id) && trace::about(packet, self.state.me().runtime_entity_id))
        {
            r.write(&trace::Event::Packet(packet.clone()));
        }
        let was_alive = self.state.player.alive;
        let mut result = self.state.apply(packet);
        let me = self.state.me();
        if let Some(world) = &mut self.world {
            result = result.and(world.apply(packet));
        }
        if let Some(movement) = &mut self.movement {
            result = result.and(movement.apply(packet, &me));
        }
        if let Err(e) = result {
            tracing::debug!(id = packet.id, error = %e, "tracker failed to decode packet");
        }
        self.on_container_close(packet);
        self.sync.apply(packet, self.state.player.runtime_entity_id);
        if let Some(subchunks) = &mut self.subchunks {
            subchunks.apply(packet);
        }
        self.on_travel_packet(packet);
        self.auto_respawn(packet, was_alive);
        self.reflex_packet(packet);
        self.on_fetch_packet(packet);
        if packet.id == <acacia_client::proto::packets::ScriptMessage as acacia_client::proto::Packet>::ID
            && let Ok(message) = packet.decode::<acacia_client::proto::packets::ScriptMessage>()
            && message.message_id == crate::lockstep::CHANNEL
        {
            self.lockstep.on_message(&message.data);
        }
        self.events.on_packet(packet, &mut self.state, &mut self.pending);
    }
}
