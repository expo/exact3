//! The drawn garden, as its hosts run it: it plays the simulation to the pinned
//! hash, what it shows and publishes is never in the hash or a save, its
//! backpack window tells a host at most a window's rows however large the
//! backpack, and its picture redraws what changed.

mod support;

use exact_game_core::Sim;
use exact_game_core::{data, Game, Input, Present, Read, Registration, Settings, ViewTick, World};
use exact_game_plant_life::*;
use support::played::{played, PINNED};
use support::*;

fn drawn(seed: u64) -> Garden {
    Garden::of(Sim::new::<Drawn>(Args::default(), seed, IDENTITY).expect("a garden"))
}

#[test]
fn a_style_message_uses_the_rendered_look_and_leaves_overview_for_closeup() {
    use drawn::{view_style, ViewStyle, VisualLook, STYLE};
    let mut g = drawn(2);
    g.tap("overview");
    assert!(drawn::shown(&g.r()).overview);
    let requested = ViewStyle {
        look: u8::MAX,
        closeup: true,
    };
    g.sim.send(STYLE, requested).unwrap();
    g.step(1);
    let style = view_style(&g.r());
    assert_eq!(style.look, VisualLook::Classic as u8);
    assert!(style.closeup);
    assert!(!drawn::shown(&g.r()).overview);
    g.tap("look");
    assert_eq!(view_style(&g.r()).look, VisualLook::ArtPass as u8);
}

/// The played session's last world hash, driven through a game `G`.
fn played_hash<G: Game<Args = Args>>() -> u64 {
    let drive = played(Args::default())
        .drive()
        .expect("the played session is a portable drive");
    let pins = exact_game_scenario::drive::<G>(&drive.encode()).expect("the drive runs");
    pins.last().expect("a pin").world
}

#[test]
fn the_drawn_garden_plays_to_the_simulations_pinned_hash() {
    assert_eq!(played_hash::<Drawn>(), PINNED);
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    assert_eq!(played_hash::<window::Windowed>(), PINNED, "the window's");
}

/// A drawn garden that keeps how it is shown from its first tick: its world is no
/// longer the simulation's alone.
struct ShownFromTheStart;

impl Game for ShownFromTheStart {
    type Args = Args;
    fn registration() -> Registration {
        Drawn::registration()
    }
    fn setup(w: &mut World, args: &Args) {
        Drawn::setup(w, args);
        w.spawn((Shown::DEFAULT,));
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        Drawn::tick(w, input, args);
    }
    fn present(read: &Read, out: &mut Present, settings: &Settings) {
        Drawn::present(read, out, settings);
    }
    fn view(read: &Read, view: &mut ViewTick) {
        Drawn::view(read, view);
    }
}

#[test]
fn seeded_choice_kept_from_the_start_is_refused() {
    assert_ne!(played_hash::<ShownFromTheStart>(), PINNED);
}

/// A short garden: planted, grown, harvested, sold, with a view chosen.
#[exact_game_core::development_only]
fn short(g: &mut Garden, present: bool) {
    #[cfg(debug_assertions)]
    let settings = Settings {
        prove_present: true,
        ..Settings::default()
    };
    #[cfg(not(debug_assertions))]
    let settings = Settings::default();
    for step in 0..40 {
        match step {
            0 => g.develop(Development::DevFill(30)),
            10 => g.send(Command::HarvestAll),
            20 => {
                g.tap("overview");
                g.tap("smooth");
            }
            30 => g.send(Command::SellAll),
            _ => g.step(s(20)),
        }
        if present {
            g.sim.present(&settings);
        }
    }
}

#[exact_game_core::development_only]
#[test]
fn what_is_shown_and_published_is_in_no_hash_or_save() {
    let (mut seen, mut unseen) = (drawn(3), drawn(3));
    short(&mut seen, true);
    short(&mut unseen, false);
    assert_eq!(seen.hash(), unseen.hash());
    assert_eq!(seen.sim.save(), unseen.sim.save());
}

#[test]
fn a_view_chosen_is_kept_on_one_entity_and_published() {
    let mut g = drawn(2);
    for action in ["overview", "smooth", "overview", "overview"] {
        g.tap(action);
    }
    g.sim.present(&Settings::default());
    let shown = g
        .sim
        .looks()
        .publication("shown")
        .expect("shown")
        .bytes()
        .to_vec();
    let chosen = Shown {
        first: 0,
        overview: true,
        smooth: false,
    };
    assert_eq!(data::decode::<Shown>(&shown).unwrap(), chosen);
    let mut kept = 0;
    g.edit(|w| w.query::<&Shown>().for_each(|_| kept += 1));
    assert_eq!(kept, 1);
}

/// What a present of the drawn garden runs and writes `ticks` after the last, at
/// 500 and 4,000 plants grown for 16 minutes: scopes run, look rows written, and
/// the things still growing then.
#[exact_game_core::development_only]
fn redrawn<G: Game<Args = Args>>(smooth: bool, ticks: u64) -> Vec<(u64, u64, u64)> {
    [500u32, 4_000]
        .into_iter()
        .map(|n| {
            let mut g = Garden::of(Sim::new::<G>(Args::default(), 3, IDENTITY).unwrap());
            g.develop(Development::DevFill(n));
            if !smooth {
                g.tap("smooth");
            }
            g.step(s(16 * 60));
            g.sim.present(&Settings::default());
            g.step(ticks);
            let report = g.sim.present(&Settings::default());
            let mut growing = 0;
            g.r()
                .query::<&Plant>()
                .for_each(|p| growing += u64::from(p.stage < 4));
            g.r()
                .query::<&Fruit>()
                .for_each(|f| growing += u64::from(!f.ripe));
            let ran = report.scopes_rerun + report.scopes_always;
            (ran, report.added + report.changed + report.removed, growing)
        })
        .collect()
}

/// A present at rest, drawn by stage: the sky's, the clock's and the publications'
/// scopes, whatever the garden's size.
#[exact_game_core::development_only]
const AT_REST: u64 = 8;

#[exact_game_core::development_only]
#[test]
fn a_garden_at_rest_drawn_by_stage_redraws_nothing() {
    let readings = redrawn::<Drawn>(false, 1);
    println!("scopes run, rows written, things growing, at 500 and 4,000 plants: {readings:?}");
    for (ran, written, _) in readings {
        assert!(
            ran <= AT_REST && written <= AT_REST,
            "{ran} scopes, {written} rows at rest"
        );
    }
}

/// Growth drawn smoothly via GPU `GrowTrack`: zero extra CPU scope wakes on
/// mid-stage ticks, while every growing plant/fruit carries a GPU growth track
/// (unlike staged growth, which carries none).
#[exact_game_core::development_only]
fn smooth_growth<G: Game<Args = Args>>() -> Result<(), String> {
    let smooth = redrawn::<G>(true, 1);
    println!("smooth (GPU GrowTrack): scopes run, rows written, things growing: {smooth:?}");
    for &(ran, written, growing) in &smooth {
        if growing == 0 || ran > AT_REST || written > AT_REST {
            return Err(format!(
                "{ran} scopes, {written} rows for {growing} growing (expected GPU zero-wake <= {AT_REST})"
            ));
        }
    }
    let mut g = Garden::of(Sim::new::<G>(Args::default(), 3, IDENTITY).unwrap());
    g.develop(Development::DevFill(60));
    g.sim.present(&Settings::default());
    let mut tracked = 0u32;
    let mut staged = 0u32;
    g.r().query::<&Plant>().for_each_entity(|e, p| {
        if p.stage < 4 {
            let look = g
                .sim
                .looks()
                .get::<exact_game_3d::ModelLook>(e)
                .expect("plant model look");
            let staged_look = look::plant_gpu(p.kind, p.stage, p.watered, None)[1].clone();
            let look::Piece::Model(_, plain) = staged_look else {
                unreachable!();
            };
            if *look != plain {
                tracked += 1;
            } else {
                staged += 1;
            }
        }
    });
    if tracked == 0 || staged > 0 {
        return Err(format!("{tracked} GPU-tracked, {staged} staged"));
    }
    Ok(())
}

#[exact_game_core::development_only]
#[test]
fn a_garden_drawn_smoothly_redraws_what_grows() {
    smooth_growth::<Drawn>().unwrap();
}

/// A drawn garden that draws growth by stage whatever the player chose.
#[exact_game_core::development_only]
struct ChoiceIgnored;

#[exact_game_core::development_only]
impl Game for ChoiceIgnored {
    type Args = Args;
    fn registration() -> Registration {
        Drawn::registration()
    }
    fn setup(w: &mut World, args: &Args) {
        Drawn::setup(w, args);
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        Drawn::tick(w, input, args);
        let mut kept = None;
        w.query::<&Shown>().for_each_entity(|e, _| kept = Some(e));
        match kept {
            Some(e) => w.require_mut::<Shown>(e).smooth = false,
            None => {
                w.spawn((Shown {
                    smooth: false,
                    ..Shown::DEFAULT
                },));
            }
        }
    }
    fn present(read: &Read, out: &mut Present, settings: &Settings) {
        Drawn::present(read, out, settings);
    }
    fn view(read: &Read, view: &mut ViewTick) {
        Drawn::view(read, view);
    }
}

#[exact_game_core::development_only]
#[test]
fn seeded_growth_drawn_by_stage_when_smooth_is_refused() {
    assert!(smooth_growth::<ChoiceIgnored>().is_err());
}

/// A drawn garden that draws every plant at every present.
#[exact_game_core::development_only]
struct EveryPlant;

#[exact_game_core::development_only]
impl Game for EveryPlant {
    type Args = Args;
    fn registration() -> Registration {
        Drawn::registration()
    }
    fn setup(w: &mut World, args: &Args) {
        Drawn::setup(w, args);
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        Drawn::tick(w, input, args);
    }
    fn present(read: &Read, out: &mut Present, settings: &Settings) {
        Drawn::present(read, out, settings);
        out.each_always::<Plant>(read, |_, _, _| {});
    }
    fn view(read: &Read, view: &mut ViewTick) {
        Drawn::view(read, view);
    }
}

#[exact_game_core::development_only]
#[test]
fn seeded_garden_that_draws_every_plant_is_refused() {
    let readings = redrawn::<EveryPlant>(false, 1);
    assert!(
        readings.iter().any(|&(ran, _, _)| ran > AT_REST),
        "{readings:?}"
    );
}

/// The captions a game's view draws: the 2D text in front of the camera.
fn captions<G: Game<Args = Args>>() -> usize {
    let mut sim = Sim::new::<G>(Args::default(), 3, IDENTITY).expect("a garden");
    support::install_look_rows(&mut sim);
    let size = exact_game_core::Size {
        width: 640.0,
        height: 360.0,
    };
    let mut view = exact_game_core::View::new(exact_game_core::ViewId(0), size, 1.0);
    sim.view(&mut view, &Settings::default());
    view.looks().instances::<exact_game_2d::Text>().count()
}

#[test]
fn the_page_draws_no_caption_and_the_window_draws_its_two() {
    assert_eq!(captions::<Drawn>(), 0, "the page's view draws captions");
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    assert_eq!(captions::<window::Windowed>(), 2, "the window's captions");
}

/// A page whose view draws the window's captions.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
struct CaptionedPage;

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
impl Game for CaptionedPage {
    type Args = Args;
    fn registration() -> Registration {
        Drawn::registration()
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
        window::captions(read, view);
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
#[test]
fn seeded_captions_in_the_pages_view_are_refused() {
    assert_ne!(captions::<CaptionedPage>(), 0);
}

/// How a garden is shown after the overview and smooth growth are pressed in one
/// tick.
fn chosen_together<G: Game<Args = Args>>() -> Shown {
    let mut g = Garden::of(Sim::new::<G>(Args::default(), 2, IDENTITY).expect("a garden"));
    g.press("overview");
    g.press("smooth");
    g.step(1);
    let mut shown = Shown::DEFAULT;
    g.r().query::<&Shown>().for_each(|s| shown = *s);
    shown
}

#[test]
fn two_choices_in_one_tick_both_hold() {
    let shown = chosen_together::<Drawn>();
    assert!(shown.overview && !shown.smooth, "{shown:?}");
}

/// A drawn garden that takes each choice as a whole record made from how the
/// garden was shown before the tick, as a page that sends what it last read.
struct ChoicesAsRecords;

impl Game for ChoicesAsRecords {
    type Args = Args;
    fn registration() -> Registration {
        Drawn::registration()
    }
    fn setup(w: &mut World, args: &Args) {
        Drawn::setup(w, args);
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        let mut read = Shown::DEFAULT;
        w.query::<&Shown>().for_each(|s| read = *s);
        PlantLife::tick(w, input, args);
        let player = input.player(exact_game_core::Player(0));
        let mut last = None;
        if player.pressed("overview") {
            last = Some(Shown {
                overview: !read.overview,
                ..read
            });
        }
        if player.pressed("smooth") {
            last = Some(Shown {
                smooth: !read.smooth,
                ..read
            });
        }
        if let Some(record) = last {
            w.spawn((record,));
        }
    }
    fn present(read: &Read, out: &mut Present, settings: &Settings) {
        Drawn::present(read, out, settings);
    }
    fn view(read: &Read, view: &mut ViewTick) {
        Drawn::view(read, view);
    }
}

#[test]
fn seeded_choices_as_whole_records_are_refused() {
    let shown = chosen_together::<ChoicesAsRecords>();
    assert!(!(shown.overview && !shown.smooth), "{shown:?}");
}
