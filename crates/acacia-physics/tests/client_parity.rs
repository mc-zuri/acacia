//! Movement rules of the vanilla client.

use acacia_physics::test_world::{TestBlock, TestWorld};
use acacia_physics::{Input, PlayerState, tick};

fn flat() -> TestWorld {
    let mut w = TestWorld::new();
    w.fill(Some(TestBlock::Stone), [-16, -1, -16], [16, -1, 16]);
    w
}

fn standing(w: &TestWorld) -> PlayerState {
    let mut st = PlayerState::new([0.5, 0.0, 0.5]);
    st.on_ground = true;
    tick(&mut st, &Input::default(), w);
    st
}

const SPRINT: Input = Input { move_vector: [0.0, 1.0], sprint: true, ..IDLE };
const IDLE: Input = Input {
    move_vector: [0.0, 0.0],
    yaw: 0.0,
    pitch: 0.0,
    jump: false,
    sneak: false,
    want_down: false,
    sprint: false,
    swim: false,
    glide: false,
    using_item: false,
};

/// Using an item ends a running sprint on its first tick, and no sprint starts while it lasts.
#[test]
fn using_an_item_ends_and_blocks_a_sprint() {
    let w = flat();
    let mut st = standing(&w);
    tick(&mut st, &SPRINT, &w);
    assert!(st.sprinting);
    let eating = Input { using_item: true, ..SPRINT };
    tick(&mut st, &eating, &w);
    assert!(!st.sprinting, "the use ends the sprint");
    for _ in 0..5 {
        tick(&mut st, &eating, &w);
        assert!(!st.sprinting, "no sprint starts while the use lasts");
    }
    tick(&mut st, &SPRINT, &w);
    assert!(st.sprinting, "the sprint starts again once the use ends");
}

/// Food at 6 or less (unless the player may fly) ends a sprint and blocks one; at 7 it sprints.
#[test]
fn hunger_ends_and_blocks_a_sprint() {
    let w = flat();
    let mut st = standing(&w);
    st.food = 7.0;
    tick(&mut st, &SPRINT, &w);
    assert!(st.sprinting);
    st.food = 6.0;
    tick(&mut st, &SPRINT, &w);
    assert!(!st.sprinting, "hunger ends the sprint");
    tick(&mut st, &SPRINT, &w);
    assert!(!st.sprinting, "and blocks a new one");
    st.flight.may_fly = true;
    tick(&mut st, &SPRINT, &w);
    assert!(st.sprinting, "a player that may fly sprints hungry");
}

/// Blindness blocks a sprint start but does not end a running one.
#[test]
fn blindness_blocks_a_sprint_start_only() {
    let w = flat();
    let mut st = standing(&w);
    st.effects.blindness = true;
    tick(&mut st, &SPRINT, &w);
    assert!(!st.sprinting, "no start while blind");
    st.effects.blindness = false;
    tick(&mut st, &SPRINT, &w);
    assert!(st.sprinting);
    st.effects.blindness = true;
    tick(&mut st, &SPRINT, &w);
    assert!(st.sprinting, "a running sprint carries on");
}

/// A world whose ladder cells are waterlogged (the ladder's layer 1 holds a water source).
struct Waterlogged(TestWorld);

impl acacia_physics::WorldView for Waterlogged {
    fn block_collisions(&self, pos: acacia_physics::BlockPos, out: &mut Vec<acacia_physics::Aabb>) {
        self.0.block_collisions(pos, out);
    }

    fn block(&self, pos: acacia_physics::BlockPos) -> acacia_physics::BlockPhysics {
        let mut block = self.0.block(pos);
        if block.climbable {
            block.liquid = Some(acacia_physics::Liquid { kind: acacia_physics::LiquidKind::Water, depth: 8, falling: false });
        }
        block
    }
}

/// A held jump on a waterlogged ladder climbs 0.2 a tick, as on land.
#[test]
fn a_held_jump_climbs_a_ladder_in_water() {
    let mut grid = TestWorld::new();
    grid.fill(Some(TestBlock::Stone), [-2, -1, -2], [2, -1, 2]);
    // A column of waterlogged ladders (the plate on the +Z face) in the cell the player stands in.
    grid.fill(Some(TestBlock::Ladder), [0, 0, 0], [0, 8, 0]);
    let w = Waterlogged(grid);
    let mut st = PlayerState::new([0.5, 0.0, 0.5]);
    st.on_ground = true;
    let jump = Input { jump: true, ..IDLE };
    let mut last = st.pos[1];
    for n in 0..12 {
        let out = tick(&mut st, &jump, &w);
        if n >= 2 {
            let rise = out.position[1] - last;
            assert!((rise - 0.2).abs() < 1e-6, "tick {n} rises {rise}, not 0.2");
        }
        last = out.position[1];
    }
}

/// A sprint-jump from the ground into a ladder's cell climbs instead of jumping: no jump and no sprint boost.
#[test]
fn a_held_jump_on_a_ladder_climbs_without_a_ground_jump() {
    let mut w = flat();
    w.fill(Some(TestBlock::Ladder), [0, 0, 0], [0, 4, 0]);
    let mut st = standing(&w);
    let out = tick(&mut st, &Input { jump: true, ..SPRINT }, &w);
    assert!(!out.jumped, "no StartJumping");
    // Pushing into the plate climbs at the climb speed after the move too.
    assert_eq!(out.delta[1], 0.2);
}

/// A player gliding at `pitch` along +z from (0.5, y, 0.5) over the floor of `flat()`.
fn gliding(w: &TestWorld, y: f32, pitch: f32) -> (PlayerState, Input) {
    let mut st = PlayerState::new([0.5, y, 0.5]);
    st.equipment.elytra = true;
    let glide = Input { glide: true, pitch, ..IDLE };
    tick(&mut st, &IDLE, w);
    tick(&mut st, &glide, w);
    assert!(st.gliding);
    (st, glide)
}

/// A glide into a wall stops along the blocked axis.
#[test]
fn a_glide_into_a_wall_stops_along_it() {
    let mut w = flat();
    w.fill(Some(TestBlock::Stone), [-2, 0, 6], [2, 30, 6]);
    let (mut st, glide) = gliding(&w, 12.0, 0.0);
    let hit = (0..40).map(|_| tick(&mut st, &glide, &w)).find(|out| out.horizontal_collision).expect("reaches the wall");
    assert_eq!(hit.delta[2], 0.0);
}

/// A glide onto the floor stops falling on the landing tick.
#[test]
fn a_glide_onto_the_floor_stops_falling() {
    let w = flat();
    let (mut st, glide) = gliding(&w, 3.0, 20.0);
    let landing = (0..40).map(|_| tick(&mut st, &glide, &w)).find(|out| out.vertical_collision).expect("lands");
    assert_eq!(landing.delta[1], 0.0);
}

/// Levitation does not end a glide: the client levitates after the move (`vy * 0.8 + 0.01 * level`).
#[test]
fn levitation_keeps_a_glide_and_damps_its_fall() {
    let w = flat();
    let mut st = PlayerState::new([0.5000004, 44.031643 - 1.62001, 1597.1963]);
    st.vel = [4.4570996e-7, 0.028386556, 0.04646118];
    st.equipment.elytra = true;
    st.gliding = true;
    st.effects.levitation = Some(0);
    let glide = Input { glide: true, yaw: -1.5258789e-5, ..IDLE };
    let expected = [0.016_575_06, 0.007583363, 0.0012388201, -0.0032378891, -0.006396655, -0.008625481];
    for (n, want) in expected.into_iter().enumerate() {
        let out = tick(&mut st, &glide, &w);
        assert!(st.gliding, "tick {} still gliding", 21 + n);
        assert_eq!(out.delta[1], want, "tick {}", 21 + n);
    }
}

/// Knockback while gliding sets the glide's velocity.
#[test]
fn knockback_reaches_a_glide() {
    let w = flat();
    let (mut knocked, glide) = gliding(&w, 30.0, 0.0);
    let mut set = knocked.clone();
    let knock = [0.4, 0.5, -0.3];
    knocked.queue_knockback(knock);
    set.vel = knock;
    assert_eq!(tick(&mut knocked, &glide, &w).delta, tick(&mut set, &glide, &w).delta);
}

/// A player over a bed at x 4.5, z 0.5 whose feet are at `feet`, falling at `vy`.
fn over_bed(feet: f32, vy: f32) -> (TestWorld, PlayerState) {
    let mut w = TestWorld::new();
    w.fill(Some(TestBlock::Stone), [0, 11, -2], [8, 11, 2]);
    w.fill(Some(TestBlock::Bed), [4, 12, 0], [4, 12, 0]);
    let mut st = PlayerState::new([4.5, feet, 0.5]);
    st.vel = [0.0, vy, 0.0];
    (w, st)
}

/// A bed bounce's landing tick corrects its gravity for the part of the fall spent reaching the bed.
#[test]
fn a_bed_bounce_corrects_the_landing_ticks_gravity() {
    let (w, mut st) = over_bed(14.510458 - 1.62001, -0.585_009);
    let out = tick(&mut st, &IDLE, &w);
    assert!(out.vertical_collision);
    assert_eq!(out.delta[1], 0.393_964_86);
}

/// A bed does not bounce a fall slower than 0.08.
#[test]
fn a_slow_landing_on_a_bed_does_not_bounce() {
    let (w, mut st) = over_bed(14.198328 - 1.62001, -0.062_899_05);
    let out = tick(&mut st, &IDLE, &w);
    assert!(out.vertical_collision);
    assert_eq!(out.delta[1], -0.0784);
}

/// A falling tick that lands against a slab steps onto it and settles by what is left of the fall.
#[test]
fn a_falling_step_lands_on_what_it_stepped_onto() {
    let mut w = flat();
    w.fill(Some(TestBlock::Slab), [0, 0, 1], [0, 0, 1]);
    let mut st = PlayerState::new([0.5, 0.6, 0.69]);
    st.vel = [0.0, -0.7, 0.3];
    let out = tick(&mut st, &IDLE, &w);
    assert!(out.on_ground);
    assert_eq!(out.position[1], 0.5, "on the slab");
}

/// Swimming steers toward the look's y, the table sine of the negated pitch angle (the table is not odd).
#[test]
fn swimming_steers_toward_the_sine_of_the_negated_pitch() {
    let k = 0.017453292_f32;
    let pitch = (2000..9000)
        .map(|i| i as f32 * 0.01)
        .find(|&p| acacia_physics::mc_sin(-(p * k)) != -acacia_physics::mc_sin(p * std::f32::consts::PI / 180.0))
        .expect("a pitch where the forms differ");
    let target = acacia_physics::mc_sin(-(pitch * k));
    assert!(target < -0.2);
    let mut w = TestWorld::new();
    w.fill(Some(TestBlock::from_kind("water").unwrap()), [-4, 0, -4], [4, 12, 4]);
    let mut st = PlayerState::new([0.5, 5.0, 0.5]);
    st.swimming = true;
    let swim = Input { move_vector: [0.0, 1.0], sprint: true, swim: true, pitch, ..IDLE };
    let out = tick(&mut st, &swim, &w);
    assert!(st.swimming);
    assert_eq!(out.delta[1], (target * 0.085) * 0.8, "pitch {pitch}");
}

/// A player whose head is blocked with the sneak key up takes the tallest pose that fits: here a crawl.
#[test]
fn a_blocked_head_crawls_with_the_sneak_key_up() {
    let mut w = flat();
    w.fill(Some(TestBlock::Stone), [-2, 1, -2], [2, 1, 6]);
    let mut st = PlayerState::new([0.5, 0.0, 0.5]);
    st.on_ground = true;
    tick(&mut st, &IDLE, &w);
    assert!(st.crawling && !st.sneaking, "crawls");
    assert_eq!(st.bounding_box().max[1] - st.bounding_box().min[1], 0.6);
    let walk = Input { move_vector: [0.0, 1.0], ..IDLE };
    tick(&mut st, &walk, &w);
    let out = tick(&mut st, &walk, &w);
    assert!(!out.horizontal_collision);
    assert!(out.delta[2] < 0.06, "a crawl's slow step, {}", out.delta[2]);
}

/// With room to stand the player stands, the sneak key up.
#[test]
fn room_to_stand_stands() {
    let mut w = flat();
    w.fill(Some(TestBlock::Stone), [-2, 2, -2], [2, 2, 2]);
    let st = standing(&w);
    assert!(!st.crawling && !st.sneaking);
}

/// Sprinting in the air pushes at 0.025999999, the float one ulp under 0.026.
#[test]
fn sprinting_in_the_air_pushes_at_the_clients_speed() {
    let w = flat();
    let mut st = PlayerState::new([0.5, 5.0, 0.5]);
    st.sprinting = true;
    st.vel = [0.000_317_006_5, 0.248_136, 0.220_420_33];
    tick(&mut st, &Input { yaw: 2.540_68, ..SPRINT }, &w);
    assert_eq!(st.vel[0].to_bits(), (-0.000_739_364_65f32).to_bits());
}

/// A stopped axis keeps the sign it stopped with.
#[test]
fn a_stopped_axis_keeps_its_negative_zero() {
    let w = flat();
    let mut st = standing(&w);
    st.vel = [-0.0, st.vel[1], 1e-5];
    for _ in 0..3 {
        tick(&mut st, &IDLE, &w);
        assert_eq!(st.vel[0].to_bits(), (-0.0f32).to_bits());
    }
}
