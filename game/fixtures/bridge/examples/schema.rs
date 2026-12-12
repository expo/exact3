use exact_game_bridge::{
    Counter, CounterGame, ACTIONS, ADD, ADDED, COMMANDS, DETAILED, NAMES, PAIR, PAYLOAD, WIDE,
};
use exact_game_core::Publication;
use exact_game_web::schema::Bridge;

fn main() {
    let mut bridge = Bridge::new(&ACTIONS);
    for name in NAMES {
        bridge = bridge.publication(Publication::<Counter>::named(name));
    }
    bridge
        .publication(PAYLOAD)
        .publication(WIDE)
        .publication(DETAILED)
        .publication(PAIR)
        .message_in(ADD)
        .message_in(COMMANDS)
        .message_out(ADDED)
        .print::<CounterGame>(0);
}
