//! Count visits to the clock predicate in the compiled board derives.

use super::{boot, fixture_plan, oracle};
use exact_core_eval::{lower, run, Scope, Step, Trap};
use exact_plan::{Plan, SlotsId, Value};
use std::{cell::Cell, fs, rc::Rc, time::Instant};

struct Visits<'a> {
    input: &'a Value,
    day: u32,
    clock: SlotsId,
    reads: Cell<usize>,
}

impl Scope for Visits<'_> {
    fn slot(&mut self, id: SlotsId, _: usize) -> Result<Value, Trap> {
        if id == self.clock {
            self.reads.set(self.reads.get() + 1);
            return Ok(Value::Number(0.0));
        }
        Ok(Value::Unit)
    }
    fn derive(&mut self, id: u32, _: usize) -> Result<Value, Trap> {
        assert_eq!(id, self.day);
        Ok(self.input.clone())
    }
    fn executable(&self, _: u32) -> Option<Rc<[Step]>> {
        None
    }
    fn cut(&self, _: Option<u32>) -> Option<u16> {
        None
    }
}

fn visits(plan: &Plan, board: &str, day: &str, departure: &Value, size: usize) -> (usize, u128) {
    let clock = SlotsId(
        plan.slots
            .iter()
            .position(|s| plan.str(s.name) == "nowMs")
            .unwrap() as u32,
    );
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
    let steps: Vec<Step> = lower(plan.code(body)).unwrap();
    let input = Value::list(vec![departure.clone(); size]);
    let mut scope = Visits {
        input: &input,
        day,
        clock,
        reads: Cell::new(0),
    };
    let start = Instant::now();
    let result = run(&steps, plan, &mut scope).unwrap();
    let nanos = start.elapsed().as_nanos();
    assert_eq!(result, input);
    (scope.reads.get(), nanos)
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
