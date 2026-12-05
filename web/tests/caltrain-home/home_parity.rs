//! Native board calls and the fixture's baked Home on the same clock.

use super::{
    home_data::HomeAnswers,
    node,
    timetable::{Caltrain, DAY_START_MS, STATIONS},
};
use exact_engine_api::host_seams::web_runtime::WebDom as Kernel;
use exact_engine_api::host_seams::{
    web_runtime::{WebEvent as Event, WebRunner as Runner},
    DataError, DataSource,
};
use exact_plan::{Plan, Value};
use exact_scene_schema::PropId;
use std::{cell::Cell, collections::BTreeSet, rc::Rc, time::Instant};

#[path = "home_oracle.rs"]
mod oracle;
#[path = "home_tick_work.rs"]
mod tick_work;
use oracle::{fixture_plan, native_plan};

#[derive(Default)]
struct Calls {
    board: usize,
    omit_departing: bool,
}

impl DataSource for Calls {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        if source == "board" {
            self.board += 1;
            if self.omit_departing {
                let mut args = args.to_vec();
                args[2] = Value::Number(args[2].as_number().unwrap() + 1.0);
                return Caltrain.query(source, &args);
            }
        }
        Caltrain.query(source, args)
    }
}

fn boot(plan: &Plan, clock: &Rc<Cell<f64>>, omit_departing: bool) -> Runner<Calls> {
    let mut runner = Runner::boot(
        plan.clone(),
        Calls {
            omit_departing,
            ..Calls::default()
        },
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let clock = Rc::clone(clock);
    runner.set_live_clock(Some(Box::new(move || clock.get())));
    runner
}

fn press(runner: &mut Runner<Calls>, target: &str) {
    runner.dispatch(node(runner, target), Event::Press).unwrap();
}

fn pick(runner: &mut Runner<Calls>, id: &str) {
    press(runner, "change-station");
    press(runner, &format!("station-{id}"));
}

fn text_under<D: DataSource>(runner: &Runner<D>, target: &str) -> Vec<String> {
    let kernel = runner.kernel();
    let roots = kernel.find_by_test_id(target);
    assert_eq!(roots.len(), 1, "{target}");
    let mut stack = vec![kernel.node_by_key(roots[0]).unwrap().id];
    let mut text = Vec::new();
    while let Some(id) = stack.pop() {
        let node = kernel.node(id).unwrap();
        text.extend(node.props.str(PropId::Text).map(str::to_owned));
        stack.extend(node.children().into_iter().rev());
    }
    text
}

fn compare_boards(old: &Runner<Calls>, new: &Runner<Calls>, station: &str, seconds: u32) {
    for board in ["board-north", "board-south"] {
        let expected = text_under(old, board);
        let actual = text_under(new, board);
        let differing = expected.iter().zip(&actual).position(|(a, b)| a != b);
        if expected.len() != actual.len() || differing.is_some() {
            let at = differing.unwrap_or(expected.len().min(actual.len()));
            panic!(
                "board text differs at {station}, {seconds}s, {board}, leaf {at}: expected {:?}, got {:?}",
                expected.get(at),
                actual.get(at)
            );
        }
    }
}

fn tick(runner: &mut Runner<Calls>, clock: &Cell<f64>, seconds: u32) -> [u64; 4] {
    let milliseconds = f64::from(seconds) * 1_000.0;
    clock.set(milliseconds);
    let start = Instant::now();
    let advanced = runner.advance_timed(milliseconds);
    let nanos = start.elapsed().as_nanos().try_into().unwrap();
    assert!(advanced.error.is_none(), "{:?}", advanced.error);
    assert_eq!(advanced.receipts.len(), 1, "{seconds}s");
    assert_eq!(
        runner.slot("nowMs").and_then(Value::as_number),
        Some(DAY_START_MS + milliseconds)
    );
    let receipt = &advanced.receipts[0].receipt;
    [
        nanos,
        receipt.created.len() as u64,
        receipt.destroyed.len() as u64,
        receipt.touched.len() as u64,
    ]
}

#[test]
#[should_panic(expected = "board text differs at sf, 18000s, board-south")]
fn parity_rejects_a_board_that_drops_the_departing_train() {
    let clock = Rc::new(Cell::new(0.0));
    let mut fixture = boot(&fixture_plan(true), &clock, false);
    let mut seed = boot(&native_plan(true), &clock, true);
    pick(&mut fixture, "sf");
    pick(&mut seed, "sf");
    compare_boards(&seed, &fixture, "sf", 0);
    tick(&mut fixture, &clock, 18_000);
    tick(&mut seed, &clock, 18_000);
    assert_eq!(text_under(&fixture, "board-south")[1], "0");
    compare_boards(&seed, &fixture, "sf", 18_000);
}

#[test]
#[ignore = "runs both Home plans through a day for every station"]
fn home_boards_match_over_the_seeded_day() {
    let [old_plan, new_plan] = [native_plan(true), fixture_plan(true)];
    let mut cases = 0;
    let mut work = [[0; 4]; 2];
    let mut asks = [0, 0];
    for station in STATIONS {
        let clock = Rc::new(Cell::new(0.0));
        let mut old = boot(&old_plan, &clock, false);
        let mut new = boot(&new_plan, &clock, false);
        pick(&mut old, station.id);
        pick(&mut new, station.id);
        assert_eq!(text_under(&old, "station-name"), [station.name]);
        assert_eq!(text_under(&new, "station-name"), [station.name]);
        let before = [old.data_ref().board, new.data_ref().board];
        compare_boards(&old, &new, station.id, 0);
        cases += 2;
        for seconds in (1..=86_400).filter(|s| s % 60 == 0 || (18_000..21_600).contains(s)) {
            for (counts, runner) in work.iter_mut().zip([&mut old, &mut new]) {
                for (total, reading) in counts.iter_mut().zip(tick(runner, &clock, seconds)) {
                    *total += reading;
                }
            }
            compare_boards(&old, &new, station.id, seconds);
            cases += 2;
        }
        asks[0] += old.data_ref().board - before[0];
        asks[1] += new.data_ref().board - before[1];
    }
    assert_eq!(cases, 89_658);
    assert_eq!(asks, [89_640, 0]);
    println!(
        "{cases} board comparisons, calls {asks:?}, runner [ns, created, destroyed, touched] {work:?}"
    );
}

#[test]
fn home_station_lists_match_the_original_queries() {
    let clock = Rc::new(Cell::new(0.0));
    let mut old = boot(&native_plan(false), &clock, false);
    let mut new = boot(&fixture_plan(false), &clock, false);
    press(&mut old, "change-station");
    press(&mut new, "change-station");
    let queries = ["", "sAn", " İ", "É", "🚆", "missing station"]
        .into_iter()
        .map(str::to_owned)
        .chain(
            STATIONS
                .iter()
                .flat_map(|s| [s.name.to_owned(), s.name.to_uppercase()]),
        );
    let mut cases = 0;
    for query in queries {
        for runner in [&mut old, &mut new] {
            runner
                .dispatch(
                    node(runner, "station-search"),
                    Event::Input(query.clone().into()),
                )
                .unwrap();
        }
        assert_eq!(
            text_under(&new, "stations-screen"),
            text_under(&old, "stations-screen"),
            "picker text for {query:?}"
        );
        assert_eq!(
            new.derive("matches"),
            old.resource("matches"),
            "search result for {query:?}"
        );
        cases += 1;
    }
    assert_eq!(cases, 24);
    println!("{cases} station queries compared");
}

fn retained_board_bytes(value: &Value, seen: &mut BTreeSet<usize>) -> usize {
    // ThinArc and ArcStr each store two words before the items or UTF-8 bytes.
    // Count shared allocations once and omit allocator rounding.
    let header = 2 * std::mem::size_of::<usize>();
    match value {
        Value::List(items) | Value::Record(items) if seen.insert(items.addr()) => {
            header
                + std::mem::size_of_val(items.as_slice())
                + items
                    .iter()
                    .map(|item| retained_board_bytes(item, seen))
                    .sum::<usize>()
        }
        Value::HeapStr(_) if seen.insert(value.str_identity().unwrap() as usize) => {
            header + value.text_len()
        }
        _ => 0,
    }
}

#[test]
fn home_baked_plan_holds_the_seeded_timetable() {
    let old = native_plan(false);
    let new = fixture_plan(false);
    assert!(
        new.resources.is_empty(),
        "the fixture runs on baked answers"
    );
    let answers = HomeAnswers::read().query("dailyBoards", &[]).unwrap();
    let Value::List(stations) = &answers else {
        panic!("a list of station boards")
    };
    assert_eq!(stations.len(), STATIONS.len());
    let mut rows = 0;
    let mut largest = 0;
    for (station, row) in STATIONS.iter().zip(stations.iter()) {
        let Value::Record(fields) = row else {
            panic!("a station's boards")
        };
        assert_eq!(fields[0].as_str(), Some(station.id));
        let mut both = 0;
        for (board, direction) in fields[1..].iter().zip(["north", "south"]) {
            let original = Caltrain
                .query(
                    "board",
                    &[
                        Value::str(station.id),
                        Value::str(direction),
                        Value::Number(DAY_START_MS),
                    ],
                )
                .unwrap();
            assert_eq!(*board, original);
            let Value::List(departures) = board else {
                panic!("a list of departures")
            };
            assert!(departures.len() <= 48);
            both += departures.len();
        }
        largest = largest.max(both);
        rows += both;
    }
    assert_eq!((rows, largest), (768, 96));
    let clock = Rc::new(Cell::new(0.0));
    let native = boot(&old, &clock, false);
    let fixture = boot(&new, &clock, false);
    assert_eq!(fixture.derive("dailyBoards"), Some(&answers));
    let native_bytes: usize = ["northBoard", "southBoard"]
        .iter()
        .map(|name| retained_board_bytes(native.resource(name).unwrap(), &mut BTreeSet::new()))
        .sum();
    let fixture_bytes = retained_board_bytes(&answers, &mut BTreeSet::new());
    println!(
        "native / fixture plans: {} / {}; retained board allocations: {native_bytes} / {fixture_bytes}",
        old.encode().len(),
        new.encode().len(),
    );
}

#[test]
fn an_unknown_station_changes_no_home_state() {
    let clock = Rc::new(Cell::new(0.0));
    let mut old = boot(&native_plan(false), &clock, false);
    let mut new = boot(&fixture_plan(false), &clock, false);
    for runner in [&mut old, &mut new] {
        press(runner, "change-station");
        runner
            .dispatch(node(runner, "station-search"), Event::Input("Palo".into()))
            .unwrap();
    }
    assert!(old
        .act("selectStation", vec![Value::str("absent")])
        .is_err());
    new.act("selectStation", vec![Value::str("absent")])
        .unwrap();
    for slot in ["stationId", "nav", "query", "searchFocused"] {
        assert_eq!(new.slot(slot), old.slot(slot), "{slot}");
    }
    assert_eq!(
        text_under(&new, "stations-screen"),
        text_under(&old, "stations-screen")
    );
}
