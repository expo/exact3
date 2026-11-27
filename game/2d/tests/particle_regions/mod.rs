//! A particle and a sprite sample the same arrived region on either host.
use super::*;
use exact_game_2d::{write_rows, Sprite};
use exact_game_asset::{
    catalogue, record, Arrival, Cells, Entry, Kind, Picture, Place, Sampling, Shelf, Texture, START,
};
use exact_game_core::math::Vec2;
use exact_gpu_device::{ByteRange, Handle, PresentTarget};

#[derive(Clone, Copy, Data)]
struct Card(bool);
components! { saved: [Card], }
struct Pair;
impl Game for Pair {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_2d::list())
            .list(exact_game_fx::list())
    }
    fn setup(w: &mut World, _: &()) {
        for particle in [true, false] {
            w.spawn((
                Card(particle),
                Transform(at(if particle { -2.0 } else { 2.0 }, 0.0, 0.0)),
            ));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Card>(w, |_, card, out| {
            if card.0 {
                out.look(Emit::burst(Id(0)));
            } else {
                out.look(Sprite::of(Picture(42)).size(Vec2::splat(2.0)));
            }
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(8.0)));
    }
}

pub(super) fn frames(seed: bool) -> Vec<(Frame, Frame, Vec<u8>)> {
    let colour = [12, 230, 60, 255];
    let data = record::write_picture(
        [4, 4],
        Sampling::Nearest,
        0,
        record::Cut::Grid { cols: 1, rows: 1 },
        &colour.repeat(16),
    );
    let mut hash = data::Hasher::new();
    hash.bytes(&data);
    let digest = hash.finish();
    let entry = Entry {
        handle: 42,
        digest,
        group: START,
        bytes: data.len() as u32,
        kind: Kind::Picture,
        place: Place::Own,
        sampling: Sampling::Nearest,
        border: 0,
        layer: u32::MAX,
        origin: [0, 0],
        size: [4, 4],
        cells: Cells::Grid([1, 1]),
        keepers: 1,
    };
    let shelf = Shelf::default();
    let mut arrival =
        Arrival::begin(&shelf, catalogue::write(4, [0, 0], &[entry], &[]), 4096).unwrap();
    let mut r = new_renderer(
        Sprites::kept(&shelf, Texture(42))
            .particles(&[Named::new("kept", corpus::KEPT.definition())]),
        1,
    );
    arrival.record(digest, data).unwrap();
    while !arrival
        .step(&mut |target, rect, bytes| write_rows(&mut r, target, rect, bytes))
        .unwrap()
    {}
    let mut s = Sim::new::<Pair>((), 1, Identity::default()).unwrap();
    let mut v = view(64, 64, 1.0);
    r.advance(&mut s, &mut [&mut v], 1, &Settings::default());
    let mut frame = r.frame(&s, &v, 1.0, PresentTarget::SharedTexture(Handle::new(0, 1)));
    if seed {
        for command in &mut frame.commands {
            if let Command::CreateShaderModule(_, bytes, _) = command {
                let text = std::str::from_utf8(
                    &frame.bytes[bytes.offset as usize..(bytes.offset + bytes.length) as usize],
                )
                .unwrap();
                let start = text.find("fn particle_fragment").unwrap();
                let (before, particle) = text.split_at(start);
                let broken = particle.replace(
                    "textureSampleLevel(sprite_atlas_kept, sprite_sampler, in.uv_or_local, 0, 0.0)",
                    "textureSampleLevel(sprite_atlas, sprite_sampler, in.uv_or_local, 0.0)",
                );
                assert_ne!(particle, broken, "lost-anchor seed matched nothing");
                let text = format!("{before}{broken}");
                *bytes = ByteRange {
                    offset: frame.bytes.len() as u32,
                    length: text.len() as u32,
                };
                frame.bytes.extend(text.bytes());
            }
        }
    }
    frame.commands.pop();
    frame.commands.push(Command::ReadTexture {
        texture: Handle::new(0, 1),
        into: 1,
    });
    let pixels = (0..64)
        .flat_map(|y| {
            (0..64).flat_map(move |x| {
                if (24..40).contains(&y) && ((8..24).contains(&x) || (40..56).contains(&x)) {
                    colour
                } else {
                    [0, 0, 0, 255]
                }
            })
        })
        .collect();
    vec![(make_target(0, 1, [64, 64]), frame, pixels)]
}
