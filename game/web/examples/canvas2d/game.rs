use exact_game_core::*;
use exact_game_web::{Renderer, WebGame};

pub const SEED: u64 = 7;
pub const ACTIONS: &[&str] = &["left", "right"];
pub const SPRITE: Publication<Sprite> = Publication::named("sprite");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Sprite {
    pub x: u8,
    pub cell: u8,
    pub score: u8,
}

components! { resources: [Sprite] }

pub struct Walk;

impl Game for Walk {
    type Args = ();

    fn registration() -> Registration {
        Registration::new()
            .hz(60)
            .list(list())
            .list(publish::list())
    }

    fn setup(world: &mut World, _: &()) {
        world.insert_resource(Sprite::default());
    }

    fn tick(world: &mut World, input: &Input, _: &()) {
        let player = input.player(Player(0));
        let step = i8::from(player.pressed("right")) - i8::from(player.pressed("left"));
        if step != 0 {
            let mut sprite = world.resource_mut::<Sprite>();
            let x = sprite.x.saturating_add_signed(step).min(7);
            if x != sprite.x {
                sprite.x = x;
                sprite.cell ^= 1;
                // Seven coins sit in adjacent cells. Each can be collected once.
                sprite.score = sprite.score.max(x);
            }
        }
    }

    fn present(world: &Read, present: &mut Present, _: &Settings) {
        present.global(|out| {
            let sprite = *out.resource::<Sprite>(world);
            out.look(Publish::new(SPRITE, &sprite));
        });
    }
}

impl WebGame for Walk {
    fn identity() -> Identity {
        Identity {
            logic: 0x43414e5641533244,
            content: 0,
        }
    }

    fn producers(_: &mut Renderer) {}
}
