//! Count visits to the clock predicate in the compiled board derives.

use super::{boot, fixture_plan, oracle};
use exact_engine_api::host_seams::vm::{self, Demand, Env, Outcome, Read, Strings, Trap};
use exact_plan::{Opcode, Plan, Value};
use std::{cell::Cell, fs, rc::Rc, time::Instant};

struct Visits<'a> {
    input: &'a Value,
    day: u32,
    clock: usize,
    reads: Cell<usize>,
}

impl Demand for Visits<'_> {
    fn derive(&self, index: u32, _: &Env<'_>, _: usize) -> Result<Outcome, Trap> {
        assert_eq!(index, self.day);
        Ok(Outcome {
            value: self.input.clone(),
            ..Outcome::default()
        })
    }

    fn read(&self, (op, index): Read, _: &Env<'_>) {
        if op == Opcode::LoadSlot && index as usize == self.clock {
            self.reads.set(self.reads.get() + 1);
        }
    }
}

fn visits(plan: &Plan, board: &str, day: &str, departure: &Value, size: usize) -> (usize, u128) {
    let clock = plan
        .slots
        .iter()
        .position(|s| plan.str(s.name) == "nowMs")
        .unwrap();
    let day = plan
        .derives
        .iter()
        .position(|d| plan.str(d.name) == day)
        .unwrap() as u32;
    let body = plan
        .derives
        .iter()
        .find(|d| plan.str(d.name) == board)
        .unwrap()
        .body;
    let input = Value::list(vec![departure.clone(); size]);
    let count = Visits {
        input: &input,
        day,
        clock,
        reads: Cell::new(0),
    };
    let mut slots = vec![Value::Unit; plan.slots.len()];
    slots[clock] = Value::Number(0.0);
    let env = Env {
        demand: Some(&count),
        plan,
        strings: &Strings::new(plan),
        router: None,
        lists: None,
        format: None,
        geometry: None,
        slots: &slots,
        derives: &[],
        resources: (&[][..]).into(),
        params: &[],
        frames: &[],
        now_ms: 0.0,
        pending_resources: (&[][..]).into(),
        current_resources: (&[][..]).into(),
        failed_resources: (&[][..]).into(),
        failed_why: (&[][..]).into(),
        pending_mutations: &[],
        failed_mutations: &[],
        store_dependent_derives: &[],
        store_dependent_resources: (&[][..]).into(),
    };
    let start = Instant::now();
    let result = vm::eval(plan.code(body), &env, &[]).unwrap();
    let nanos = start.elapsed().as_nanos();
    assert_eq!(result.value, input);
    (count.reads.get(), nanos)
}

#[test]
fn each_board_filter_visits_its_whole_day_once() {
    let plan = fixture_plan(false);
    let runner = boot(&plan, &Rc::new(Cell::new(0.0)), false);
    let Value::List(rows) = runner.derive("northDay").unwrap() else {
        panic!("north list")
    };
    let path = oracle::fixture_entry();
    let source = fs::read_to_string(&path).unwrap();
    let predicate = "northDay.filter(d => d.at >= nowMs)";
    let start = oracle::once(&source, predicate);
    let mut seed = source;
    seed.insert_str(start + predicate.len(), ".filter(d => d.at >= nowMs)");
    let seed = contract::compile_path_source(&path, &seed).unwrap();

    for size in [6, 48, 384] {
        let (north, north_ns) = visits(&plan, "northBoard", "northDay", &rows[0], size);
        let (south, south_ns) = visits(&plan, "southBoard", "southDay", &rows[0], size);
        let (repeated, _) = visits(&seed, "northBoard", "northDay", &rows[0], size);
        assert_eq!((north, south), (size, size));
        assert_eq!(repeated, size * 2);
        assert!(repeated > size);
        println!(
            "board rows {size}: north {north}/{north_ns}ns, south {south}/{south_ns}ns, seed {repeated}"
        );
    }
}
