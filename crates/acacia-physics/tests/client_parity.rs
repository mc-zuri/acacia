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
