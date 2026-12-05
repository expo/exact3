//! The real Notes plan on the core beside the current engine: boot, every turn of its
//! matrix and every reply schedule ([`notes::SCHEDULES`]), at 3, 24 and 60 notes (more
//! than the screen holds), each run's
//! verdicts, requests and URL equal line for line and each applied frame equal or a unit
//! difference in the ledgers' classes. Every schedule is run and every failure reported.
use exact_core_cost::classes::Class;
use exact_core_cost::notes::{compare, schedule, SCHEDULES};
use exact_core_cost::*;

#[test]
fn notes_runs_on_the_core_with_every_frame_equal() {
    let bytes = notes_plan();
    let plan = decode(&bytes);
    let mut failures = vec![];
    let mut classes = [0usize; 3];
    for n in [3, 24, 60] {
        for name in SCHEDULES {
            let reference = schedule(product::notes::core(&plan), name, n);
            let core = match core(&plan) {
                Ok(e) => schedule(e, name, n),
                Err(why) => {
                    failures.push(format!("{name} at {n}: the core refuses Notes: {why}"));
                    continue;
                }
            };
            match compare(&reference, &core) {
                Ok(class) => {
                    classes[class as usize] += 1;
                    println!("SCHEDULE {name} at {n}: {class:?}");
                }
                Err(why) => {
                    classes[Class::Differs as usize] += 1;
                    failures.push(format!("{name} at {n}: {why}"));
                }
            }
        }
    }
    println!("SCHEDULES equal, unit, differs: {classes:?}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(classes.iter().sum::<usize>(), 3 * SCHEDULES.len());
}

/// The comparison refuses a run whose lines or frames are another schedule's.
#[test]
fn a_run_compared_with_another_schedules_is_refused() {
    let bytes = notes_plan();
    let plan = decode(&bytes);
    let equal = schedule(product::notes::core(&plan), "list-reply-equal", 3);
    let changed = schedule(core(&plan).unwrap(), "list-reply-changed", 3);
    let why = compare(&equal, &changed).expect_err("another schedule's run");
    assert!(why.contains("frame") || why.contains("line"), "{why}");
}

/// Notes in viewports its detail and missing-page columns overflow: the schedules that
/// show them at heights from 40 to 120 points, across the 58 the detail needs on this
/// measurer and the missing page's own height, and the missing page for an unmatched
/// path of 1,500 characters, taller than a 320 by 480 viewport. The current engine keeps
/// their items' sizes there, and so does the core: every turn and frame is equal.
#[test]
fn notes_in_viewports_its_columns_overflow_runs_as_the_current_engine() {
    use exact_core_cost::notes::{list, Answer, Driver, Run};
    use exact_engine_api::{Engine, Viewport};
    fn missing<E: Engine>(mut d: Driver<E>, path: &str) -> Run {
        d.open(path);
        d.reply("/notes", Answer::Ok(&list(3, false)), false);
        d.press("not-found-home");
        d.finish()
    }
    let bytes = notes_plan();
    let plan = decode(&bytes);
    let long = format!("/{}", "x".repeat(1500));
    let mut failures = vec![];
    let mut runs = 0;
    for height in [40., 50., 57., 58., 59., 66., 80., 100., 120., 480.] {
        let viewport = Viewport { height, ..VIEWPORT };
        let product_engine = || {
            let host = exact_core_engine::HostInputs {
                viewport,
                platform: Box::new(Font),
                column: exact_style_api::css::metrics::column(),
            };
            product::notes::Core::product(&plan, 7, host, product::notes::LINKS).unwrap()
        };
        let core = || {
            let host = exact_core_engine::HostInputs {
                viewport,
                platform: Box::new(Font),
                column: exact_style_api::css::metrics::column(),
            };
            exact_core_engine::CoreEngine::new(&plan, 7, host).unwrap()
        };
        let mut pairs = vec![];
        for name in [
            "press-to-detail",
            "type",
            "save-failed",
            "not-found-and-home",
        ] {
            pairs.push((
                name,
                schedule(product_engine(), name, 3),
                schedule(core(), name, 3),
            ));
        }
        pairs.push((
            "long path",
            missing(Driver::new(product_engine()), &long),
            missing(Driver::new(core()), &long),
        ));
        for (name, reference, core) in pairs {
            runs += 1;
            if let Err(why) = compare(&reference, &core) {
                failures.push(format!("{name} at 320 by {height}: {why}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(runs, 50);
}
