//! The whole-game comparison: a fixed filled-garden script and its common,
//! integer state. The engines keep different representations and random-number
//! streams, so agreement names quantities rather than comparing saves.

use crate::drive::{line, Driver};
use crate::stats::median;
use exact_game_core::Sim;
use exact_game_plant_life::balance::{self, KINDS};
use exact_game_plant_life::drawn::Drawn;
use exact_game_plant_life::tuning::{Daylight, Night};
use exact_game_plant_life::{
    Args, Census, Farm, Fruit, GardenClock, Plant, Plots, Schedule, Shop, Weather, IDENTITY,
};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Instant;

/// Plant counts from a small garden through the largest garden the rules allow.
pub const SIZES: [u32; 4] = [100, 1_000, 10_000, 65_536];
/// One complete garden day is ten minutes at 30 ticks a second.
pub const DAY_TICKS: u64 = balance::DAY_S * balance::HZ as u64;
/// A growing cell begins fifteen seconds after filling, with crops at several stages.
pub const GROWING_TICKS: u64 = 15 * balance::HZ as u64;
/// Two whole days pass every growth stage, weather and market restocking.
pub const SETTLED_TICKS: u64 = DAY_TICKS * 2;

/// Which garden state one cell measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Growing,
    Settled,
}

/// How Plant Life's picture follows growth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picture {
    /// A plant changes size only when its saved stage changes, as the predecessor does.
    Stepped,
    /// A growing plant follows the clock smoothly, as Plant Life is played by default.
    Played,
}

impl Picture {
    pub fn name(self) -> &'static str {
        match self {
            Picture::Stepped => "stepped",
            Picture::Played => "played",
        }
    }
}

impl State {
    pub fn parse(value: &str) -> State {
        match value {
            "growing" => State::Growing,
            "settled" => State::Settled,
            other => panic!("no garden state `{other}`: growing or settled"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            State::Growing => "growing",
            State::Settled => "settled",
        }
    }

    pub fn ticks(self) -> u64 {
        match self {
            State::Growing => GROWING_TICKS,
            State::Settled => SETTLED_TICKS,
        }
    }
}

/// Queues the fill for the tick that runs next. The fill is one of the game's
/// development commands, which a delivery refuses, so the garden cells run in a
/// development build: `run` makes their release binary with
/// `--cfg=exact_game_development`, and a plain release build stops here and says so.
fn fill(sim: &mut Sim, plants: u32) {
    if exact_game_core::development::DELIVERY {
        panic!("the garden is filled by a development command: build with --cfg=exact_game_development");
    }
    exact_game_core::development! {
        let fill = exact_game_plant_life::Development::DevFill(plants);
        sim.input(exact_game_core::development::event(sim.tick(), fill))
            .expect("a development build admits the fill");
    }
    let _ = (sim, plants);
}

/// A filled garden after the fixed part of a cell's script.
pub fn start<G: exact_game_core::Game<Args = Args>>(plants: u32, state: State) -> Sim {
    start_ticks::<G>(plants, state.ticks())
}

/// A filled garden after `ticks` more ticks of the fixed script.
pub fn start_ticks<G: exact_game_core::Game<Args = Args>>(plants: u32, ticks: u64) -> Sim {
    let mut sim = Sim::new::<G>(Args::default(), 7, IDENTITY).expect("the garden registers");
    fill(&mut sim, plants);
    sim.step(1);
    sim.step(ticks);
    sim
}

/// A filled drawn garden. Stepped growth is chosen through the same action a
/// player presses, on the fill tick and before any measured preparation.
pub fn start_drawn_ticks<G: exact_game_core::Game<Args = Args>>(
    plants: u32,
    ticks: u64,
    picture: Picture,
) -> Sim {
    let mut sim = Sim::new::<G>(Args::default(), 7, IDENTITY).expect("the garden registers");
    sim.lend_look_rows(Rc::new(garden_look_rows()));
    if picture == Picture::Stepped {
        sim.input(exact_game_core::InputEvent {
            at: sim.tick(),
            player: exact_game_core::Player(0),
            kind: exact_game_core::InputKind::Pressed("smooth".into()),
        })
        .expect("the picture choice is for the fill tick");
    }
    fill(&mut sim, plants);
    sim.step(1);
    if picture == Picture::Stepped {
        sim.input(exact_game_core::InputEvent {
            at: sim.tick(),
            player: exact_game_core::Player(0),
            kind: exact_game_core::InputKind::Released("smooth".into()),
        })
        .expect("the picture choice is released after the fill tick");
    }
    sim.step(ticks);
    sim
}

fn garden_look_rows() -> exact_game_core::LookRows {
    let mut rows = exact_game_core::LookRows::default();
    let daylight = Daylight {
        sun_strength: 3.4,
        sun_noon: [1.0; 3],
        sun_horizon: [1.0, 0.85, 0.7],
        sun_shadows: true,
        fill_night: 0.25,
        fill_day: 0.7,
        fill_colour: [0.75, 0.85, 1.0],
        fill_direction: [0.5, -0.6, -0.6],
        sky_zenith: [0.22, 0.38, 0.75],
        sky_horizon: [0.7, 0.76, 0.84],
        sky_ground: [0.3, 0.27, 0.2],
        sky_grey: [0.45, 0.6, 0.25],
        cloud_cover: 0.0,
        sun_disc: 0.03,
        ambient: 1.0,
        fog_density: 0.004,
        fog_falloff: 0.05,
        fog_base: 0.0,
    };
    rows.set("clear", daylight);
    for (key, sun_strength, fill_day, cloud_cover, fog_density) in [
        ("rain", 1.36, 0.43, 0.6, 0.01),
        ("snow", 1.36, 0.43, 0.6, 0.01),
        ("storm", 0.85, 0.3625, 0.75, 0.0115),
    ] {
        rows.set(
            key,
            Daylight {
                sun_strength,
                fill_day,
                cloud_cover,
                fog_density,
                ..daylight
            },
        );
    }
    rows.set(
        "night",
        Night {
            lantern_colour: [1., 0.625, 0.25],
            lantern_strength: 3.2,
            moon_strength: 0.25,
            moon_colour: [0.6, 0.7, 1.0],
            begins_below_horizon: -0.05,
        },
    );
    rows
}

/// The garden tick with the most stage advances, and how many plants advance.
pub fn growth_peak(plants: u32) -> (u64, u32) {
    let mut by_tick = BTreeMap::<u64, u32>::new();
    for planted in 0..plants {
        let crop = balance::crop((planted as usize % KINDS) as u8);
        let span = balance::seconds(u64::from(crop.grow_s));
        for stage in 1..=exact_game_plant_life::garden::MATURE {
            *by_tick.entry(span * u64::from(stage) / 4).or_default() += 1;
        }
    }
    by_tick.into_iter().fold(
        (0, 0),
        |peak, next| if next.1 > peak.1 { next } else { peak },
    )
}

fn sky(weather: &Weather) -> u64 {
    use exact_game_plant_life::Sky;
    match weather.sky {
        Sky::Clear => 0,
        Sky::Rain => 1,
        Sky::Snow => 2,
        Sky::Storm => 3,
    }
}

/// The common state after the fixed script, as named integer quantities.
pub fn state(plants: u32, state: State) -> String {
    let sim = start_drawn_ticks::<Drawn>(plants, state.ticks(), Picture::Played);
    let world = sim.world();
    let mut plant_counts = BTreeMap::<(u8, u8), u64>::new();
    world.query::<&Plant>().for_each(|plant| {
        *plant_counts.entry((plant.kind, plant.stage)).or_default() += 1;
    });
    let mut fruit_counts = BTreeMap::<(u8, bool), u64>::new();
    world.query::<&Fruit>().for_each(|fruit| {
        *fruit_counts.entry((fruit.kind, fruit.ripe)).or_default() += 1;
    });
    let now = sim.tick().0 + world.resource::<GardenClock>().away;
    let farm = *world.resource::<Farm>();
    let plots = world.resource::<Plots>();
    let weather = *world.resource::<Weather>();
    let shop = *world.resource::<Shop>();
    let census = *world.resource::<Census>();
    let mut out = String::new();
    use std::fmt::Write;
    writeln!(out, "garden:size {}", plots.size).unwrap();
    writeln!(out, "garden:day {}", now / DAY_TICKS).unwrap();
    writeln!(out, "garden:day_tick {}", now % DAY_TICKS).unwrap();
    writeln!(out, "garden:weather {}", sky(&weather)).unwrap();
    writeln!(out, "garden:weather_changes {}", weather.changes).unwrap();
    writeln!(out, "garden:market_restocks {}", shop.restocks).unwrap();
    writeln!(out, "garden:coins {}", farm.coins).unwrap();
    writeln!(out, "garden:plants {}", census.plants).unwrap();
    writeln!(out, "garden:fruit {}", census.fruit).unwrap();
    for kind in 0..KINDS as u8 {
        for stage in 0..=exact_game_plant_life::garden::MATURE {
            let count = plant_counts.get(&(kind, stage)).copied().unwrap_or(0);
            writeln!(out, "garden:plants:{kind}:{stage} {count}").unwrap();
        }
        for ripe in [false, true] {
            let count = fruit_counts.get(&(kind, ripe)).copied().unwrap_or(0);
            writeln!(out, "garden:fruit:{kind}:{} {count}", u8::from(ripe)).unwrap();
        }
    }
    out
}

fn due_snapshot(sim: &Sim) -> Option<BeforeEvent> {
    let now = sim.tick().0 + sim.world().resource::<GardenClock>().away;
    sim.world()
        .resource::<Schedule>()
        .next_due(now)
        .map(|_| before_event(sim))
}

fn checked_tick(driver: &mut Driver) -> (u64, EventCounts) {
    let before = due_snapshot(&driver.sim);
    let elapsed = driver.tick();
    (
        elapsed,
        before.map_or_else(EventCounts::default, |before| {
            after_event(&driver.sim, &before)
        }),
    )
}

fn checked_phased_tick(driver: &mut Driver) -> (crate::drive::TickPhases, EventCounts) {
    let before = due_snapshot(&driver.sim);
    let phases = driver.phased_tick();
    (
        phases,
        before.map_or_else(EventCounts::default, |before| {
            after_event(&driver.sim, &before)
        }),
    )
}

#[derive(Default)]
struct IdleReading {
    first: Vec<u64>,
    steady: Vec<u64>,
    first_phases: PhaseSamples,
    steady_phases: PhaseSamples,
    entities: usize,
}

fn push_phases(samples: &mut PhaseSamples, phases: crate::drive::TickPhases) {
    samples.whole.push(phases.whole);
    samples.game.push(phases.game);
    samples.after_game.push(phases.after_game);
    samples.present.push(phases.present);
}

fn idle_reading(plants: u32, state: State, picture: Picture) -> IdleReading {
    const IDLE_WARM: usize = 2;
    const IDLE_MEASURED: usize = 10;
    const LARGE_IDLE_WARM: usize = 1;
    const LARGE_IDLE_MEASURED: usize = 3;
    const HOST_WARM: usize = 64;
    const HOST_MEASURED: usize = 64;
    let (warm, measured) = if plants == *SIZES.last().unwrap() {
        (LARGE_IDLE_WARM, LARGE_IDLE_MEASURED)
    } else {
        (IDLE_WARM, IDLE_MEASURED)
    };
    let mut reading = IdleReading::default();
    for i in 0..warm + measured {
        let mut driver = presented_driver(plants, state.ticks(), picture, false);
        let (first, counts) = checked_tick(&mut driver);
        assert_eq!(
            counts,
            EventCounts::default(),
            "first idle step held an event"
        );
        for _ in 1..HOST_WARM {
            let (_, counts) = checked_tick(&mut driver);
            assert_eq!(counts, EventCounts::default(), "idle warm-up held an event");
        }
        if i >= warm {
            reading.first.push(first);
            for _ in 0..HOST_MEASURED {
                let (elapsed, counts) = checked_tick(&mut driver);
                assert_eq!(
                    counts,
                    EventCounts::default(),
                    "steady idle step held an event"
                );
                reading.steady.push(elapsed);
            }
        }
        reading.entities = driver.sim.world().len();

        let mut timed = presented_driver(plants, state.ticks(), picture, true);
        let (first, counts) = checked_phased_tick(&mut timed);
        assert_eq!(
            counts,
            EventCounts::default(),
            "first idle phase held an event"
        );
        for _ in 1..HOST_WARM {
            let (_, counts) = checked_tick(&mut timed);
            assert_eq!(
                counts,
                EventCounts::default(),
                "idle phase warm-up held an event"
            );
        }
        if i >= warm {
            push_phases(&mut reading.first_phases, first);
            for _ in 0..HOST_MEASURED {
                let (phases, counts) = checked_phased_tick(&mut timed);
                assert_eq!(
                    counts,
                    EventCounts::default(),
                    "steady idle phase held an event"
                );
                push_phases(&mut reading.steady_phases, phases);
            }
        }
    }
    reading
}

fn print_idle_phases(name: &str, phases: PhaseSamples) {
    for (phase, values) in [
        ("whole", phases.whole),
        ("game", phases.game),
        ("after_game", phases.after_game),
        ("present", phases.present),
    ] {
        line(
            &format!("{name}_phase:{phase}"),
            [median(
                &values.iter().map(|&n| n as f64).collect::<Vec<_>>(),
            )],
        );
    }
}

/// First and steady idle host steps in independent drawn gardens.
pub fn cell(plants: u32, state: State) {
    for picture in [Picture::Stepped, Picture::Played] {
        let reading = idle_reading(plants, state, picture);
        let name = picture.name();
        line(&format!("first_{name}"), reading.first);
        line(&format!("steady_{name}"), reading.steady);
        print_idle_phases(&format!("first_{name}"), reading.first_phases);
        print_idle_phases(&format!("steady_{name}"), reading.steady_phases);
        line("entities", [reading.entities]);
    }
}

fn presented_driver(plants: u32, ticks: u64, picture: Picture, timed: bool) -> Driver {
    let mut driver = Driver::garden_ticks(plants, ticks, picture, timed);
    driver.sim.present(&exact_game_core::Settings::default());
    driver
}

/// Durable save and load, then checkpoint and restore, for one fixed garden.
pub fn checkpoint(plants: u32, state: State) {
    const IO_WARM: usize = 10;
    const IO_MEASURED: usize = 30;
    let mut driver = Driver::garden(plants, state, Picture::Played, false);
    let mut save = Vec::with_capacity(IO_MEASURED);
    let mut load = Vec::with_capacity(IO_MEASURED);
    let mut bytes = 0usize;
    for i in 0..IO_WARM + IO_MEASURED {
        let start = Instant::now();
        let saved = driver.sim.save();
        let saving = start.elapsed().as_nanos() as u64;
        let start = Instant::now();
        let loaded = Sim::load::<Drawn>(&saved).expect("this garden's save loads");
        let loading = start.elapsed().as_nanos() as u64;
        if i >= IO_WARM {
            save.push(saving);
            load.push(loading);
        }
        bytes = saved.len();
        std::hint::black_box(loaded.tick());
    }
    line("save", save);
    line("load", load);
    line("bytes", [bytes]);

    driver.sim.hold_confirmation();
    let mut checkpoint = Vec::with_capacity(IO_MEASURED);
    let mut checkpoint_restore = Vec::with_capacity(IO_MEASURED);
    for i in 0..IO_WARM + IO_MEASURED {
        let start = Instant::now();
        let held = driver.sim.checkpoint();
        let taking = start.elapsed().as_nanos() as u64;
        driver.tick();
        let start = Instant::now();
        driver
            .sim
            .restore(&held)
            .expect("a checkpoint of this garden restores");
        let restoring = start.elapsed().as_nanos() as u64;
        if i >= IO_WARM {
            checkpoint.push(taking);
            checkpoint_restore.push(restoring);
        }
    }
    line("checkpoint", checkpoint);
    line("checkpoint_restore", checkpoint_restore);
}

const EVENT_WARM: usize = 10;
const EVENT_MEASURED: usize = 30;
const LARGE_EVENT_WARM: usize = 2;
const LARGE_EVENT_MEASURED: usize = 6;
const EVENT_HOST_WARM: usize = 64;

fn event_samples(plants: u32) -> (usize, usize) {
    if plants == *SIZES.last().unwrap() {
        (LARGE_EVENT_WARM, LARGE_EVENT_MEASURED)
    } else {
        (EVENT_WARM, EVENT_MEASURED)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct EventCounts {
    plants: u32,
    fruit: u32,
    weather: u32,
    restocks: u32,
}

struct BeforeEvent {
    plants: BTreeMap<u32, u8>,
    ripe: u32,
    weather: u32,
    restocks: u32,
}

fn before_event(sim: &Sim) -> BeforeEvent {
    let mut plants = BTreeMap::new();
    sim.world()
        .query::<&Plant>()
        .for_each_entity(|entity, plant| {
            plants.insert(entity.index, plant.stage);
        });
    BeforeEvent {
        plants,
        ripe: sim.world().resource::<Census>().ripe,
        weather: sim.world().resource::<Weather>().changes,
        restocks: sim.world().resource::<Shop>().restocks,
    }
}

fn after_event(sim: &Sim, before: &BeforeEvent) -> EventCounts {
    let mut counts = EventCounts {
        weather: sim
            .world()
            .resource::<Weather>()
            .changes
            .checked_sub(before.weather)
            .expect("weather changes do not go backwards"),
        restocks: sim
            .world()
            .resource::<Shop>()
            .restocks
            .checked_sub(before.restocks)
            .expect("market restocks do not go backwards"),
        fruit: sim
            .world()
            .resource::<Census>()
            .ripe
            .checked_sub(before.ripe)
            .expect("ripe fruit do not go backwards"),
        ..EventCounts::default()
    };
    sim.world()
        .query::<&Plant>()
        .for_each_entity(|entity, plant| {
            counts.plants += u32::from(
                before
                    .plants
                    .get(&entity.index)
                    .is_some_and(|stage| *stage != plant.stage),
            );
        });
    counts
}

#[derive(Default)]
struct PhaseSamples {
    whole: Vec<u64>,
    game: Vec<u64>,
    after_game: Vec<u64>,
    present: Vec<u64>,
}

struct EventReading {
    samples: Vec<u64>,
    counts: EventCounts,
    phases: PhaseSamples,
}

fn event_tick_with_samples(
    plants: u32,
    at: u64,
    picture: Picture,
    preceding: bool,
    sample_counts: (usize, usize),
) -> EventReading {
    let selected = at
        .checked_sub(u64::from(preceding))
        .expect("an event has a preceding tick");
    let ticks_before = selected
        .checked_sub(EVENT_HOST_WARM as u64 + 2)
        .expect("an event follows ordinary host steps");
    let (warm, measured) = sample_counts;
    let mut samples = Vec::with_capacity(measured);
    let mut phases = PhaseSamples::default();
    let mut event = None;
    for i in 0..warm + measured {
        let mut driver = presented_driver(plants, ticks_before, picture, false);
        driver.ticks(EVENT_HOST_WARM);
        assert_eq!(driver.sim.tick().0 + 1, selected);
        let state = before_event(&driver.sim);
        let elapsed = driver.tick();
        let counts = after_event(&driver.sim, &state);
        assert!(event.is_none_or(|expected| expected == counts));
        event = Some(counts);
        if i >= warm {
            samples.push(elapsed);
        }

        let mut timed = presented_driver(plants, ticks_before, picture, true);
        timed.ticks(EVENT_HOST_WARM);
        assert_eq!(timed.sim.tick().0 + 1, selected);
        let state = before_event(&timed.sim);
        let phase = timed.phased_tick();
        assert_eq!(after_event(&timed.sim, &state), counts);
        if i >= warm {
            phases.whole.push(phase.whole);
            phases.game.push(phase.game);
            phases.after_game.push(phase.after_game);
            phases.present.push(phase.present);
        }
    }
    EventReading {
        samples,
        counts: event.expect("an event sample ran"),
        phases,
    }
}

fn event_tick(plants: u32, at: u64, picture: Picture, preceding: bool) -> EventReading {
    event_tick_with_samples(plants, at, picture, preceding, event_samples(plants))
}

fn event_text(name: &str, reading: EventReading) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let mut line = |name: &str, values: Vec<f64>| {
        write!(out, "{name}").unwrap();
        for value in values {
            write!(out, " {value}").unwrap();
        }
        writeln!(out).unwrap();
    };
    line(
        &format!("{name}_plants"),
        vec![f64::from(reading.counts.plants)],
    );
    line(
        &format!("{name}_fruit"),
        vec![f64::from(reading.counts.fruit)],
    );
    line(
        &format!("{name}_weather"),
        vec![f64::from(reading.counts.weather)],
    );
    line(
        &format!("{name}_restocks"),
        vec![f64::from(reading.counts.restocks)],
    );
    line(name, reading.samples.iter().map(|&v| v as f64).collect());
    for (phase, values) in [
        ("whole", reading.phases.whole),
        ("game", reading.phases.game),
        ("after_game", reading.phases.after_game),
        ("present", reading.phases.present),
    ] {
        line(
            &format!("{name}_phase:{phase}"),
            vec![median(
                &values.iter().map(|&n| n as f64).collect::<Vec<_>>(),
            )],
        );
    }
    out
}

fn print_event(name: &str, reading: EventReading) {
    print!("{}", event_text(name, reading));
}

#[derive(Default)]
struct DayReading {
    total: u64,
    weather_time: u64,
    growth_ticks: u32,
    plants: u64,
    fruit: u64,
    restocks: u64,
    weather: u64,
}

fn day_reading(plants: u32, picture: Picture) -> DayReading {
    let mut driver = presented_driver(plants, 0, picture, false);
    let mut reading = DayReading::default();
    for _ in 0..DAY_TICKS {
        let (elapsed, counts) = checked_tick(&mut driver);
        reading.total += elapsed;
        if counts.weather > 0 {
            reading.weather_time += elapsed;
        }
        reading.growth_ticks += u32::from(counts.plants > 0);
        reading.plants += u64::from(counts.plants);
        reading.fruit += u64::from(counts.fruit);
        reading.restocks += u64::from(counts.restocks);
        reading.weather += u64::from(counts.weather);
    }
    reading
}

fn print_day(name: &str, reading: DayReading) {
    line(name, [reading.total]);
    line(
        &format!("{name}_without_weather"),
        [reading.total.saturating_sub(reading.weather_time)],
    );
    line(&format!("{name}_weather_time"), [reading.weather_time]);
    line(&format!("{name}_growth_ticks"), [reading.growth_ticks]);
    line(&format!("{name}_plants"), [reading.plants]);
    line(&format!("{name}_fruit"), [reading.fruit]);
    line(&format!("{name}_restocks"), [reading.restocks]);
    line(&format!("{name}_weather"), [reading.weather]);
}

/// Scheduled garden work: its busiest growth tick, first weather tick and first day.
pub fn work(plants: u32, preceding: bool, include_played_day: bool) {
    let (growth_tick, growth_plants) = growth_peak(plants);
    let initial = start_drawn_ticks::<Drawn>(plants, 0, Picture::Stepped);
    let weather_tick = initial.world().resource::<Weather>().until;
    assert!(weather_tick > initial.tick().0);
    let growth_due = initial.tick().0 + growth_tick;

    line("event_samples", [event_samples(plants).1]);
    line("growth_tick", [growth_tick]);
    line("weather_tick", [weather_tick]);
    for picture in [Picture::Stepped, Picture::Played] {
        let growth = event_tick(plants, growth_due, picture, preceding);
        if !preceding {
            assert_eq!(growth.counts.plants, growth_plants);
        }
        print_event(&format!("growth_{}", picture.name()), growth);
        print_event(
            &format!("weather_{}", picture.name()),
            event_tick(plants, weather_tick + 1, picture, preceding),
        );
    }

    for picture in [Picture::Stepped, Picture::Played] {
        if picture == Picture::Played && !include_played_day {
            continue;
        }
        print_day(
            &format!("day_{}", picture.name()),
            day_reading(plants, picture),
        );
    }
}

/// The smooth-growth day, separable from event samples and the stepped day.
pub fn played_day(plants: u32) {
    print_day("day_played", day_reading(plants, Picture::Played));
}

/// What exact agreement found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Agreement {
    pub compared: usize,
}

fn values(text: &str) -> Result<BTreeMap<String, u64>, String> {
    let mut values = BTreeMap::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let Some(name) = words.next() else { continue };
        if !name.starts_with("garden:") {
            return Err(format!("an unknown garden line: `{line}`"));
        }
        let value = words
            .next()
            .ok_or_else(|| format!("garden quantity `{name}` has no value"))?
            .parse()
            .map_err(|error| format!("garden quantity `{name}`: {error}"))?;
        if words.next().is_some() {
            return Err(format!("garden quantity `{name}` has more than one value"));
        }
        if matches!(name, "garden:weather" | "garden:weather_changes") {
            continue;
        }
        if values.insert(name.into(), value).is_some() {
            return Err(format!("garden quantity `{name}` is repeated"));
        }
    }
    if values.is_empty() {
        return Err("no garden quantities were reported".into());
    }
    Ok(values)
}

/// Compares every non-draw quantity between two state reports, exactly.
pub fn compare(expected: &str, actual: &str) -> Result<Agreement, String> {
    let (a, b) = (values(expected)?, values(actual)?);
    let (only_expected, only_actual): (Vec<_>, Vec<_>) = (
        a.keys().filter(|name| !b.contains_key(*name)).collect(),
        b.keys().filter(|name| !a.contains_key(*name)).collect(),
    );
    let mut differences = Vec::new();
    if !only_expected.is_empty() {
        differences.push(format!("expected alone {only_expected:?}"));
    }
    if !only_actual.is_empty() {
        differences.push(format!("actual alone {only_actual:?}"));
    }
    for (name, expected_value) in &a {
        let Some(actual_value) = b.get(name) else {
            continue;
        };
        if expected_value != actual_value {
            differences.push(format!(
                "`{name}` differs: expected {expected_value}, actual {actual_value}"
            ));
        }
    }
    if !differences.is_empty() {
        return Err(differences.join("; "));
    }
    Ok(Agreement { compared: a.len() })
}

#[cfg(all(test, debug_assertions))]
#[exact_game_core::development_only]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn maturity_counts_both_the_stage_change_and_ripe_fruit() {
        let mut driver = presented_driver(14, 5_999, Picture::Stepped, false);
        let before = before_event(&driver.sim);
        let (_, counted) = checked_tick(&mut driver);
        let observed = after_event(&driver.sim, &before);
        assert!(observed.plants > 0 && observed.fruit > 0);
        assert_eq!(
            counted, observed,
            "maturity is growth even when fruit ripens"
        );
    }

    #[test]
    fn seeded_preceding_growth_step_observes_zero_advanced_plants() {
        let (growth_tick, _) = growth_peak(100);
        let initial = start_drawn_ticks::<Drawn>(100, 0, Picture::Stepped);
        let due = initial.tick().0 + growth_tick;
        for picture in [Picture::Stepped, Picture::Played] {
            let reading = event_tick_with_samples(100, due, picture, true, (0, 1));
            assert_eq!(reading.counts.plants, 0, "{}", picture.name());
        }
    }
}
