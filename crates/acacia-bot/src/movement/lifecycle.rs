//! Starting, stopping and re-aligning the simulation: at spawn, across a dimension change (docs/DESIGN.md
//! "Dimension travel") and in replays.

use acacia_client::proto::packets::PlayerAuthInput;
use acacia_physics::{self as physics, PlayerState, Vec3};

use super::rewind::History;
use super::Movement;

impl Movement {
    /// Starts simulating from the spawn position (feet).
    pub fn start(&mut self, feet: Vec3, yaw: f32, pitch: f32) {
        self.loading = None;
        let mut st = PlayerState::new(feet);
        st.effects = self.effects;
        st.rules = self.rules;
        st.auto_jump = self.auto_jump;
        if let Some(value) = self.carried_attribute.take() {
            st.set_movement_attribute(value);
            // BDS carries the standing state across a dimension change: on the ground with one tick of
            // gravity, so a player put in mid-air falls 0.0784 on the first input (live, 1.26.52).
            st.apply_correction(feet, super::idle::STANDING_DELTA, true);
        }
        self.physics = Some(st);
        (self.controls.yaw, self.controls.pitch) = (yaw, pitch);
    }

    /// The input of a tick while a dimension loads, following the client (`Rules::Client`): the player held where the
    /// change, or a server move since, put it, delta 0, the collision flags of its last move, nothing acknowledged
    /// (recorded client inputs: one such input a tick until the client has acknowledged the change and
    /// left its loading screen). `None` when no dimension is loading.
    pub(crate) fn loading_input(&mut self) -> Option<PlayerAuthInput> {
        let loading = self.loading?;
        self.tick += 1;
        let input = physics::Input { yaw: self.controls.yaw, pitch: self.controls.pitch, ..physics::Input::default() };
        let feet = loading.feet;
        let out = physics::TickOutput {
            position: feet,
            eye_position: [feet[0], feet[1] + super::EYE_HEIGHT, feet[2]],
            delta: [0.0; 3],
            on_ground: true,
            vertical_collision: loading.collisions.0,
            horizontal_collision: loading.collisions.1,
            jumped: false,
            teleported: false,
            move_vector: [0.0, 0.0],
            auto_jumping: false,
            spin: (false, false),
            outcome: physics::Outcome::Immobile,
        };
        let edges = super::auth_input::Edges {
            sprint: (false, false),
            sneak: (false, false),
            sneak_key: (false, false),
            jump: (false, false),
            swim: (false, false),
            glide: (false, false),
            fly: (false, false),
            crawl: (false, false),
            sneaking: false,
            sprinting: false,
            sprint_key: false,
        };
        Some(super::auth_input::build(&input, &out, &edges, self.tick, true, self.input_mode))
    }

    /// The client acknowledged the dimension change and left its loading screen: the next input starts moving again.
    pub(crate) fn end_loading(&mut self) {
        self.loading = None;
    }

    /// A dimension is loading (see [`Movement::loading_input`]).
    pub(crate) fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Stops simulating until the next [`Movement::start`]: the position, the rewind history and the server
    /// moves still queued belong to the dimension left. The input tick count goes on.
    pub(super) fn leave_dimension(&mut self) {
        if let Some(st) = self.physics.take() {
            self.carried_attribute = Some(st.movement_attribute);
        }
        self.history = History::default();
        self.spawn_wait = 0;
        (self.ack_teleport, self.current_on_landing) = (false, false);
        self.vehicle_correction = None;
        // The server's flying flag is adopted again on the first tick there.
        self.server_flying = None;
        self.prev_jump = false;
        self.keys = Default::default();
    }

    /// Replaces the simulated position and velocity as of the end of input `tick`.
    pub(crate) fn resync(&mut self, tick: u64, feet: Vec3, delta: Vec3) {
        if let Some(st) = &mut self.physics {
            st.apply_correction(feet, delta, st.on_ground);
            self.tick = tick;
        }
    }

    /// The player stepped off a vehicle onto `feet` (the client's dismount) after input `tick`: at rest, on the
    /// ground, its box rebuilt, so the next tick moves nothing (`PlayerState::skip_move`).
    pub(crate) fn dismounted(&mut self, tick: u64, feet: Vec3) {
        if let Some(st) = &mut self.physics {
            st.apply_correction(feet, [0.0; 3], true);
            st.skip_move = true;
            self.tick = tick;
        }
    }

    /// Numbers the next simulated tick `tick`: a real client's tick counter can skip (replay only).
    pub(crate) fn align_tick(&mut self, tick: u64) {
        self.tick = tick.saturating_sub(1);
    }

    /// Tick of the last `PlayerAuthInput` built.
    pub(crate) fn input_tick(&self) -> u64 {
        self.tick
    }

    pub fn is_started(&self) -> bool {
        self.physics.is_some()
    }
}
