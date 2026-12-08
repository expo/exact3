//! Each contact's held moves for the next tick (LLP 1183.008.000 W2): its latest
//! and, before it, its farthest from where it went down while that is farther, so
//! a contact that strays and returns within one tick shows the world it strayed.

use super::contact;
use exact_game_core::{InputEvent, InputKind};

/// The square of a held move's distance from `anchor`, in sixty-fourths of a point.
fn reach(event: &InputEvent, anchor: [i32; 2]) -> i128 {
    let InputKind::Pointer(p) = &event.kind else {
        unreachable!("a held move is a pointer's")
    };
    let [dx, dy] = [0, 1].map(|i| i128::from(p.position[i]) - i128::from(anchor[i]));
    dx * dx + dy * dy
}

/// Holds `event`, a move of contact `key` for the next tick. A contact holds at
/// most two moves, side by side: a later move replaces its latest, the latest
/// staying as its farthest when it is farther from `anchor` than the move and
/// none is kept, and a move as far as the kept farthest replaces both. Without
/// an anchor the move replaces the latest. `latest_only` is a seed that keeps no
/// farthest.
pub(crate) fn hold(
    moves: &mut Vec<InputEvent>,
    event: InputEvent,
    anchor: Option<[i32; 2]>,
    latest_only: bool,
) {
    let key = contact(&event);
    let Some(at) = moves.iter().position(|e| contact(e) == key) else {
        return moves.push(event);
    };
    let pair = moves.get(at + 1).is_some_and(|e| contact(e) == key);
    let farther = |kept: &InputEvent| {
        anchor.is_some_and(|o| !latest_only && reach(kept, o) > reach(&event, o))
    };
    match (pair, farther(&moves[at])) {
        (false, true) => moves.insert(at + 1, event),
        (true, false) => {
            moves[at] = event;
            moves.remove(at + 1);
        }
        (false, false) => moves[at] = event,
        (true, true) => moves[at + 1] = event,
    }
}

/// Takes the held moves of the contact at `at`: its farthest, then its latest.
pub(crate) fn take(moves: &mut Vec<InputEvent>, at: usize) -> (InputEvent, Option<InputEvent>) {
    let first = moves.remove(at);
    let latest = moves.get(at).is_some_and(|e| contact(e) == contact(&first));
    (first, latest.then(|| moves.remove(at)))
}
