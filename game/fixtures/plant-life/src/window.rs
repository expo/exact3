//! Plant Life in a window: the drawn game, with the prompt and a status line drawn
//! in front of the camera, since a window has no HUD of the page's markup; its
//! producers, with text; and its sound.

use crate::balance::{self, crop};
use crate::farm::Farm;
use crate::hud::{self, Prompt};
use crate::{picture, Args, Drawn};
use exact_game_2d::{Alignment, Atlas, Sprites, Text};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_native::{Consume, Consumer, Reader, Run, Wake};
use exact_game_render_core::Place;
use exact_game_session::Unread;

/// The game a window runs: [`Drawn`], whose view the window's captions follow.
/// Its captions are a view's looks, not world state: it plays and hashes as `Drawn`.
pub struct Windowed;

impl Game for Windowed {
    type Args = Args;

    fn registration() -> Registration {
        Drawn::registration().list(exact_game_2d::list())
    }

    fn setup(w: &mut World, args: &Args) {
        Drawn::setup(w, args);
    }

    fn tick(w: &mut World, input: &Input, args: &Args) {
        Drawn::tick(w, input, args);
    }

    fn present(read: &Read, out: &mut Present, settings: &Settings) {
        Drawn::present(read, out, settings);
    }

    fn view(read: &Read, view: &mut ViewTick) {
        Drawn::view(read, view);
        captions(read, view);
    }
}

/// The prompt and the status line, drawn a metre in front of the camera.
pub fn captions(read: &Read, view: &mut ViewTick) {
    let (pose, feet) = picture::camera(read);
    let (status, prompt) = lines(read, feet);
    for (n, (line, y)) in [(prompt, -0.23f32), (status, -0.28)]
        .into_iter()
        .enumerate()
    {
        let at = Pose {
            translation: Vec3::new(0.0, y, -1.0),
            ..Pose::IDENTITY
        };
        view.instance(&(n as u32))
            .look(Text::new(&line, 0.03, [255, 255, 240, 255]).alignment(Alignment::Center))
            .look(Place(pose.compose(at)));
    }
}

/// The window's two lines: its status, and the prompt for the plot underfoot.
pub fn lines(read: &Read, at: Vec3) -> (String, String) {
    let farm = read.resource::<Farm>();
    let held = farm.held.map_or("NO SEED".to_string(), |kind| {
        format!("{} X{}", crop(kind).name, farm.seeds[kind as usize])
    });
    let status = format!(
        "COINS {}  {}  CAN {}/{}  FOOD {}/{}  BAG {}",
        farm.coins,
        held,
        farm.water,
        balance::WATER,
        farm.food,
        balance::FOOD,
        farm.bag
    );
    let now = read.tick().0 + read.resource::<crate::GardenClock>().away;
    let wait = |until: u64| until.saturating_sub(now).div_ceil(u64::from(balance::HZ));
    let prompt = match hud::prompt(read, at) {
        Prompt::Plant { kind, count } => format!("E: PLANT {} ({count} LEFT)", crop(kind).name),
        Prompt::Buy => "NO SEED IN HAND: BUY ONE IN THE SHOP".to_string(),
        Prompt::Growing { kind, until } => format!("{} GROWING: {}S", crop(kind).name, wait(until)),
        Prompt::Fruiting { kind, until } => {
            format!("{} FRUIT RIPE IN {}S", crop(kind).name, wait(until))
        }
        Prompt::Harvest { kind, count } => format!("E: HARVEST {count} {}", crop(kind).name),
        Prompt::Return { way } => {
            let dir = match way.dir {
                hud::Dir::North => "NORTH (W)",
                hud::Dir::South => "SOUTH (S)",
                hud::Dir::East => "EAST (D)",
                hud::Dir::West => "WEST (A)",
            };
            format!("THE PLOTS ARE {dir}, ABOUT {} M", way.metres)
        }
    };
    (status.to_uppercase(), prompt.to_uppercase())
}

/// The directory the art's bake wrote, which a window reads.
pub fn baked() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/art/baked")
}

/// The window's producers: the page's, its art with every group written before
/// the first frame, and the captions' text.
pub fn producers(
    art: &(Vec<u8>, Vec<(u64, Vec<u8>)>),
    renderer: &mut exact_game_render_core::Renderer,
) {
    crate::host::producers(renderer);
    crate::art::arrive_all(renderer, &art.0, &art.1).expect("the baked art arrives");
    renderer.add(Sprites::new(Atlas::flat(1, 1, &[[255; 4]])).text());
}

/// The window's sound player, hearing the game's cues.
struct Heard(Consumer);

impl Consume for Heard {
    fn take(&mut self, sim: &Sim, unread: Unread<'_>) -> Option<String> {
        crate::host::with_heard(unread, |unread| self.0.take(sim, unread))
    }
    fn suspend(&mut self, on: bool) {
        self.0.suspend(on);
    }
    fn finish(&mut self) -> Option<String> {
        self.0.finish()
    }
    fn wake_by(&mut self, wake: Wake) {
        self.0.wake_by(wake);
    }
}

fn heard(run: Run, reader: Reader) -> Consumer {
    Box::new(Heard(exact_game_native_sound::consumer(
        &crate::host::sounds(),
        run,
        reader,
    )))
}

/// A window's start of game `G`, which plays as [`Drawn`]: the drawn garden's
/// identity, seed, producers with its art (refused while the art is not baked)
/// and sound.
pub fn start<G: Game<Args = Args>>() -> Result<exact_game_native::Start<G>, String> {
    let art = crate::art::baked(&baked())?;
    Ok(
        exact_game_native::Start::new(crate::IDENTITY, Args::default())
            .seed(crate::SEED)
            .producers(move |r| producers(&art, r))
            .consumer(heard),
    )
}

/// Plant Life in a window: the page's picture and keys, its captions, and sound.
pub fn window() -> Result<exact_game_native::Options<Windowed>, String> {
    Ok(exact_game_native::Options {
        title: "Plant Life",
        start: start()?,
        bindings: Some(crate::drawn::bindings()),
        size: [1024.0, 640.0],
    })
}
