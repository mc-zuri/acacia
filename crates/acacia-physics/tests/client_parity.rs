//! Rules of the vanilla client that recordings of it show and bedsim does not have.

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

/// Using an item ends a running sprint on its first tick (recorded, 1.26.20.4: StopSprinting with
/// the move at 0.1225 on tick 17), and no sprint starts while it lasts, the sprint key held throughout.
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

/// Food at 6 or less (unless the player may fly) ends a sprint and blocks one; at 7 it sprints (the client:
/// `6 >= food && !mayFly` limits the sprint).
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

/// Blindness blocks a sprint start but does not end a running one (vanilla client).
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

/// A held jump on a waterlogged ladder climbs 0.2 a tick, as on land (recorded client inputs,
/// 1.26.20.4: y 12 -> 20 at exactly 0.200 a tick); the liquid jump's +0.04 rose about 0.04 a tick instead.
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

/// A sprint-jump from the ground into a ladder's cell climbs instead of jumping: no StartJumping, no sprint
/// boost along the facing, and the climb speed (the client: a held jump on a climbable
/// takes the climb branch before the ground jump).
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

/// A glide into a wall stops along the blocked axis (recorded client inputs, 1.26.20.4: the
/// client sends delta z 0 with HorizontalCollision); the clipped move stayed the velocity before.
#[test]
fn a_glide_into_a_wall_stops_along_it() {
    let mut w = flat();
    w.fill(Some(TestBlock::Stone), [-2, 0, 6], [2, 30, 6]);
    let (mut st, glide) = gliding(&w, 12.0, 0.0);
    let hit = (0..40).map(|_| tick(&mut st, &glide, &w)).find(|out| out.horizontal_collision).expect("reaches the wall");
    assert_eq!(hit.delta[2], 0.0);
}

/// A glide onto the floor stops falling on the landing tick (recorded: delta y 0 with
/// VerticalCollision).
#[test]
fn a_glide_onto_the_floor_stops_falling() {
    let w = flat();
    let (mut st, glide) = gliding(&w, 3.0, 20.0);
    let landing = (0..40).map(|_| tick(&mut st, &glide, &w)).find(|out| out.vertical_collision).expect("lands");
    assert_eq!(landing.delta[1], 0.0);
}

/// Levitation does not end a glide: the client glides on and levitates after the move (`vy * 0.8 + 0.01 *
/// level`). Seeded with a recorded glide's state on its first tick under Levitation
/// (1.26.20.4 tick 20, Levitation I), the vertical deltas of the next ticks are the recorded ones to the bit.
#[test]
fn levitation_keeps_a_glide_and_damps_its_fall() {
    let w = flat();
    let mut st = PlayerState::new([0.5000004, 44.031643 - 1.62001, 1597.1963]);
    st.vel = [4.4570996e-7, 0.028386556, 0.04646118];
    st.equipment.elytra = true;
    st.gliding = true;
    st.effects.levitation = Some(0);
    let glide = Input { glide: true, yaw: -1.5258789e-5, ..IDLE };
    let recorded = [0.016_575_06, 0.007583363, 0.0012388201, -0.0032378891, -0.006396655, -0.008625481];
    for (n, want) in recorded.into_iter().enumerate() {
        let out = tick(&mut st, &glide, &w);
        assert!(st.gliding, "tick {} still gliding", 21 + n);
        assert_eq!(out.delta[1], want, "tick {}", 21 + n);
    }
}

/// Knockback while gliding sets the glide's velocity, as the server's motion does on the client before the tick;
/// a queued knockback was dropped by a glide before.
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

/// A bed bounce's landing tick takes the client's gravity correction for the part of the fall spent reaching
/// the bed: a recorded fall onto a bed's foot (1.26.20.4) lands on tick 12
/// falling 0.585009 and reports a delta of 0.39396486 there, to the bit. acacia reported (0.4387566 - 0.08) *
/// 0.98 = 0.35158.
#[test]
fn a_bed_bounce_corrects_the_landing_ticks_gravity() {
    let (w, mut st) = over_bed(14.510458 - 1.62001, -0.585_009);
    let out = tick(&mut st, &IDLE, &w);
    assert!(out.vertical_collision);
    assert_eq!(out.delta[1], 0.393_964_86);
}

/// A bed does not bounce a fall slower than 0.08 (the recording's tick 46: falling 0.062899 it lands with the
/// standing delta -0.0784); acacia bounced it.
#[test]
fn a_slow_landing_on_a_bed_does_not_bounce() {
    let (w, mut st) = over_bed(14.198328 - 1.62001, -0.062_899_05);
    let out = tick(&mut st, &IDLE, &w);
    assert!(out.vertical_collision);
    assert_eq!(out.delta[1], -0.0784);
}

/// A falling tick that lands and runs into the side of a slab steps onto the slab and settles by what is left of
/// the fall (vanilla client: down by `requested.y - step.y`). acacia settled only by the raise and
/// hovered at the starting height, 0.1 over the slab, with on_ground set.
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

/// Swimming steers the vertical speed toward the look's y, which the vanilla client takes as the table sine of the
/// negated pitch angle; the table is not odd, so the negated sine acacia
/// used differs on most pitches. From rest in deep water one tick moves `(target * 0.085) * 0.8` down.
#[test]
fn swimming_steers_toward_the_sine_of_the_negated_pitch() {
    let k = 0.017453292_f32;
    let pitch = (2000..9000)
        .map(|i| i as f32 * 0.01)
        .find(|&p| acacia_physics::Trig::LinuxBds.table_sin(-(p * k)) != -acacia_physics::Trig::LinuxBds.table_sin(p * std::f32::consts::PI / 180.0))
        .expect("a pitch where the forms differ");
    let target = acacia_physics::Trig::LinuxBds.table_sin(-(pitch * k));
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

/// A player whose head is blocked with the sneak key up takes the tallest pose that fits: under a ceiling 1 block up
/// it crawls, and moves 0.3 of a walk from the tick after
/// (recorded client inputs, 1.26.51.1: the client starts crawling in a tunnel and
/// steps 0.0294 where acacia stood and walked into the tunnel's mouth).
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

/// Sprinting in the air pushes at 0.025999999 (the float one ulp under 0.026), as the client has since 1.20.60
/// (recorded: from delta x 0.0003170065
/// at yaw 2.54068 the client reports -0.00073936465; 0.026 gives an ulp more.
#[test]
fn sprinting_in_the_air_pushes_at_the_clients_speed() {
    let w = flat();
    let mut st = PlayerState::new([0.5, 5.0, 0.5]);
    st.sprinting = true;
    st.vel = [0.000_317_006_5, 0.248_136, 0.220_420_33];
    tick(&mut st, &Input { yaw: 2.540_68, ..SPRINT }, &w);
    assert_eq!(st.vel[0].to_bits(), (-0.000_739_364_65f32).to_bits());
}

/// The client's sinf and cosf (AMD win-libm's FMA3 path), each branch: below 2^-13, below 2^-7, within pi/4, and
/// reduced into every quadrant. Values the client's own routine gives, which match it on
/// every float32 below 2^23. -3.0952857 is one where glibc's sine (Linux BDS) is an ulp larger.
#[test]
fn the_clients_sine_and_cosine() {
    use acacia_physics::Trig;
    let cases: [(u32, u32, u32); 10] = [
        (0x3727_c5ac, 0x3727_c5ac, 0x3f80_0000),
        (0x3a83_126f, 0x3a83_126e, 0x3f7f_fff8),
        (0x3f00_0000, 0x3ef5_7744, 0x3f60_a940),
        (0xbf33_3333, 0xbf24_eb73, 0x3f43_ccb3),
        (0x3f99_999a, 0x3f6e_9a1d, 0x3eb9_86f3),
        (0x4020_0000, 0x3f19_3578, 0xbf4d_17bf),
        (0xc046_1929, 0xbd3d_9b0e, 0xbf7f_b9bf),
        (0x4080_0000, 0xbf41_bdcf, 0xbf27_5530),
        (0x40b0_0000, 0xbf34_9e4a, 0x3f35_6b62),
        (0xc2c8_8000, 0x3e8d_f805, 0x3f75_f639),
    ];
    for (x, sin, cos) in cases {
        let x = f32::from_bits(x);
        assert_eq!(Trig::Client.sinf(x).to_bits(), sin, "sinf({x})");
        assert_eq!(Trig::Client.cosf(x).to_bits(), cos, "cosf({x})");
    }
    assert_eq!(Trig::LinuxBds.sinf(f32::from_bits(0xc046_1929)).to_bits(), 0xbd3d_9b0f);
}

/// The client builds its sine table with its own sinf: entry 723 is an ulp under Linux BDS's (glibc), one of 872.
#[test]
fn the_clients_sine_table() {
    use acacia_physics::Trig;
    assert_eq!(Trig::Client.table_entry(723).to_bits(), 0x3d8d_d8d9);
    assert_eq!(Trig::LinuxBds.table_entry(723).to_bits(), 0x3d8d_d8da);
    assert_eq!(Trig::Client.table_entry(723 + 65536), Trig::Client.table_entry(723), "the index wraps to the turn");
}

/// The client's sprint jump reads the boost's sine at the index of the degrees (`yaw * 182.04443`, truncated), the
/// cosine's at the radians'. At yaw -174.776 the degrees give -31816, the
/// radians -31817.
#[test]
fn the_clients_sprint_jump_reads_the_sine_at_the_degrees() {
    use acacia_physics::{Trig, jump_impulse};
    let yaw = -174.776;
    let client = jump_impulse([0.0; 3], 0.42, yaw, true, Trig::Client);
    assert_eq!(client[0], -(Trig::Client.table_entry(-31816) * 0.2));
    assert_eq!(client[2], Trig::Client.table_cos(yaw * 0.017_453_292) * 0.2);
    let bds = jump_impulse([0.0; 3], 0.42, yaw, true, Trig::LinuxBds);
    assert_eq!(bds[0], -(Trig::LinuxBds.table_entry(-31817) * 0.2));
}

/// A stopped axis keeps the sign it stopped with: the client flushes a component within 2^-23 by multiplying it by
/// 0, and neither zeroes tiny velocities at the start of a tick nor rebuilds the velocity from the move's clips
/// (recorded: yaw 0.055 then idle, delta x -0 from then on, acacia +0 the tick after).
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

/// The client bounces on slime with the speed the tick started with and corrects that tick's gravity for the part
/// of the fall spent reaching the block, as on a bed (recorded: from -0.31957385 at eye
/// 13.838529 it reports 0.28445205). Strict BDS bounces with the speed at impact instead.
#[test]
fn the_clients_slime_bounce() {
    let mut w = TestWorld::new();
    w.fill(Some(TestBlock::Slime), [-2, 11, -2], [2, 11, 2]);
    let mut st = PlayerState::new([0.5, 13.838_529 - 1.620_01, 0.5]);
    st.rules = acacia_physics::Rules::Client;
    st.vel = [0.0, -0.319_573_85, 0.0];
    tick(&mut st, &IDLE, &w);
    assert_eq!(st.vel[1], 0.284_452_05);
    assert_eq!(st.pos[1], 12.0);
}

/// The client jumps before the input's push: on a sprint jump the boost reaches x and z first (recorded:
/// tick 562: from delta z 0.06956035 at yaw -0.07144165 it reports 0.2167402; the push first gives an ulp more).
#[test]
fn the_clients_sprint_jump_boosts_before_the_push() {
    let w = flat();
    let mut st = PlayerState::new([0.500_158_85, 0.0, 30.627_4 - 30.0]);
    st.rules = acacia_physics::Rules::Client;
    st.on_ground = true;
    st.vel = [0.000_086_734_29, -0.0784, 0.069_560_35];
    tick(&mut st, &Input { yaw: -0.071_441_65, jump: true, ..SPRINT }, &w);
    assert_eq!(st.vel[2].to_bits(), 0.216_740_2f32.to_bits());
    assert_eq!(st.vel[0], 0.000_270_184_68);
}

/// The client levitates by damping the vertical speed to 0.8 and adding 0.01 a level, in that f32 order (then the
/// land's 0.98): recorded, Levitation II, from 0.05645871 to 0.06386363 (the BDS form gives an ulp more).
#[test]
fn the_clients_levitation() {
    let w = flat();
    let mut st = PlayerState::new([0.5, 5.0, 0.5]);
    st.rules = acacia_physics::Rules::Client;
    st.effects.levitation = Some(1);
    st.vel = [0.0, 0.056_458_71, 0.0];
    tick(&mut st, &IDLE, &w);
    assert_eq!(st.vel[1].to_bits(), 0.063_863_63f32.to_bits());
}

/// Running into a wall with the sprint key held, the client starts its sprint and stops it on the same tick, every
/// tick (recorded: StartSprinting and StopSprinting each tick); BDS's rule starts none.
#[test]
fn the_clients_sprint_into_a_wall_starts_and_stops() {
    for (rules, cancelled) in [(acacia_physics::Rules::Client, true), (acacia_physics::Rules::LinuxBds, false)] {
        let mut w = flat();
        w.fill(Some(TestBlock::Stone), [-2, 0, 2], [2, 1, 2]);
        let mut st = standing(&w);
        st.rules = rules;
        for _ in 0..8 {
            tick(&mut st, &SPRINT, &w);
        }
        assert!(st.pos[2] > 1.69, "at the wall: {:?}", st.pos);
        tick(&mut st, &SPRINT, &w);
        assert!(!st.sprinting);
        assert_eq!(st.sprint_start_cancelled, cancelled, "{rules:?}");
    }
}

/// The client stands on an end portal 0.25 up (recorded: walking into the portal at y 11 it lands at
/// feet 11.25 and stands there until the dimension changes); strict BDS lets the player fall through.
#[test]
fn the_client_stands_on_an_end_portal() {
    for (rules, feet) in [(acacia_physics::Rules::Client, 11.25), (acacia_physics::Rules::LinuxBds, 10.0)] {
        let mut w = TestWorld::new();
        w.fill(Some(TestBlock::Stone), [-2, 9, -2], [2, 9, 2]);
        w.fill(Some(TestBlock::EndPortal), [-2, 11, -2], [2, 11, 2]);
        let mut st = PlayerState::new([0.5, 12.0, 0.5]);
        st.rules = rules;
        for _ in 0..20 {
            tick(&mut st, &IDLE, &w);
        }
        assert_eq!(st.pos[1], feet, "{rules:?}");
        assert!(st.on_ground);
    }
}

/// A column of rising bubbles in the cells x 5, z 0, y 0..=20, over the floor of `flat()`, as the registry gives it:
/// water carrying the push.
struct Bubbles(TestWorld);

impl acacia_physics::WorldView for Bubbles {
    fn block_collisions(&self, pos: acacia_physics::BlockPos, out: &mut Vec<acacia_physics::Aabb>) {
        self.0.block_collisions(pos, out);
    }

    fn block(&self, pos: acacia_physics::BlockPos) -> acacia_physics::BlockPhysics {
        if pos[0] == 5 && pos[2] == 0 && (0..=20).contains(&pos[1]) {
            let column = acacia_physics::BubbleColumn { downward: false, surface: Some(false) };
            let water = acacia_physics::Liquid { kind: acacia_physics::LiquidKind::Water, depth: 8, falling: false };
            return acacia_physics::BlockPhysics { bubble_column: Some(column), ..acacia_physics::BlockPhysics::liquid(water) };
        }
        self.0.block(pos)
    }
}

/// To the client a bubble column is no water: rising in one travels as in air, each column cell of the box adding
/// 0.06 (recorded client inputs, 1.26.51.1: from feet 5.12 at 0.1592 it reports
/// (0.1592 - 0.08) * 0.98 + 3 * 0.06 = 0.25761598, to the bit). Strict BDS swims in it.
#[test]
fn the_client_rises_in_a_bubble_column_as_in_air() {
    let w = Bubbles(flat());
    let mut st = PlayerState::new([5.5, 5.12, 0.5]);
    st.rules = acacia_physics::Rules::Client;
    st.vel = [0.0, 0.1592, 0.0];
    let out = tick(&mut st, &IDLE, &w);
    assert_eq!(out.position[1], 5.2792);
    assert_eq!(out.delta[1], 0.257_615_98);
}

/// The client descends through scaffolding on the sneak key from standing on top of it, 0.15 a tick, and the tick's
/// drag still applies (recorded: eye 21.62 to 21.47 on the sneak's first tick, delta -0.147).
/// Strict BDS leaves a sneaker on the ground to its ordinary gravity and skips the drag.
#[test]
fn the_client_descends_scaffolding_from_its_top() {
    let mut w = TestWorld::new();
    w.fill(Some(TestBlock::Stone), [-2, -1, -2], [2, -1, 2]);
    w.fill(Some(TestBlock::Scaffolding), [0, 0, 0], [0, 19, 0]);
    // (the test world's scaffolding has no top: the player stands in the column, on the ground as on its top)
    let mut st = PlayerState::new([0.5, 15.0, 0.5]);
    st.rules = acacia_physics::Rules::Client;
    st.on_ground = true;
    let sneak = Input { sneak: true, want_down: true, ..IDLE };
    let out = tick(&mut st, &sneak, &w);
    assert_eq!(out.position[1], 14.85);
    assert_eq!(out.delta[1], -0.15 * 0.98);
}

/// The client's glide, operation for operation (recorded: from delta (0.00015997015,
/// -0.29395995, 1.6675423) at pitch 8.370514 it reports (0.00016100785, -0.27868694, 1.6783593), to the bit).
#[test]
fn the_clients_glide() {
    let w = flat();
    let (mut st, glide) = gliding(&w, 100.0, 8.370_514);
    st.rules = acacia_physics::Rules::Client;
    st.vel = [0.000_159_970_15, -0.293_959_95, 1.667_542_3];
    tick(&mut st, &Input { yaw: -0.000_015_258_789, ..glide }, &w);
    assert_eq!(st.vel, [0.000_161_007_85, -0.278_686_94, 1.678_359_3]);
}

/// The client does not freeze by itself in powder snow: the server's movement attribute carries the slowdown
/// (recorded: walking in at the attribute's speed). acacia's BDS rule steps a freeze of its own.
#[test]
fn the_client_freezes_by_the_servers_attribute_only() {
    for (rules, frozen) in [(acacia_physics::Rules::Client, false), (acacia_physics::Rules::LinuxBds, true)] {
        let mut w = flat();
        w.fill(Some(TestBlock::PowderSnow), [0, 0, 0], [0, 1, 0]);
        let mut st = PlayerState::new([0.5, 0.0, 0.5]);
        st.rules = rules;
        st.on_ground = true;
        for _ in 0..20 {
            tick(&mut st, &IDLE, &w);
        }
        assert_eq!(st.freeze > 0.0, frozen, "{rules:?}");
    }
}

/// Depth Strider's water speed in the client's f32 order, `speed + ((walk - speed) * level) / 3` (recorded: acacia's
/// `(walk - speed) * (level / 3)` moved an ulp apart): from rest on
/// the floor of still water at level 2, a tick forward pushes 0.98 times that speed, then the drag (level 3 gives the
/// same float either way).
#[test]
fn the_clients_depth_strider_speed() {
    let water = acacia_physics::Liquid { kind: acacia_physics::LiquidKind::Water, depth: 8, falling: false };
    let mut w = flat();
    w.fill(Some(TestBlock::Liquid(water)), [-4, 0, -4], [4, 2, 4]);
    let mut st = PlayerState::new([0.5, 0.0, 0.5]);
    st.rules = acacia_physics::Rules::Client;
    st.on_ground = true;
    st.equipment.depth_strider = 2;
    tick(&mut st, &IDLE, &w);
    let walk = Input { move_vector: [0.0, 1.0], ..IDLE };
    tick(&mut st, &walk, &w);
    let speed = 0.02f32 + ((0.1f32 - 0.02) * 2.0) / 3.0;
    let drag = (acacia_physics::constants::DEFAULT_GROUND_DRAG - acacia_physics::constants::WATER_DRAG) * (2.0 / 3.0)
        + acacia_physics::constants::WATER_DRAG;
    assert_eq!(st.vel[2], (0.98 * speed) * drag);
}

/// A world of still water with a dolphin's box in it.
struct DolphinWater(TestWorld, acacia_physics::Aabb);

impl acacia_physics::WorldView for DolphinWater {
    fn block_collisions(&self, pos: acacia_physics::BlockPos, out: &mut Vec<acacia_physics::Aabb>) {
        self.0.block_collisions(pos, out);
    }

    fn block(&self, pos: acacia_physics::BlockPos) -> acacia_physics::BlockPhysics {
        self.0.block(pos)
    }

    fn dolphins_near(&self, area: &acacia_physics::Aabb) -> bool {
        self.1.intersects(area)
    }
}

/// The client looks for dolphins every 60 ticks of swimming, 5 blocks around its box; one found gives a 60-tick boost
/// that doubles the swim speed (recorded: the swim speeds up on its look's tick).
#[test]
fn the_client_finds_a_dolphin_every_sixty_ticks_of_swimming() {
    let water = acacia_physics::Liquid { kind: acacia_physics::LiquidKind::Water, depth: 8, falling: false };
    let mut w = flat();
    w.fill(Some(TestBlock::Liquid(water)), [-16, 0, -16], [16, 8, 16]);
    let dolphin = acacia_physics::Aabb::new(4.0, 2.0, 0.0, 4.9, 2.6, 0.9);
    let w = DolphinWater(w, dolphin);
    let mut st = PlayerState::new([0.5, 2.0, 0.5]);
    st.rules = acacia_physics::Rules::Client;
    st.swimming = true;
    st.dolphin_scan_ticks = 3;
    let swim = Input { swim: true, sprint: true, move_vector: [0.0, 1.0], ..IDLE };
    tick(&mut st, &swim, &w);
    tick(&mut st, &swim, &w);
    assert_eq!(st.dolphin_boost_ticks, 0, "not looked yet");
    tick(&mut st, &swim, &w);
    assert_eq!((st.dolphin_scan_ticks, st.dolphin_boost_ticks, st.swim_speed_multiplier), (60, 59, 2.0));
}

/// The client's auto jump: walking at a block one high, the look ahead asks for a jump, held on the next tick
/// (recorded: Jumping and StartJumping with only Up held). Off, or under the BDS rules, it walks into it.
#[test]
fn the_clients_auto_jump_climbs_a_block() {
    let mut w = flat();
    w.fill(Some(TestBlock::Stone), [-2, 0, 3], [2, 0, 3]);
    let walk = Input { move_vector: [0.0, 1.0], ..IDLE };
    for (rules, on, jumps) in [
        (acacia_physics::Rules::Client, true, true),
        (acacia_physics::Rules::Client, false, false),
        (acacia_physics::Rules::LinuxBds, true, false),
    ] {
        let mut st = standing(&w);
        st.rules = rules;
        st.auto_jump = on;
        let auto = (0..40).map(|_| tick(&mut st, &walk, &w)).find(|out| out.auto_jumping);
        assert_eq!(auto.is_some_and(|out| out.jumped), jumps, "{rules:?} auto jump {on}");
    }
}

/// The client's teleport tick skips the travel and the move but not the blocks the player is in: teleported into a
/// rising bubble column, its two cells push at once (recorded: delta 0.12 with HandledTeleport).
#[test]
fn the_clients_teleport_tick_takes_a_bubble_columns_push() {
    let w = Bubbles(flat());
    let mut st = standing(&flat());
    st.rules = acacia_physics::Rules::Client;
    st.queue_teleport([5.5, 5.0, 0.5]);
    let out = tick(&mut st, &IDLE, &w);
    assert!(out.teleported);
    assert_eq!((out.position[1], out.delta[1]), (5.0, 0.12));
}

/// The client's position is its box's centre, also on an axis the box did not move along: placed at x -0.082, its
/// box (x ± 0.3) centres an ulp off, -0.08200001 (recorded client inputs). acacia's BDS rule keeps
/// the position on an axis that did not move.
#[test]
fn the_clients_position_is_its_boxs_centre() {
    for (rules, x) in [(acacia_physics::Rules::Client, -0.082_000_01), (acacia_physics::Rules::LinuxBds, -0.082)] {
        let w = flat();
        let mut st = standing(&w);
        st.rules = rules;
        st.queue_teleport([-0.082, 0.0, 0.5]);
        tick(&mut st, &IDLE, &w);
        tick(&mut st, &IDLE, &w);
        assert_eq!(st.pos[0], x, "{rules:?}");
    }
}

/// On a ladder the client holds on by the sneak key, not the sneak: released where a ceiling keeps the sneak pose,
/// it falls at once (recorded client inputs). BDS holds on while the pose sneaks.
#[test]
fn the_client_holds_a_ladder_by_the_sneak_key() {
    for (rules, falls) in [(acacia_physics::Rules::Client, true), (acacia_physics::Rules::LinuxBds, false)] {
        let mut w = flat();
        w.fill(Some(TestBlock::Ladder), [0, 0, 0], [0, 2, 0]);
        w.fill(Some(TestBlock::Stone), [-1, 3, -1], [1, 3, 1]);
        let mut st = PlayerState::new([0.5, 1.4, 0.5]);
        st.rules = rules;
        st.sneaking = true;
        st.size[1] = st.sneaking_height;
        st.vel = [0.0, -0.1, 0.0];
        tick(&mut st, &IDLE, &w);
        assert!(st.sneaking, "{rules:?}: no room to stand");
        assert_eq!(st.vel[1] < -0.1, falls, "{rules:?}: {}", st.vel[1]);
    }
}

/// A Riptide trident released in water launches the client along its look at (level + 1) * 0.75 and spins it in the
/// horizontal pose until it lands, hits a wall or runs 19 ticks (recorded:
/// StartSpinAttack, then StopSpinAttack on landing).
#[test]
fn the_clients_riptide_spin() {
    let water = acacia_physics::Liquid { kind: acacia_physics::LiquidKind::Water, depth: 8, falling: false };
    let mut w = flat();
    w.fill(Some(TestBlock::Liquid(water)), [-16, 0, -16], [16, 3, 16]);
    let mut st = PlayerState::new([0.5, 1.0, 0.5]);
    st.rules = acacia_physics::Rules::Client;
    tick(&mut st, &IDLE, &w);
    st.riptide_launch = 3;
    let up = Input { pitch: -90.0, ..IDLE };
    let out = tick(&mut st, &up, &w);
    assert_eq!(out.spin, (true, false));
    assert!(st.spinning && out.delta[1] > 1.5, "{:?}", out.delta);
    assert!((st.bounding_box().max[1] - st.bounding_box().min[1] - 0.6).abs() < 1e-6, "the horizontal pose");
    let ends = (0..30).map(|_| tick(&mut st, &up, &w)).position(|out| out.spin.1);
    assert!(ends.is_some() && !st.spinning);
}

/// The client's crawl slows the move before the sprint's gate, so crawling with the sprint key starts no sprint
/// (recorded: 0.3 of a move, no StartSprinting); and the client crawls only where crawling fits: inside a
/// block where nothing fits, the pose stays.
#[test]
fn the_clients_crawl_gates_the_sprint_and_needs_room() {
    let mut w = flat();
    w.fill(Some(TestBlock::Stone), [-2, 1, -2], [2, 1, 6]);
    let mut st = standing(&w);
    st.rules = acacia_physics::Rules::Client;
    tick(&mut st, &IDLE, &w);
    assert!(st.crawling, "a block a metre up");
    for _ in 0..3 {
        tick(&mut st, &SPRINT, &w);
        assert!(!st.sprinting, "a crawl's slowed move starts no sprint");
    }
    // Inside a solid block nothing fits: the standing pose stays.
    let mut solid = flat();
    solid.fill(Some(TestBlock::Stone), [-2, 0, -2], [2, 2, 2]);
    let mut st = PlayerState::new([0.5, 0.2, 0.5]);
    st.rules = acacia_physics::Rules::Client;
    tick(&mut st, &IDLE, &solid);
    assert!(!st.crawling);
}

/// The client's sprint boost is its own state: a sprint's start and stop set it, and a server movement attribute
/// sets it to whether the server's value is boosted, sprinting or not (recorded: a crawl and a Soul Speed walk
/// go unboosted on an unboosted attribute while sprinting). BDS's rule
/// boosts while sprinting.
#[test]
fn the_clients_sprint_boost_follows_the_servers_attribute() {
    let w = flat();
    for (rules, boosted) in [(acacia_physics::Rules::Client, false), (acacia_physics::Rules::LinuxBds, true)] {
        let mut st = standing(&w);
        st.rules = rules;
        tick(&mut st, &SPRINT, &w);
        assert!(st.sprinting);
        st.set_server_sprint_boost(false);
        assert_eq!(st.movement_speed > 0.11, boosted, "{rules:?}: {}", st.movement_speed);
    }
}

/// The client decides the sprint before the swim: a swimmer's sprint ends only out of water, so a swim the released
/// sprint key ends keeps the sprint that tick and stops it on the next (recorded:
/// StopSwimming, then StopSprinting). BDS's rule ends both together.
#[test]
fn the_clients_swim_ends_before_its_sprint() {
    let water = acacia_physics::Liquid { kind: acacia_physics::LiquidKind::Water, depth: 8, falling: false };
    for (rules, sprint_after) in [(acacia_physics::Rules::Client, true), (acacia_physics::Rules::LinuxBds, false)] {
        let mut w = flat();
        w.fill(Some(TestBlock::Liquid(water)), [-16, 0, -16], [16, 4, 16]);
        let mut st = PlayerState::new([0.5, 1.0, 0.5]);
        st.rules = rules;
        let swim = Input { swim: true, ..SPRINT };
        for _ in 0..5 {
            tick(&mut st, &swim, &w);
        }
        assert!(st.swimming && st.sprinting, "{rules:?}");
        tick(&mut st, &IDLE, &w);
        assert!(!st.swimming, "{rules:?}");
        assert_eq!(st.sprinting, sprint_after, "{rules:?}");
        tick(&mut st, &IDLE, &w);
        assert!(!st.sprinting, "{rules:?}");
    }
}

/// A rider stepping off a vehicle stands 0.001 above the floor with its box rebuilt: its next tick takes the land's
/// gravity without moving and reports no collision, then it lands (recorded client inputs).
#[test]
fn a_rebuilt_box_moves_nothing_on_its_first_tick() {
    let w = flat();
    let mut st = PlayerState::new([0.5, 0.001, 0.5]);
    st.rules = acacia_physics::Rules::Client;
    st.on_ground = true;
    st.skip_move = true;
    let out = tick(&mut st, &IDLE, &w);
    assert_eq!((out.position[1], out.delta[1], out.vertical_collision), (0.001, -0.0784, false));
    let out = tick(&mut st, &IDLE, &w);
    assert_eq!((out.position[1], out.delta[1], out.vertical_collision), (0.0, -0.0784, true));
}

/// The client steers a horse toward its rider's yaw with its own lerp and wrap, and pitches it to half the rider's
/// pitch wrapped (recorded: 14.933838 for a rider at 29.867691, where the plain
/// half is 14.9338455).
#[test]
fn the_clients_horse_steer() {
    let w = flat();
    let mut horse = acacia_physics::horse([0.5, 0.0, 0.5], 0.0, 0.1125);
    horse.rules = acacia_physics::Rules::Client;
    let mut jump = acacia_physics::HorseJump::new(0.7);
    let rider = acacia_physics::RiderInput { move_vector: [0.0, 0.0], yaw: -0.005_508_423, pitch: 29.867_691, jump: false };
    acacia_physics::horse_tick(&mut horse, &mut jump, &rider, &w);
    assert_eq!(horse.pitch, 14.933_838);
}

/// The client installs a teleport's position before the tick decides its pose: teleported out of a crawl into the
/// open, it stops crawling on the teleport's tick; into a tunnel, it keeps crawling (recorded client inputs).
#[test]
fn the_clients_teleport_decides_the_pose_where_it_lands() {
    let mut w = flat();
    w.fill(Some(TestBlock::Stone), [-2, 1, -2], [2, 1, 2]);
    let mut st = standing(&w);
    st.rules = acacia_physics::Rules::Client;
    tick(&mut st, &IDLE, &w);
    assert!(st.crawling, "under the low ceiling");
    st.queue_teleport([10.5, 0.0, 10.5]);
    let out = tick(&mut st, &IDLE, &w);
    assert!(out.teleported && !st.crawling, "stood up where the teleport put it, on its tick");
}

/// The client sweeps a move longer than 16 scaled down to 16 and keeps the velocity itself on the axes nothing
/// blocks (recorded client inputs: a correction's delta (17.03, -1.55, -10.40)
/// moves the player 16 and leaves the delta 0.91 of it); the BDS rules move the whole way.
#[test]
fn the_clients_move_is_clamped_to_16_long() {
    let w = TestWorld::new();
    let vel = [17.025_581f32, -1.551_795_1, -10.399_853];
    let length = (vel[1] * vel[1] + vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    for (rules, moved) in [(acacia_physics::Rules::Client, vel.map(|v| v / length * 16.0)), (acacia_physics::Rules::LinuxBds, vel)] {
        let mut st = PlayerState::new([0.5, 100.0, 0.5]);
        st.rules = rules;
        st.vel = vel;
        let before = st.pos;
        tick(&mut st, &IDLE, &w);
        let dx = st.pos[0] - before[0];
        assert!((dx - moved[0]).abs() < 1e-4, "{rules:?}: moved {dx}, expected {}", moved[0]);
        assert_eq!(st.vel[0], vel[0] * 0.91, "{rules:?}");
    }
}
