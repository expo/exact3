//! Plant Life in a native window: the drawn game, interactive SDF HUD bars and
//! overlay panels (Shop, Backpack, Market, Garden), full keyboard gameplay
//! controls, direct Metal/Vulkan baked shader loading, and filtered audio.

use crate::balance::{self, crop, CROPS, KINDS};
use crate::drawn::view_style;
use crate::farm::{self, Farm, Plots, Shop};
use crate::garden::{Bagged, Census, Weather};
use crate::hud::{self, Prompt};
use crate::{picture, Args, Command, Drawn, GardenClock, Rules};
use exact_game_2d::{Alignment, Atlas, Blend, Shape, Sprites, Text};
use exact_game_core::math::{Pose, Vec2, Vec3};
use exact_game_core::*;
use exact_game_input::Bindings;
use exact_game_native::{Consume, Consumer, Reader, Run, Wake};
use exact_game_render_core::Place;
use exact_game_session::Unread;

/// Which interactive HUD overlay panel is open in the native window (`0` = closed,
/// `1` = Shop, `2` = Backpack, `3` = Market, `4` = Garden). Spawned only when
/// toggled so an untouched window hashes identically to `PlantLife`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct WindowHud {
    pub panel: u8,
}

components! {
    saved: [WindowHud],
}

fn current_panel(w: &World) -> u8 {
    let mut panel = 0u8;
    w.query::<&WindowHud>().for_each(|h| panel = h.panel);
    panel
}

fn set_panel(w: &mut World, next: u8) {
    let mut kept = None;
    w.query::<&WindowHud>()
        .for_each_entity(|e, h| kept = Some((e, h.panel)));
    match kept {
        Some((e, old)) if old != next => w.require_mut::<WindowHud>(e).panel = next,
        Some(_) => {}
        None if next != 0 => {
            w.spawn((WindowHud { panel: next },));
        }
        None => {}
    }
}

fn toggle_panel(w: &mut World, target: u8) {
    let next = if current_panel(w) == target {
        0
    } else {
        target
    };
    set_panel(w, next);
}

/// The window's controls: the drawn garden's controls plus full native HUD and
/// economy hotkeys (Shop, Bag, Market, Garden, Buy, Harvest All, Sell All,
/// Deliver, Expand, Compost, Away +1h, and `1..9` crop shortcuts).
pub fn bindings() -> Bindings {
    let mut bindings = crate::drawn::bindings();
    for (action, key) in [
        ("shop", "KeyB"),
        ("bag", "KeyI"),
        ("market", "KeyM"),
        ("garden", "KeyX"),
        ("close", "Escape"),
        ("harvest_all", "KeyH"),
        ("sell_all", "KeyK"),
        ("deliver", "KeyO"),
        ("expand", "KeyU"),
        ("buy", "KeyP"),
        ("compost", "KeyJ"),
        ("away", "KeyT"),
        ("slot1", "Digit1"),
        ("slot2", "Digit2"),
        ("slot3", "Digit3"),
        ("slot4", "Digit4"),
        ("slot5", "Digit5"),
        ("slot6", "Digit6"),
        ("slot7", "Digit7"),
        ("slot8", "Digit8"),
        ("slot9", "Digit9"),
    ] {
        bindings
            .bind_action(Player(0), action, key)
            .expect("each window action's key is distinct");
    }
    bindings.validate().expect("the window bindings are whole");
    bindings
}

/// The game a window runs: [`Drawn`], whose view the window's HUD follows.
/// Its HUD is a view's looks, and `WindowHud` is only spawned once toggled, so
/// an untouched window plays and hashes identically to `Drawn` and `PlantLife`.
pub struct Windowed;

impl Game for Windowed {
    type Args = Args;

    fn look_bake() -> Result<Option<authoring::LookBake>, data::refusal::Fragment> {
        Drawn::look_bake()
    }

    fn registration() -> Registration {
        Drawn::registration()
            .list(list())
            .list(exact_game_2d::list())
    }

    fn setup(w: &mut World, args: &Args) {
        Drawn::setup(w, args);
    }

    fn tick(w: &mut World, input: &Input, args: &Args) {
        Drawn::tick(w, input, args);
        let player = input.player(Player(0));
        if player.pressed("shop") {
            toggle_panel(w, 1);
        }
        if player.pressed("bag") {
            toggle_panel(w, 2);
        }
        if player.pressed("market") {
            toggle_panel(w, 3);
        }
        if player.pressed("garden") {
            toggle_panel(w, 4);
        }
        if player.pressed("close") {
            set_panel(w, 0);
        }
        let seeded = w.resource::<Rules>().seeded;
        if player.pressed("harvest_all") {
            farm::apply(w, seeded, Command::HarvestAll);
        }
        if player.pressed("sell_all") {
            farm::apply(w, seeded, Command::SellAll);
        }
        if player.pressed("deliver") {
            farm::apply(w, seeded, Command::Deliver);
        }
        if player.pressed("expand") {
            farm::apply(w, seeded, Command::Expand);
        }
        if player.pressed("away") {
            farm::apply(w, seeded, Command::Away(u64::from(balance::HZ) * 3600));
        }
        if player.pressed("compost") {
            let mut first: Option<(u32, Entity)> = None;
            w.query::<&Bagged>().for_each_entity(|e, b| {
                if first.is_none_or(|(serial, _)| b.serial < serial) {
                    first = Some((b.serial, e));
                }
            });
            if let Some((_, fruit)) = first {
                farm::apply(w, seeded, Command::Compost(fruit));
            }
        }
        if player.pressed("buy") {
            let farm = *w.resource::<Farm>();
            let shop = *w.resource::<Shop>();
            let target = farm
                .held
                .filter(|&k| shop.stock[k as usize] > 0 && farm.coins >= crop(k).price)
                .or_else(|| {
                    (0..KINDS as u8)
                        .find(|&k| shop.stock[k as usize] > 0 && farm.coins >= crop(k).price)
                });
            if let Some(kind) = target {
                farm::apply(w, seeded, Command::Buy(kind));
            }
        }
        let slots = [
            "slot1", "slot2", "slot3", "slot4", "slot5", "slot6", "slot7", "slot8", "slot9",
        ];
        for (i, action) in slots.into_iter().enumerate() {
            if player.pressed(action) {
                let kind = i as u8;
                let (owned, stock, coins) = {
                    let farm = w.resource::<Farm>();
                    let shop = w.resource::<Shop>();
                    (farm.seeds[i], shop.stock[i], farm.coins)
                };
                if current_panel(w) == 1 || owned == 0 {
                    if stock > 0 && coins >= crop(kind).price {
                        farm::apply(w, seeded, Command::Buy(kind));
                    } else if owned > 0 {
                        farm::apply(w, seeded, Command::Hold(kind));
                    }
                } else {
                    farm::apply(w, seeded, Command::Hold(kind));
                }
            }
        }
    }

    fn present(read: &Read, out: &mut Present, settings: &Settings) {
        Drawn::present(read, out, settings);
    }

    fn view(read: &Read, view: &mut ViewTick) {
        Drawn::view(read, view);
        let panel = read.shared_fold(0u8, |_, h: &WindowHud| h.panel)();
        captions_with_panel(read, view, panel);
    }
}

fn hud_pose(camera: Pose, x: f32, y: f32) -> Place {
    Place(camera.compose(Pose {
        translation: Vec3::new(x, y, -1.0),
        ..Pose::IDENTITY
    }))
}

/// The HUD bars drawn a metre in front of the camera (with no overlay panel open).
/// Draws two SDF rounded-box bars and exactly two `Text` rows (top status + bottom prompt).
pub fn captions(read: &Read, view: &mut ViewTick) {
    captions_with_panel(read, view, 0);
}

fn captions_with_panel(read: &Read, view: &mut ViewTick, panel: u8) {
    let (pose, feet, _) = picture::camera(read, view);
    let (status, prompt) = lines(read, feet);

    // Top status bar + Bottom prompt bar (SDF rounded glass pills).
    let bar_bg = [12, 24, 17, 214];
    let top_edge = [108, 166, 108, 220];
    let bot_edge = [238, 192, 84, 225];
    view.instance(&100u32)
        .look(
            Shape::rounded_box(Vec2::new(0.56, 0.024), 0.009, bar_bg)
                .outline(0.0022, top_edge)
                .blend(Blend::Alpha)
                .layer(10),
        )
        .look(hud_pose(pose, 0.0, 0.286));
    view.instance(&101u32)
        .look(
            Shape::rounded_box(Vec2::new(0.56, 0.024), 0.009, bar_bg)
                .outline(0.0022, bot_edge)
                .blend(Blend::Alpha)
                .layer(10),
        )
        .look(hud_pose(pose, 0.0, -0.286));

    // Exactly 2 Text instances when panel == 0 (keeps default view caption count == 2).
    view.instance(&0u32)
        .look(
            Text::new(&prompt, 0.020, [255, 246, 212, 255])
                .alignment(Alignment::Center)
                .layer(20),
        )
        .look(hud_pose(pose, 0.0, -0.294));
    view.instance(&1u32)
        .look(
            Text::new(&status, 0.019, [238, 248, 232, 255])
                .alignment(Alignment::Center)
                .layer(20),
        )
        .look(hud_pose(pose, 0.0, 0.278));

    if panel != 0 {
        draw_panel(read, view, pose, panel);
    }
}

fn draw_panel(read: &Read, view: &mut ViewTick, pose: Pose, panel: u8) {
    let farm = read.resource::<Farm>();
    let shop = read.resource::<Shop>();
    let plots = read.resource::<Plots>();
    let census = read.resource::<Census>();
    let shown = crate::drawn::shown(read);
    let style = view_style(read);
    let now = read.tick().0 + read.resource::<GardenClock>().away;
    let wait = |until: u64| until.saturating_sub(now).div_ceil(u64::from(balance::HZ));

    view.instance(&102u32)
        .look(
            Shape::rounded_box(Vec2::new(0.47, 0.215), 0.014, [10, 20, 15, 235])
                .outline(0.003, [238, 192, 84, 235])
                .blend(Blend::Alpha)
                .layer(30),
        )
        .look(hud_pose(pose, 0.0, 0.0));
    view.instance(&103u32)
        .look(
            Shape::rounded_box(Vec2::new(0.455, 0.020), 0.007, [38, 66, 44, 235])
                .blend(Blend::Alpha)
                .layer(32),
        )
        .look(hud_pose(pose, 0.0, 0.175));

    let (title, rows): (String, Vec<String>) = match panel {
        1 => {
            let mut rows = Vec::with_capacity(11);
            rows.push(format!(
                "RESTOCKS IN {}S  |  1-9: BUY/HOLD  P: BUY  ESC: CLOSE",
                wait(shop.next)
            ));
            for (i, c) in CROPS.iter().enumerate().take(9.min(KINDS)) {
                let mark = if farm.held == Some(i as u8) { "*" } else { " " };
                rows.push(format!(
                    "{mark}[{}] {:<11} {:>7}C  STK:{:<2}  OWN:{:<2}  {}S",
                    i + 1,
                    c.name.to_uppercase(),
                    c.price,
                    shop.stock[i],
                    farm.seeds[i],
                    c.grow_s
                ));
            }
            ("SAM'S SEED SHOP (B)".into(), rows)
        }
        2 => {
            let mut rows = vec![format!(
                "TOTAL: {} FRUIT ({}C)  |  K: SELL ALL  J: COMPOST  ESC: CLOSE",
                farm.bag, farm.bag_value
            )];
            let mut shown_kinds = 0usize;
            for (i, c) in CROPS.iter().enumerate().take(KINDS) {
                if farm.bag_kinds[i] > 0 && shown_kinds < 8 {
                    rows.push(format!(
                        "  {:<12} X{:<4}  BASE {}C",
                        c.name.to_uppercase(),
                        farm.bag_kinds[i],
                        c.value
                    ));
                    shown_kinds += 1;
                }
            }
            if shown_kinds == 0 {
                rows.push("  BACKPACK IS EMPTY. HARVEST RIPE CROPS WITH E OR H.".into());
            }
            ("BACKPACK (I)".into(), rows)
        }
        3 => {
            let mut rows = vec!["O: DELIVER CURRENT ORDER  |  K: SELL ALL  |  ESC: CLOSE".into()];
            for (i, &(kind, count, bonus)) in balance::ORDERS.iter().enumerate() {
                let state = if (i as u32) < farm.orders {
                    "[DONE]"
                } else if (i as u32) == farm.orders {
                    "[NEXT]"
                } else {
                    "[    ]"
                };
                let have = farm.bag_kinds[kind as usize];
                rows.push(format!(
                    "{state} {} {:<11}  BONUS {:>6}C  (HAVE {})",
                    count,
                    crop(kind).name.to_uppercase(),
                    bonus,
                    have
                ));
            }
            ("MARKET ORDERS (M)".into(), rows)
        }
        _ => {
            let expand = if plots.size >= balance::MAX_SIZE {
                "MAX SIZE".into()
            } else {
                format!("{}C (U: EXPAND)", balance::expand_cost(plots.size))
            };
            let cam = if shown.overview {
                "OVERVIEW"
            } else if style.closeup {
                "CLOSE-UP"
            } else {
                "GARDEN"
            };
            let rows = vec![
                format!(
                    "PLOTS: {}X{}  |  NEXT EXPAND: {expand}",
                    plots.size, plots.size
                ),
                format!(
                    "CENSUS: {} PLANTS, {} FRUIT ({} RIPE, {} MUTATED)",
                    census.plants, census.fruit, census.ripe, census.mutated
                ),
                format!(
                    "TOTAL HARVESTED: {}  |  EARNED: {}C",
                    farm.harvested, farm.earned
                ),
                format!(
                    "LOOK (V): {}  |  CAMERA (C/Z): {}  |  SMOOTH (G): {}",
                    style.visual_look().name().to_uppercase(),
                    cam,
                    if shown.smooth { "ON" } else { "OFF" }
                ),
                "H: HARVEST ALL  |  U: EXPAND  |  T: AWAY +1H  |  ESC: CLOSE".into(),
            ];
            ("GARDEN & VIEW (X)".into(), rows)
        }
    };

    view.instance(&200u32)
        .look(
            Text::new(&title, 0.022, [252, 214, 102, 255])
                .alignment(Alignment::Center)
                .layer(40),
        )
        .look(hud_pose(pose, 0.0, 0.166));

    for (idx, line) in rows.iter().take(10).enumerate() {
        let y = 0.125 - idx as f32 * 0.032;
        let colour = if idx == 0 {
            [188, 224, 184, 255]
        } else {
            [244, 244, 232, 255]
        };
        view.instance(&(201u32 + idx as u32))
            .look(
                Text::new(line, 0.0175, colour)
                    .alignment(Alignment::Center)
                    .layer(40),
            )
            .look(hud_pose(pose, 0.0, y));
    }
}

/// The window's two lines: its status, and the prompt for the plot underfoot.
pub fn lines(read: &Read, at: Vec3) -> (String, String) {
    let farm = read.resource::<Farm>();
    let weather = read.resource::<Weather>();
    let style = view_style(read);
    let shown = crate::drawn::shown(read);
    let held = farm.held.map_or("NO SEED".to_string(), |kind| {
        format!("{} X{}", crop(kind).name, farm.seeds[kind as usize])
    });
    let now = read.tick().0 + read.resource::<GardenClock>().away;
    let day_ticks = balance::seconds(balance::DAY_S);
    let day_frac = (now % day_ticks) as f32 / day_ticks as f32;
    let hour = ((6.0 + day_frac * 24.0) as u32) % 24;
    let sky = match weather.sky {
        crate::Sky::Clear => "CLEAR",
        crate::Sky::Rain => "RAIN",
        crate::Sky::Snow => "SNOW",
        crate::Sky::Storm => "STORM",
    };
    let cam = if shown.overview {
        "OVW"
    } else if style.closeup {
        "CLS"
    } else {
        "GRD"
    };
    let status = format!(
        "{}C | {} | CAN {}/{} FOOD {}/{} BAG {} | {:02}:00 {} | {} [{}]",
        farm.coins,
        held,
        farm.water,
        balance::WATER,
        farm.food,
        balance::FOOD,
        farm.bag,
        hour,
        sky,
        style.visual_look().name(),
        cam,
    );
    let wait = |until: u64| until.saturating_sub(now).div_ceil(u64::from(balance::HZ));
    let prompt = match hud::prompt(read, at) {
        Prompt::Plant { kind, count } => format!("E: PLANT {} ({count} LEFT)", crop(kind).name),
        Prompt::Buy => "NO SEED: PRESS B FOR SHOP OR P TO BUY".to_string(),
        Prompt::Growing { kind, until } => format!("{} GROWING: {}S", crop(kind).name, wait(until)),
        Prompt::Fruiting { kind, until } => {
            format!("{} RIPE IN {}S", crop(kind).name, wait(until))
        }
        Prompt::Harvest { kind, count } => format!("E: HARVEST {count} {}", crop(kind).name),
        Prompt::Return { way } => {
            let dir = match way.dir {
                hud::Dir::North => "NORTH (W)",
                hud::Dir::South => "SOUTH (S)",
                hud::Dir::East => "EAST (D)",
                hud::Dir::West => "WEST (A)",
            };
            format!("PLOTS ARE {dir}, {} M", way.metres)
        }
    };
    let prompt_bar = format!("{prompt}  |  B:SHOP I:BAG M:MKT X:GRD V:LOOK C:CAM");
    (status.to_uppercase(), prompt_bar.to_uppercase())
}

/// The directory the art's bake wrote, which a window reads.
pub fn baked() -> std::path::PathBuf {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/art/baked");
    if manifest.is_dir() {
        return manifest;
    }
    if let Some(beside) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("baked")))
        .filter(|p| p.is_dir())
    {
        return beside;
    }
    manifest
}

/// The baked Metal/Vulkan shader bundle, if present, so native windows run directly
/// on the Metal or Vulkan executor without compiling shaders at launch.
pub fn baked_shaders() -> Option<Vec<u8>> {
    let manifest_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/art/plant-life.shaders");
    if let Ok(bytes) = std::fs::read(&manifest_dir) {
        return Some(bytes);
    }
    let beside_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("plant-life.shaders")))?;
    std::fs::read(beside_exe).ok()
}

/// The window's producers: the page's, its art with every group written before
/// the first frame, and the HUD's 2D shapes and text.
pub fn producers(
    art: &(Vec<u8>, Vec<(u64, Vec<u8>)>),
    renderer: &mut exact_game_render_core::Renderer,
) {
    crate::host::producers(renderer);
    crate::art::arrive_all(renderer, &art.0, &art.1).expect("the baked art arrives");
    renderer.add(Sprites::new(Atlas::flat(1, 1, &[[255; 4]])).shapes().text());
}

/// The window's sound player, hearing the game's cues.
struct Heard(Consumer);

impl Consume for Heard {
    fn take(&mut self, sim: &Sim, unread: Unread<'_>) -> Option<String> {
        crate::host::with_heard(unread, |unread| self.0.take(sim, unread))
    }
    fn volume(&mut self, bus: u64, level: u16) {
        self.0.volume(bus, level);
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
/// identity, seed, producers with its art (refused while the art is not baked),
/// optional baked Metal/Vulkan shader bundle, and sound.
pub fn start<G: Game<Args = Args>>() -> Result<exact_game_native::Start<G>, String> {
    let art = crate::art::baked(&baked())?;
    let mut start = exact_game_native::Start::new(crate::IDENTITY, Args::default())
        .seed(crate::SEED)
        .producers(move |r| producers(&art, r))
        .consumer(heard);
    if let Some(bundle) = baked_shaders() {
        start = start.shaders(bundle);
    }
    Ok(start)
}

/// Plant Life in a window: the page's picture and keys, interactive SDF HUD,
/// baked Metal/Vulkan shaders, and sound.
pub fn window() -> Result<exact_game_native::Options<Windowed>, String> {
    Ok(exact_game_native::Options {
        title: "Plant Life",
        start: start()?,
        bindings: Some(bindings()),
        size: [1024.0, 640.0],
    })
}
