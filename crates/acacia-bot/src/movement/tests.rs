use acacia_client::proto::packets::{ChangeDimension, CorrectPlayerMovePrediction, CorrectPlayerMovePredictionPredictionType};
use acacia_client::proto::types::{Vec2f, Vec3f};
use acacia_client::proto::RawPacket;

use super::*;
use crate::state::Me;
use crate::state::queries::test_support::raw;

const ME: Me = Me { runtime_entity_id: 1, unique_entity_id: -1 };

fn correction(prediction_type: CorrectPlayerMovePredictionPredictionType, y: f32) -> RawPacket {
    raw(&CorrectPlayerMovePrediction {
        prediction_type,
        position: Vec3f { x: 0.5, y, z: 0.5 },
        delta: Vec3f { x: 0.0, y: 0.0, z: 0.0 },
        rotation: Vec2f { x: 0.0, z: 0.0 },
        angular_velocity: None,
        on_ground: true,
        tick: 0,
    })
}

#[test]
fn vehicle_corrections_do_not_move_the_player() {
    let mut m = Movement::new();
    m.start([0.5, -60.0, 0.5], 0.0, 0.0);
    // BDS corrects a driven boat with its own position; as a player position it is 1.62 too low.
    m.apply(&correction(CorrectPlayerMovePredictionPredictionType::Vehicle, -59.625), &ME).unwrap();
    assert_eq!(m.position(), Some([0.5, -60.0, 0.5]));
    m.apply(&correction(CorrectPlayerMovePredictionPredictionType::Player, -57.0), &ME).unwrap();
    assert_eq!(m.position().map(|p| p[1]), Some(-57.0 - EYE_HEIGHT));
}

/// Sprinting state after sprinting forward with the key, then releasing the key for 10 ticks with forward held.
fn sprinting_after_key_release(mouse_input: bool) -> bool {
    use acacia_physics::test_world::{TestBlock, TestWorld};
    let mut world = TestWorld::new();
    world.fill(Some(TestBlock::Stone), [-5, 63, -5], [5, 63, 100]);
    let mut m = Movement::new();
    m.mouse_input = mouse_input;
    m.start([0.5, 64.0, 0.5], 0.0, 0.0);
    m.controls = Controls { forward: 1.0, sprint: true, ..Controls::default() };
    for _ in 0..10 {
        m.tick(&world);
    }
    assert!(m.sprinting());
    m.controls.sprint = false;
    for _ in 0..10 {
        m.tick(&world);
    }
    m.sprinting()
}

#[test]
fn a_keyboard_sprint_outlasts_its_key_and_a_touch_one_does_not() {
    assert!(sprinting_after_key_release(true));
    assert!(!sprinting_after_key_release(false));
}

#[test]
fn a_dimension_change_stops_the_simulation_until_it_starts_again_standing() {
    let world = acacia_physics::test_world::TestWorld::new();
    let mut m = Movement::new();
    m.start([0.5, -60.0, 0.5], 0.0, 0.0);
    let before = m.tick(&world).unwrap().tick;
    let change = ChangeDimension { dimension: 1, position: Vec3f { x: 30.5, y: 70.0, z: 30.5 }, respawn: false, loading_screen_id: Some(0) };
    m.apply(&raw(&change), &ME).unwrap();
    assert!(!m.is_started() && m.tick(&world).is_none(), "no input from the dimension left");
    // A correction for the old dimension's last inputs must not move the next simulation.
    m.apply(&correction(CorrectPlayerMovePredictionPredictionType::Player, -57.0), &ME).unwrap();
    m.start([30.5, 70.0, 30.5], 0.0, 0.0);
    assert!(m.on_ground(), "BDS carries the standing state over");
    let input = m.tick(&world).unwrap();
    assert_eq!(input.tick, before + 1, "the input tick count goes on");
    // In mid-air the first input falls one tick of gravity, as the server's does.
    let (y, fall) = (input.position.y - EYE_HEIGHT, input.delta.y);
    assert!((y - 69.9216).abs() < 1e-4 && (fall + 0.155232).abs() < 1e-6, "feet {y}, delta {fall}");
}

fn sprints_after(setup: impl FnOnce(&mut Movement)) -> bool {
    use acacia_physics::test_world::{TestBlock, TestWorld};
    let mut world = TestWorld::new();
    world.fill(Some(TestBlock::Stone), [-5, 63, -5], [5, 63, 100]);
    let mut m = Movement::new();
    m.start([0.5, 64.0, 0.5], 0.0, 0.0);
    setup(&mut m);
    m.controls = Controls { forward: 1.0, sprint: true, ..Controls::default() };
    for _ in 0..3 {
        m.tick(&world);
    }
    m.sprinting()
}

/// The hunger attribute reaches the simulation, which does not sprint at 6 or less (the vanilla client's limit).
#[test]
fn a_hungry_player_does_not_sprint() {
    let hungry = |food| move |m: &mut Movement| {
        let player = crate::state::PlayerState { hunger: food, ..crate::state::PlayerState::default() };
        m.set_abilities(&player);
    };
    assert!(sprints_after(hungry(7.0)));
    assert!(!sprints_after(hungry(6.0)));
}

/// A blindness effect on us reaches the simulation and blocks a sprint start.
#[test]
fn a_blind_player_does_not_start_sprinting() {
    use acacia_client::proto::packets::{MobEffect, MobEffectEventId};
    let blind = |m: &mut Movement| {
        let effect = MobEffect {
            runtime_entity_id: ME.runtime_entity_id,
            event_id: MobEffectEventId::Add,
            effect_id: 15,
            amplifier: 0,
            particles: true,
            duration: 200,
            tick: 0,
            ambient: false,
        };
        m.apply(&raw(&effect), &ME).unwrap();
    };
    assert!(sprints_after(|_| {}));
    assert!(!sprints_after(blind));
}

/// Input flags go out ascending by id, as the vanilla client sends them (recorded client inputs, 1.26.51.1:
/// [10, 48, 50] for Up, BlockBreakingDelayEnabled, VerticalCollision), so an input can match its bytes.
#[test]
fn input_flags_go_out_in_the_clients_order() {
    use acacia_physics::test_world::{TestBlock, TestWorld};
    let mut world = TestWorld::new();
    world.fill(Some(TestBlock::Stone), [-5, 63, -5], [5, 63, 100]);
    let mut m = Movement::new();
    m.start([0.5, 64.0, 0.5], 0.0, 0.0);
    m.controls = Controls { forward: 1.0, sprint: true, jump: true, ..Controls::default() };
    for _ in 0..4 {
        let input = m.tick(&world).unwrap();
        let ids: Vec<i64> = input.input_data.iter().map(|f| f.to_raw()).collect();
        assert!(ids.len() > 2 && ids.is_sorted(), "{ids:?}");
    }
}

fn move_player(mode: acacia_client::proto::packets::MovePlayerMode, z: f32) -> RawPacket {
    use acacia_client::proto::packets::{MovePlayer, MovePlayerMode, MovePlayerTeleport, MovePlayerTeleportCause};
    let teleport = (mode == MovePlayerMode::Teleport).then(|| MovePlayerTeleport { cause: MovePlayerTeleportCause::UnknownValue, source_entity_type: acacia_client::proto::types::LegacyEntityType::from_raw(0) });
    raw(&MovePlayer {
        runtime_id: ME.runtime_entity_id as u32,
        position: Vec3f { x: 0.5, y: 64.0 + EYE_HEIGHT, z },
        pitch: 10.0,
        yaw: 90.0,
        head_yaw: 90.0,
        mode,
        on_ground: true,
        ridden_runtime_id: 0,
        teleport,
        tick: 0,
    })
}

/// Only a teleport-mode MovePlayer is acknowledged (HandledTeleport): in every 1.26.51.1 recording of the client
/// it acknowledges mode 2 and never the mode-1 moves of a dimension's loading.
#[test]
fn only_a_teleport_move_is_acknowledged() {
    use acacia_client::proto::packets::MovePlayerMode;
    use acacia_client::proto::types::InputData;
    use acacia_physics::test_world::{TestBlock, TestWorld};
    let mut world = TestWorld::new();
    world.fill(Some(TestBlock::Stone), [-5, 63, -5], [5, 63, 20]);
    for (mode, acked) in [(MovePlayerMode::Teleport, true), (MovePlayerMode::Reset, false), (MovePlayerMode::Normal, false)] {
        // Before movement starts (a dimension loading) and while it runs.
        let mut m = Movement::new();
        m.apply(&move_player(mode, 5.5), &ME).unwrap();
        m.start([0.5, 64.0, 5.5], 0.0, 0.0);
        let first = m.tick(&world).unwrap();
        assert_eq!(first.input_data.contains(&InputData::HandledTeleport), acked, "{mode:?} before the start");
        m.apply(&move_player(mode, 9.5), &ME).unwrap();
        let next = m.tick(&world).unwrap();
        assert_eq!(next.input_data.contains(&InputData::HandledTeleport), acked, "{mode:?} while moving");
        assert_eq!(next.position.z, 9.5, "{mode:?} places the player");
    }
}

/// A rotation-mode MovePlayer turns the player and leaves it where it is.
#[test]
fn a_rotation_move_only_turns() {
    use acacia_client::proto::packets::MovePlayerMode;
    use acacia_physics::test_world::{TestBlock, TestWorld};
    let mut world = TestWorld::new();
    world.fill(Some(TestBlock::Stone), [-5, 63, -5], [5, 63, 20]);
    let mut m = Movement::new();
    m.start([0.5, 64.0, 0.5], 0.0, 0.0);
    m.tick(&world);
    m.apply(&move_player(MovePlayerMode::Rotation, 9.5), &ME).unwrap();
    let input = m.tick(&world).unwrap();
    assert_eq!((input.position.z, input.yaw, input.pitch), (0.5, 90.0, 10.0));
}

fn gliding_movement() -> Movement {
    let mut m = Movement::new();
    m.start([0.5, 100.0, 0.5], 0.0, 0.0);
    m.physics.as_mut().unwrap().gliding = true;
    m
}

/// A firework the client uses while gliding boosts 10 ticks until the server says (a duration of 20 counted down
/// two a tick), and does not cut short a longer boost already running.
#[test]
fn a_predicted_glide_boost_is_ten_ticks_and_never_shortens_one() {
    let mut m = gliding_movement();
    m.predict_glide_boost();
    assert_eq!(m.physics.as_ref().unwrap().glide_boost_ticks, 10);
    m.physics.as_mut().unwrap().glide_boost_ticks = 25;
    m.predict_glide_boost();
    assert_eq!(m.physics.as_ref().unwrap().glide_boost_ticks, 25);
}

/// The server's glide boost lasts half its duration, rounded up: the client counts it down two a tick and boosts
/// while any is left.
#[test]
fn a_server_glide_boost_lasts_half_its_duration_rounded_up() {
    use acacia_client::proto::packets::MovementEffect;
    use acacia_client::proto::types::MovementEffectType;
    for (duration, ticks) in [(44, 22), (45, 23)] {
        let mut m = gliding_movement();
        let effect = MovementEffect { runtime_id: ME.runtime_entity_id, effect_type: MovementEffectType::GLIDEBOOST, effect_duration: duration, tick: 0 };
        m.apply(&raw(&effect), &ME).unwrap();
        assert_eq!(m.physics.as_ref().unwrap().glide_boost_ticks, ticks, "duration {duration}");
    }
}

/// The diagonal flags are the touch D-pad's: a keyboard client (input mode Mouse) walking W+A sends Up and Left
/// alone (recorded client inputs, 1.26.51.1), a touch one UpLeft too.
#[test]
fn only_touch_input_reports_the_diagonal_flags() {
    use acacia_client::proto::types::InputData as F;
    let world = acacia_physics::test_world::TestWorld::new();
    for (mode, diagonal) in [(PlayerAuthInputInputMode::Mouse, false), (PlayerAuthInputInputMode::Touch, true)] {
        let mut m = Movement::new();
        m.input_mode = mode;
        m.start([0.5, -60.0, 0.5], 0.0, 0.0);
        m.controls = Controls { forward: 1.0, strafe: 1.0, ..Controls::default() };
        let p = m.tick(&world).unwrap();
        assert!(p.input_data.contains(&F::Up) && p.input_data.contains(&F::Left));
        assert_eq!(p.input_data.contains(&F::UpLeft), diagonal, "{mode:?}");
        assert_eq!(p.input_mode, mode);
    }
}

/// Following the client, a teleport is installed on the next tick whatever tick the server stamped it with: that
/// tick reports it handled with delta 0 and the collision flags of the move before, and a correction stamped before
/// it is refused (recorded client inputs: every teleport; a correction for the tick
/// before its teleport).
#[test]
fn the_clients_teleport_holds_its_tick_and_refuses_older_corrections() {
    use acacia_client::proto::packets::{MovePlayer, MovePlayerMode, MovePlayerTeleport, MovePlayerTeleportCause};
    use acacia_client::proto::types::InputData;
    use acacia_physics::test_world::{TestBlock, TestWorld};
    let mut world = TestWorld::new();
    world.fill(Some(TestBlock::Stone), [-5, 63, -5], [5, 63, 20]);
    let mut m = Movement::new();
    m.rules = Rules::Client;
    m.start([0.5, 64.0, 0.5], 0.0, 0.0);
    let mut last = 0;
    for _ in 0..5 {
        last = m.tick(&world).unwrap().tick;
    }
    let teleport = MovePlayer {
        runtime_id: ME.runtime_entity_id as u32,
        position: Vec3f { x: 0.5, y: 64.0 + EYE_HEIGHT, z: 9.5 },
        pitch: 0.0,
        yaw: 0.0,
        head_yaw: 0.0,
        mode: MovePlayerMode::Teleport,
        on_ground: true,
        ridden_runtime_id: 0,
        teleport: Some(MovePlayerTeleport { cause: MovePlayerTeleportCause::UnknownValue, source_entity_type: acacia_client::proto::types::LegacyEntityType::from_raw(0) }),
        tick: last - 2,
    };
    m.apply(&raw(&teleport), &ME).unwrap();
    let late = CorrectPlayerMovePrediction { tick: last - 1, ..match correction(CorrectPlayerMovePredictionPredictionType::Player, 70.0).decode() {
        Ok(c) => c,
        Err(e) => panic!("{e}"),
    } };
    m.apply(&raw(&late), &ME).unwrap();
    let input = m.tick(&world).unwrap();
    assert!(input.input_data.contains(&InputData::HandledTeleport));
    assert!(input.input_data.contains(&InputData::VerticalCollision), "the move before stood on the floor");
    assert_eq!((input.delta.x, input.delta.y, input.delta.z), (0.0, 0.0, 0.0));
    assert_eq!((input.position.y, input.position.z), (64.0 + EYE_HEIGHT, 9.5));
    let next = m.tick(&world).unwrap();
    assert_eq!((next.position.y, next.position.z), (64.0 + EYE_HEIGHT, 9.5), "the older correction is refused");
}

/// A keyboard client's Sprinting flag is its sprint key, held or not sprinting (recorded: under Blindness the
/// client walks with SprintDown and Sprinting and no sprint); a touch player's is the sprint itself.
#[test]
fn a_keyboard_reports_its_sprint_key_as_sprinting() {
    use acacia_client::proto::types::InputData as F;
    use acacia_physics::test_world::{TestBlock, TestWorld};
    let mut world = TestWorld::new();
    world.fill(Some(TestBlock::Stone), [-5, 63, -5], [5, 63, 5]);
    for (mode, flagged) in [(PlayerAuthInputInputMode::Mouse, true), (PlayerAuthInputInputMode::Touch, false)] {
        let mut m = Movement::new();
        m.input_mode = mode;
        m.start([0.5, 64.0, 0.5], 0.0, 0.0);
        // The key held standing still: no sprint starts.
        m.controls = Controls { sprint: true, ..Controls::default() };
        let p = m.tick(&world).unwrap();
        assert!(!m.sprinting());
        assert!(p.input_data.contains(&F::SprintDown));
        assert_eq!(p.input_data.contains(&F::Sprinting), flagged, "{mode:?}");
    }
}

/// Following the client, a dimension's loading holds the player where the change put it, an input a tick with delta 0
/// and the collision flags of its last move; a move meanwhile places it unacknowledged (recorded, the Nether:
/// held at the change's position, then at the spawn's MovePlayer, VerticalCollision throughout, until the client
/// acknowledged the change and left its loading screen).
#[test]
fn the_clients_dimension_loading_holds_the_player() {
    use acacia_client::proto::types::InputData;
    use acacia_physics::test_world::{TestBlock, TestWorld};
    let mut world = TestWorld::new();
    world.fill(Some(TestBlock::Stone), [-5, 63, -5], [5, 63, 5]);
    let mut m = Movement::new();
    m.rules = Rules::Client;
    m.start([0.5, 64.0, 0.5], 0.0, 0.0);
    m.tick(&world);
    assert!(m.tick(&world).unwrap().input_data.contains(&InputData::VerticalCollision));
    let change = ChangeDimension { dimension: 1, position: Vec3f { x: 30.5, y: 70.0, z: 30.5 }, respawn: false, loading_screen_id: Some(0) };
    m.apply(&raw(&change), &ME).unwrap();
    assert!(m.is_loading() && !m.is_started());
    let held = m.loading_input().unwrap();
    assert_eq!((held.position.x, held.position.y, held.position.z), (30.5, 70.0 + EYE_HEIGHT, 30.5));
    assert_eq!((held.delta.x, held.delta.y, held.delta.z), (0.0, 0.0, 0.0));
    assert!(held.input_data.contains(&InputData::VerticalCollision), "the last move's flags");
    m.apply(&move_player(acacia_client::proto::packets::MovePlayerMode::Teleport, 9.5), &ME).unwrap();
    let moved = m.loading_input().unwrap();
    assert_eq!(moved.position.z, 9.5);
    assert!(!moved.input_data.contains(&InputData::HandledTeleport), "no ack while loading");
    m.end_loading();
    assert!(m.loading_input().is_none());
}

/// Following the client, the game's start holds the player as a dimension's loading does, where the spawn's
/// respawn places it and with no collision flags, until the client leaves its loading screen (recorded: every
/// session's first inputs, delta 0, at the respawn's position, not StartGame's).
#[test]
fn the_clients_spawn_holds_the_player_at_the_respawn() {
    use acacia_client::proto::packets::{Respawn, StartGame};
    use acacia_client::proto::types::InputData;
    let mut start: StartGame = crate::state::queries::test_support::fixtures::<StartGame>()[0].decode().unwrap();
    start.player_position = Vec3f { x: 0.5, y: 13.0 + EYE_HEIGHT, z: 10.5 };
    let mut m = Movement::new();
    m.rules = Rules::Client;
    m.apply(&raw(&start), &ME).unwrap();
    m.apply(&raw(&Respawn { position: Vec3f { x: 0.5, y: 12.0 + EYE_HEIGHT, z: 10.5 }, state: 1, runtime_entity_id: 1 }), &ME).unwrap();
    let held = m.loading_input().unwrap();
    assert_eq!((held.position.y, held.delta.y), (12.0 + EYE_HEIGHT, 0.0));
    assert!(!held.input_data.contains(&InputData::VerticalCollision));
}

/// Soul Speed's boost arrives as an addition under the sprint boost's name (operation 0): it stays in the movement
/// speed; the sprint boost proper multiplies and comes off (recorded client inputs: current 0.1615 with
/// "Sprinting speed boost" adding 0.0615 at Soul Speed III).
#[test]
fn an_additive_sprint_named_boost_stays_in_the_movement_speed() {
    use acacia_client::proto::packets::UpdateAttributes;
    use acacia_client::proto::types::{PlayerAttributesItem, PlayerAttributesItemModifiersItem};
    let modifier = |operation, amount| PlayerAttributesItemModifiersItem {
        id: String::new(),
        name: "Sprinting speed boost".into(),
        amount,
        operation,
        operand: 2,
        serializable: false,
    };
    for (operation, amount, current, speed) in [(0, 0.061_5, 0.161_5f32, 0.161_5f32), (2, 0.3, 0.13, 0.13 / 1.3)] {
        let mut m = Movement::new();
        m.start([0.5, 64.0, 0.5], 0.0, 0.0);
        let item = PlayerAttributesItem {
            min: 0.0,
            max: f32::MAX,
            current,
            default_min: 0.0,
            default_max: f32::MAX,
            default: 0.1,
            name: "minecraft:movement".into(),
            modifiers: vec![modifier(operation, amount)],
        };
        m.apply(&raw(&UpdateAttributes { runtime_entity_id: ME.runtime_entity_id, attributes: vec![item], tick: 0 }), &ME).unwrap();
        assert_eq!(m.physics.as_ref().unwrap().movement_attribute, speed, "operation {operation}");
    }
}

/// Following the client, the server's restated actor flags are written over the player's own where they differ from
/// what the history held on the tick they are stamped for, from the next input's tick: a sprint
/// the server ends stops, and the key held starts it again (recorded: StartSprinting and StartSwimming
/// again every few ticks). Flags that agree with the history change nothing.
#[test]
fn the_servers_restated_sprint_ends_the_clients_where_it_differs() {
    use acacia_client::proto::packets::SetEntityData;
    use acacia_client::proto::types::{
        EntityProperties, InputData, MetadataDictionaryItem, MetadataDictionaryItemKey, MetadataDictionaryItemType,
        MetadataDictionaryItemValue, MetadataFlags1,
    };
    use acacia_physics::test_world::{TestBlock, TestWorld};
    let mut world = TestWorld::new();
    world.fill(Some(TestBlock::Stone), [-5, 63, -5], [5, 63, 100]);
    let restated = |tick: u64, flags: MetadataFlags1| {
        raw(&SetEntityData {
            runtime_entity_id: ME.runtime_entity_id,
            metadata: vec![MetadataDictionaryItem {
                key: MetadataDictionaryItemKey::Flags,
                r#type: MetadataDictionaryItemType::Long,
                legacy_type: 7,
                value: MetadataDictionaryItemValue::Flags(flags),
            }],
            properties: EntityProperties { ints: vec![], floats: vec![] },
            tick,
        })
    };
    let mut m = Movement::new();
    m.rules = Rules::Client;
    m.start([0.5, 64.0, 0.5], 0.0, 0.0);
    m.controls = Controls { forward: 1.0, sprint: true, ..Controls::default() };
    let mut last = 0;
    for _ in 0..5 {
        last = m.tick(&world).unwrap().tick;
    }
    assert!(m.sprinting());
    // Agreeing with the history: nothing.
    m.apply(&restated(last, MetadataFlags1::SPRINTING), &ME).unwrap();
    let agreed = m.tick(&world).unwrap();
    assert!(m.sprinting() && !agreed.input_data.contains(&InputData::StartSprinting));
    // Ending the sprint: written at the start of the next tick, whose held key starts it again.
    let ends = m.tick(&world).unwrap().tick;
    m.apply(&restated(ends, MetadataFlags1(0)), &ME).unwrap();
    assert!(m.tick(&world).unwrap().input_data.contains(&InputData::StartSprinting));
}

/// A keyboard client reports its sneak key as Sneaking and the key's own raw edges, sneaking or not: flying, the key
/// only descends, yet the client sends Sneaking and SneakPressedRaw (recorded). A touch player's are the
/// sneak's.
#[test]
fn a_keyboard_reports_its_sneak_key_while_flying() {
    use acacia_client::proto::types::InputData as F;
    let world = acacia_physics::test_world::TestWorld::new();
    for (mode, reported) in [(PlayerAuthInputInputMode::Mouse, true), (PlayerAuthInputInputMode::Touch, false)] {
        let mut m = Movement::new();
        m.input_mode = mode;
        m.start([0.5, 100.0, 0.5], 0.0, 0.0);
        m.physics.as_mut().unwrap().flight.flying = true;
        m.physics.as_mut().unwrap().flight.may_fly = true;
        m.tick(&world);
        m.controls = Controls { sneak: true, ..Controls::default() };
        let p = m.tick(&world).unwrap();
        assert!(!m.sneaking());
        assert_eq!(p.input_data.contains(&F::Sneaking), reported, "{mode:?}");
        assert_eq!(p.input_data.contains(&F::SneakPressedRaw), reported, "{mode:?}");
    }
}

/// The crawl is bit 50 of the extended flags word (recorded client inputs: 0x4200002000200 crawling,
/// 0x200002000200 not): the server ending a client's crawl it is held in writes it off, and the client, still
/// blocked overhead, starts it again, reporting StartCrawling (the client's own crawl edges).
#[test]
fn the_servers_restated_crawl_is_bit_50_and_the_client_crawls_again() {
    use acacia_client::proto::packets::SetEntityData;
    use acacia_client::proto::types::{
        EntityProperties, InputData, MetadataDictionaryItem, MetadataDictionaryItemKey, MetadataDictionaryItemType,
        MetadataDictionaryItemValue, MetadataFlags2,
    };
    use acacia_physics::test_world::{TestBlock, TestWorld};
    let mut world = TestWorld::new();
    world.fill(Some(TestBlock::Stone), [-5, 63, -5], [5, 63, 5]);
    world.fill(Some(TestBlock::Stone), [-5, 65, -5], [5, 65, 5]);
    let mut m = Movement::new();
    m.rules = Rules::Client;
    m.start([0.5, 64.0, 0.5], 0.0, 0.0);
    let first = m.tick(&world).unwrap();
    assert!(first.input_data.contains(&InputData::StartCrawling), "a block a metre up: crawl");
    let last = m.tick(&world).unwrap().tick;
    let not_crawling = SetEntityData {
        runtime_entity_id: ME.runtime_entity_id,
        metadata: vec![MetadataDictionaryItem {
            key: MetadataDictionaryItemKey::FlagsExtended,
            r#type: MetadataDictionaryItemType::Long,
            legacy_type: 7,
            value: MetadataDictionaryItemValue::FlagsExtended(MetadataFlags2(0x2000_0200_0200)),
        }],
        properties: EntityProperties { ints: vec![], floats: vec![] },
        tick: last,
    };
    m.apply(&raw(&not_crawling), &ME).unwrap();
    assert!(m.tick(&world).unwrap().input_data.contains(&InputData::StartCrawling), "written off, crawled again");
}

fn levitation(m: &mut Movement, event_id: acacia_client::proto::packets::MobEffectEventId, duration: i32, tick: u64) {
    use acacia_client::proto::packets::MobEffect;
    let effect = MobEffect { runtime_entity_id: ME.runtime_entity_id, event_id, effect_id: 24, amplifier: 0, particles: false, duration, tick, ambient: false };
    m.apply(&raw(&effect), &ME).unwrap();
}

fn standing_client() -> (acacia_physics::test_world::TestWorld, Movement) {
    use acacia_physics::test_world::{TestBlock, TestWorld};
    let mut world = TestWorld::new();
    world.fill(Some(TestBlock::Stone), [-5, 63, -5], [5, 63, 5]);
    let mut m = Movement::new();
    m.rules = Rules::Client;
    m.start([0.5, 64.0, 0.5], 0.0, 0.0);
    (world, m)
}

/// The client takes an effect from the tick after its stamp, simulating the ticks since again: a Levitation that
/// arrives late lifts the player as one that arrived in time (recorded client inputs: Levitation
/// stamped 3001, handled before input 3004, lifts from 3002).
#[test]
fn the_clients_late_effect_takes_hold_from_its_stamp() {
    use acacia_client::proto::packets::MobEffectEventId;
    let (world, mut timely) = standing_client();
    let (_, mut late) = standing_client();
    let mut stamp = 0;
    for _ in 0..2 {
        stamp = timely.tick(&world).unwrap().tick;
        late.tick(&world);
    }
    levitation(&mut timely, MobEffectEventId::Add, 200, stamp);
    for _ in 0..3 {
        timely.tick(&world);
        late.tick(&world);
    }
    levitation(&mut late, MobEffectEventId::Add, 200, stamp);
    let (a, b) = (timely.tick(&world).unwrap(), late.tick(&world).unwrap());
    assert!(a.position.y > 64.0 + EYE_HEIGHT, "levitating: {:?}", a.position);
    assert_eq!((a.position, a.delta), (b.position, b.delta));
}

/// The client ends an effect when its duration from its stamp runs out, before the server's removal arrives
/// (recorded client inputs: Levitation stamped for tick t for 40 ticks no longer lifts on t + 41, its
/// removal handled before 3043); the BDS rules keep it until the removal.
#[test]
fn the_clients_effect_ends_with_its_duration() {
    use acacia_client::proto::packets::MobEffectEventId;
    for (rules, ends) in [(Rules::Client, true), (Rules::LinuxBds, false)] {
        let (world, mut m) = standing_client();
        m.rules = rules;
        let stamp = m.tick(&world).unwrap().tick;
        levitation(&mut m, MobEffectEventId::Add, 3, stamp);
        for _ in 0..3 {
            let input = m.tick(&world).unwrap();
            assert!(input.delta.y > 0.0, "{rules:?} lifts on {}: {:?}", input.tick, input.delta);
        }
        let after = m.tick(&world).unwrap();
        assert_eq!(after.delta.y < 0.0, ends, "{rules:?} on {}: {:?}", after.tick, after.delta);
    }
}
