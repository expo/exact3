mod game;

use exact_game_core::*;
use exact_game_web::{schema::Bridge, WebGame};
use game::{Sprite, Walk, ACTIONS, SEED, SPRITE};

fn replay() -> (Sprite, u64) {
    let mut sim = Sim::new::<Walk>((), SEED, Walk::identity()).unwrap();
    for kind in [
        InputKind::Pressed("right".into()),
        InputKind::Released("right".into()),
    ] {
        sim.input(InputEvent {
            at: sim.tick(),
            player: Player(0),
            kind,
        })
        .unwrap();
    }
    sim.step(2);
    sim.present(&Settings::default());
    let record = sim.looks().publication("sprite").unwrap();
    (data::decode(record.bytes()).unwrap(), sim.hash())
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--replay") {
        let (sprite, hash) = replay();
        println!(
            r#"{{"tick":2,"x":{},"cell":{},"score":{},"hash":"{}"}}"#,
            sprite.x,
            sprite.cell,
            sprite.score,
            data::hex16(hash)
        );
    } else {
        Bridge::new(ACTIONS).publication(SPRITE).print::<Walk>(SEED);
    }
}

#[test]
fn one_stamped_tap_collects_one_coin_and_advances_one_sprite_cell() {
    let (sprite, _) = replay();
    assert_eq!(
        sprite,
        Sprite {
            x: 1,
            cell: 1,
            score: 1
        }
    );
}
