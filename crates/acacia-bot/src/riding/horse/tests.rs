use acacia_physics::test_world::{TestBlock, TestWorld};
use acacia_physics::{RiderInput, Rules};

use super::HorseSim;
use crate::movement::VehicleCorrection;

const FORWARD: RiderInput = RiderInput { move_vector: [0.0, 1.0], yaw: -90.0, pitch: 0.0, jump: false };

fn ground() -> TestWorld {
    let mut world = TestWorld::new();
    world.fill(Some(TestBlock::Stone), [-5, 63, -5], [60, 63, 5]);
    world
}

fn ridden(world: &TestWorld, ticks: u64) -> HorseSim {
    let mut horse = HorseSim::new(70, [0.5, 64.0, 0.5], -90.0, 0.2, 0.7, Rules::Client);
    for tick in 1..=ticks {
        horse.tick(tick, FORWARD, world);
    }
    horse
}

/// A correction of the horse after an earlier input resets it there and replays the inputs since: the horse
/// ends as if it had been where the server says, not jumped there now.
#[test]
fn a_late_correction_of_the_horse_replays_the_inputs_since() {
    let world = ground();
    let mut corrected = ridden(&world, 20);
    let mut moved = ridden(&world, 10);
    let at_ten = moved.st.clone();
    moved.st.pos[2] += 0.5;
    for tick in 11..=20 {
        moved.tick(tick, FORWARD, &world);
    }
    let feet = [at_ten.pos[0], at_ten.pos[1], at_ten.pos[2] + 0.5];
    let c = VehicleCorrection { feet, delta: at_ten.vel, on_ground: at_ten.on_ground, pitch_yaw: [at_ten.pitch, at_ten.yaw], tick: 10, yaw_velocity: None };
    corrected.correct(&c, &world);
    assert_eq!(corrected.st.pos, moved.st.pos);
    assert_eq!(corrected.st.vel, moved.st.vel);
}

/// A correction the history no longer holds sets the horse as it is now.
#[test]
fn a_correction_older_than_the_history_sets_the_horse_now() {
    let world = ground();
    let mut horse = ridden(&world, 60);
    let c = VehicleCorrection { feet: [3.0, 64.0, 0.5], delta: [0.0, -0.0784, 0.0], on_ground: true, pitch_yaw: [0.0, -90.0], tick: 5, yaw_velocity: None };
    horse.correct(&c, &world);
    assert_eq!(horse.st.pos, [3.0, 64.0, 0.5]);
}
