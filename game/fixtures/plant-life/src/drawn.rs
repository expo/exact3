//! Plant Life as its hosts run it: the simulation, unchanged, with its picture,
//! what its HUD reads (publications), its sounds and its view. A world plays as
//! [`PlantLife`] does: its ticks run the same rules, and until a player chooses how
//! the garden is shown, it holds the same state and hashes alike.

use crate::picture::GardenLight;
use crate::{picture, published, Args, PlantLife};
use exact_game_core::*;
use exact_game_input::Bindings;

/// The topic of the backpack's first row a page chooses to be told (a `u32`).
/// The overview and smooth growth are actions, pressed as their keys press them.
pub const PAGE: &str = "plant-life.page";
/// The topic a host sends with a [`ViewStyle`] to select a look and close-up mode.
pub const STYLE: &str = "plant-life.style";

/// Switchable visual look preset (does not affect simulation state or hash).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum VisualLook {
    #[default]
    ArtPass = 0,
    GoldenHour = 1,
    Storybook = 2,
    Classic = 3,
}

impl VisualLook {
    pub const ALL: [Self; 4] = [
        Self::ArtPass,
        Self::GoldenHour,
        Self::Storybook,
        Self::Classic,
    ];

    pub fn from_u8(v: u8) -> Self {
        Self::ALL[usize::from(v) % Self::ALL.len()]
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::ArtPass => "Art pass",
            Self::GoldenHour => "Golden hour",
            Self::Storybook => "Storybook",
            Self::Classic => "Classic",
        }
    }

    pub fn next(self) -> Self {
        Self::from_u8(self as u8 + 1)
    }
}

/// Optional view style (visual look + close-up camera), spawned only when non-default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct ViewStyle {
    pub look: u8,
    pub closeup: bool,
}

impl ViewStyle {
    pub const DEFAULT: Self = Self {
        look: 0,
        closeup: false,
    };

    pub fn visual_look(self) -> VisualLook {
        VisualLook::from_u8(self.look)
    }
}

/// How a player chose to see the garden: the backpack's window (its first row,
/// in harvest order), the overview camera, and whether growth is drawn smoothly
/// every tick or by stage. It is kept on one entity, made by the first choice, so
/// a garden no one has chosen for is the simulation's alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Shown {
    pub first: u32,
    pub overview: bool,
    pub smooth: bool,
}

impl Shown {
    pub const DEFAULT: Shown = Shown {
        first: 0,
        overview: false,
        smooth: true,
    };
}

components! {
    saved: [Shown, ViewStyle],
    derived: [GardenLight],
}

/// What a scope sees as the player's choice, recording that it read it.
pub fn shown(read: &Read) -> Shown {
    choices(read)()
}

pub(crate) fn choices<'a>(read: &'a Read<'_>) -> impl Fn() -> Shown + 'a {
    read.shared_fold(Shown::DEFAULT, |_, row: &Shown| *row)
}

/// What a scope sees as the player's visual look and close-up choice.
pub fn view_style(read: &Read) -> ViewStyle {
    read.shared_fold(ViewStyle::DEFAULT, |_, row: &ViewStyle| *row)()
}

/// The window's controls: the simulation's, plus Z (overview), G (smooth), V (look), C (close-up).
pub fn bindings() -> Bindings {
    let mut bindings = crate::bindings();
    for (action, key) in [
        ("overview", "KeyZ"),
        ("smooth", "KeyG"),
        ("look", "KeyV"),
        ("closeup", "KeyC"),
    ] {
        bindings
            .bind_action(Player(0), action, key)
            .expect("each action's key is distinct");
    }
    bindings.validate().expect("the bindings are whole");
    bindings
}

/// The game hosts run.
pub struct Drawn;

pub(crate) fn choose(w: &mut World, change: impl FnOnce(&mut Shown)) {
    let mut kept = None;
    w.query::<&Shown>()
        .for_each_entity(|e, s| kept = Some((e, *s)));
    let (entity, mut shown) = match kept {
        Some((e, s)) => (Some(e), s),
        None => (None, Shown::DEFAULT),
    };
    let before = shown;
    change(&mut shown);
    match entity {
        Some(e) if before != shown => *w.require_mut::<Shown>(e) = shown,
        Some(_) => {}
        None => {
            w.spawn((shown,));
        }
    }
}

pub(crate) fn choose_style(w: &mut World, change: impl FnOnce(&mut ViewStyle)) {
    let mut kept = None;
    w.query::<&ViewStyle>()
        .for_each_entity(|e, s| kept = Some((e, *s)));
    let (entity, mut style) = match kept {
        Some((e, s)) => (Some(e), s),
        None => (None, ViewStyle::DEFAULT),
    };
    let before = style;
    change(&mut style);
    match entity {
        Some(e) if before != style => *w.require_mut::<ViewStyle>(e) = style,
        Some(_) => {}
        None if before != style => {
            w.spawn((style,));
        }
        None => {}
    }
}

impl Game for Drawn {
    type Args = Args;

    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    fn finalize_description(description: &mut authoring::Description) {
        crate::tuning::finalize(description);
    }
    fn look_bake() -> Result<Option<authoring::LookBake>, data::refusal::Fragment> {
        authoring::look_bake::<Self, crate::tuning::Tuning>()
    }

    fn registration() -> Registration {
        PlantLife::registration()
            .list(list())
            .list(publish::list())
            .list(exact_game_render_core::list())
            .list(exact_game_3d::list())
            .list(exact_game_3d::effects_list())
            .list(exact_game_3d::lamp_list())
            .list(exact_game_3d::particles_list())
            .list(exact_game_post::ao_list())
            .list(exact_game_post::bloom_list())
            .list(exact_game_post::grade_list())
            .list(exact_game_post::outline_list())
            .list(exact_game_post::tone_map_list())
            .list(exact_game_audio::list())
    }

    fn setup(w: &mut World, args: &Args) {
        PlantLife::setup(w, args);
        picture::GardenLight::update(w, 0);
    }

    fn tick(w: &mut World, input: &Input, args: &Args) {
        PlantLife::tick(w, input, args);
        for message in input.messages().iter().filter(|m| m.topic == PAGE) {
            if let Ok(first) = message.value::<u32>() {
                choose(w, |shown| shown.first = first);
            }
        }
        for message in input.messages().iter().filter(|m| m.topic == STYLE) {
            if let Ok(mut next) = message.value::<ViewStyle>() {
                next.look = next.visual_look() as u8;
                choose_style(w, |style| *style = next);
                if next.closeup {
                    choose(w, |shown| shown.overview = false);
                }
            }
        }
        let player = input.player(Player(0));
        if player.pressed("overview") {
            choose(w, |shown| shown.overview = !shown.overview);
            choose_style(w, |style| style.closeup = false);
        }
        if player.pressed("look") {
            choose_style(w, |style| style.look = style.visual_look().next() as u8);
        }
        if player.pressed("closeup") {
            choose_style(w, |style| style.closeup = !style.closeup);
            choose(w, |shown| shown.overview = false);
        }
        picture::GardenLight::update(w, 1);
        if player.pressed("smooth") {
            choose(w, |shown| shown.smooth = !shown.smooth);
        }
    }

    fn present(read: &Read, out: &mut Present, _: &Settings) {
        crate::present::gardener_and_status(read, out);
        picture::garden_picture(read, out);
        published::present(read, out);
    }

    fn view(read: &Read, view: &mut ViewTick) {
        picture::view(read, view);
    }
}
