//! Fixed publication answers from the native timetable.

use super::timetable::{Caltrain, DAY_START_MS, STATIONS};
use exact_data_seam::{DataError, DataSource, Value};
use std::{fmt::Write, fs, path::Path};

pub(super) struct HomeAnswers([(&'static str, Vec<Value>, Value); 4]);

fn named(answer: Value, orders: &[&[&str]]) -> Value {
    let orders = orders
        .iter()
        .map(|names| Value::list(names.iter().copied().map(Value::str).collect()))
        .collect();
    Value::record(vec![Value::list(orders), answer])
}

fn bake_answer(name: &str, answer: Value) -> Value {
    let station: &[&str] = &["id", "name", "zone", "distance"];
    let departure: &[&str] = &["id", "train", "service", "headsign", "at"];
    let orders: &[&[&str]] = match name {
        "defaultLocation" => &[&["lat", "lon"]],
        "nearest" | "stations" => &[station],
        "dailyBoards" => &[&["id", "north", "south"], departure, departure],
        _ => panic!("no Rust field order for {name}"),
    };
    named(answer, orders)
}

impl HomeAnswers {
    pub(super) fn read() -> Self {
        let mut native = Caltrain;
        let location = native.query("defaultLocation", &[]).unwrap();
        let nearest_args = vec![location.clone(), Value::Number(3.0)];
        let stations_args = vec![location.clone()];
        let nearest = native.query("nearest", &nearest_args).unwrap();
        let stations = native.query("stations", &stations_args).unwrap();
        let boards = STATIONS
            .iter()
            .map(|station| {
                let id = Value::str(station.id);
                let [north, south] = ["north", "south"].map(|direction| {
                    native
                        .query(
                            "board",
                            &[
                                id.clone(),
                                Value::str(direction),
                                Value::Number(DAY_START_MS),
                            ],
                        )
                        .unwrap()
                });
                Value::record(vec![id, north, south])
            })
            .collect();
        Self([
            ("defaultLocation", vec![], location),
            ("nearest", nearest_args, nearest),
            ("stations", stations_args, stations),
            ("dailyBoards", vec![], Value::list(boards)),
        ])
    }

    pub(super) fn write_crate_source(&self, entry: &Path) {
        // The evaluator projects literal query arms from one app-local library.
        let mut source = String::from(
            "use exact_data_seam::{DataError, DataSource, Value};\n\
             pub struct HomeAnswers;\n\
             impl DataSource for HomeAnswers {\n\
             fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {\n\
             match source {\n",
        );
        for (name, args, answer) in &self.0 {
            let args = Value::list(args.clone()).to_bytes();
            write!(source, "{name:?} => fixed(args, &{args:?}, ").unwrap();
            literal(&mut source, &bake_answer(name, answer.clone()));
            source.push_str("),\n");
        }
        source.push_str(
            r#"other => Err(DataError::UnknownSource(other.into())),
}
}
}

enum Row {
    Text(&'static str),
    Number(f64),
    List(&'static [Row]),
    Record(&'static [Row]),
}

fn value(row: &Row) -> Value {
    match row {
        Row::Text(text) => Value::str(*text),
        Row::Number(n) => Value::Number(*n),
        Row::List(rows) => Value::list(rows.iter().map(value).collect()),
        Row::Record(rows) => Value::record(rows.iter().map(value).collect()),
    }
}

fn fixed(args: &[Value], expected: &[u8], answer: Row) -> Result<Value, DataError> {
    if Value::list(args.to_vec()).to_bytes() != expected {
        return Err(DataError::BadArguments("expected fixed Home publication arguments".into()));
    }
    Ok(value(&answer))
}
"#,
        );
        fs::write(entry, source).unwrap();
    }
}

// A fresh decode of the entire timetable exhausts the evaluator's fuel.
// Supply typed literals with the same station, departure and field order.
fn literal(out: &mut String, v: &Value) {
    match v {
        Value::Number(n) => write!(out, "Row::Number({n:?})").unwrap(),
        Value::List(items) | Value::Record(items) => {
            out.push_str(if matches!(v, Value::List(_)) {
                "Row::List(&["
            } else {
                "Row::Record(&["
            });
            for part in items.iter() {
                literal(out, part);
                out.push(',');
            }
            out.push_str("])");
        }
        text => write!(
            out,
            "Row::Text({:?})",
            text.as_str().expect("fixed timetable text")
        )
        .unwrap(),
    }
}

impl DataSource for HomeAnswers {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        let (_, expected, answer) = self
            .0
            .iter()
            .find(|(name, _, _)| *name == source)
            .ok_or_else(|| DataError::UnknownSource(source.into()))?;
        if args != expected {
            return Err(DataError::BadArguments(
                "expected fixed Home publication arguments".into(),
            ));
        }
        Ok(answer.clone())
    }
}

#[test]
fn rust_bake_refuses_reordered_same_type_caltrain_fields() {
    let bake = |fields| {
        let source = format!(
            "type Location = {{\n{fields}\n}}\n\ncomponent App:\n  resource location = defaultLocation() as shape Location\n  view:\n    text location.lat.toString() testId=\"latitude\"\n"
        );
        let plan = contract::compile(&source).unwrap();
        let entry = exact_static_web::RustBakeEntry::new(&plan).unwrap();
        let mut answers = HomeAnswers::read();
        let mut calls = 0;
        let baked = entry.evaluate(|request| {
            let Value::Record(values) = Value::from_bytes(request).unwrap() else {
                panic!("expected the Rust bake request record");
            };
            let [source, Value::List(args)] = values.as_ref() else {
                panic!("expected the source name and arguments");
            };
            calls += 1;
            let name = source.as_str().unwrap();
            answers
                .query(name, args)
                .map(|value| bake_answer(name, value))
                .map_err(|error| {
                    exact_static_web::RustBakeRefusal::new("probe.source", format!("{error:?}"))
                })
        });
        assert_eq!(calls, 1);
        baked
    };
    let latitude = |plan| {
        let runner = exact_core_engine::project_static_snapshot(&plan, &[]).unwrap();
        let key = runner.tree().find_by_test_id("latitude")[0];
        runner
            .tree()
            .node_by_key(key)
            .unwrap()
            .props
            .str(exact_kernel_style::PropId::Text)
            .unwrap()
            .to_owned()
    };
    let control = latitude(bake("  lat: number,\n  lon: number,").unwrap());
    assert_eq!(control, "37.3947");
    match bake("  lon: number,\n  lat: number,") {
        Ok(plan) => panic!(
            "the reordered Rust bake was accepted, and latitude rendered {} (control: {control})",
            latitude(plan)
        ),
        Err(error) => {
            assert_eq!(error.source.as_deref(), Some("defaultLocation"));
            assert_order(&error, "[\"lon\", \"lat\"]", "[\"lat\", \"lon\"]");
        }
    }
}

fn assert_order(error: &exact_static_web::RustBakeRefusal, expected: &str, actual: &str) {
    assert_eq!(error.id, "web.rust-bake-type");
    assert!(
        error
            .detail
            .contains(&format!("Shape Location declares {expected}")),
        "{error:?}"
    );
    assert!(
        error
            .detail
            .contains(&format!("Rust answers with {actual}")),
        "{error:?}"
    );
}

pub(super) fn reordered_publication_is_refused(app: &Path, work: &Path) {
    let entry = app.join("app.contract");
    let authored = fs::read_to_string(&entry).unwrap();
    let order = "type Location = {\n  lat: number,\n  lon: number,\n}";
    assert_eq!(authored.matches(order).count(), 1);
    fs::write(
        &entry,
        authored.replacen(
            order,
            "type Location = {\n  lon: number,\n  lat: number,\n}",
            1,
        ),
    )
    .unwrap();
    for (mode, development) in [("release", false), ("development", true)] {
        let out = work.join(format!("reordered-{mode}"));
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.into(),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_ne!(
            result.exit_code, 0,
            "{mode} accepted a reordered Rust record"
        );
        assert!(!out.exists(), "{mode} published before checking the answer");
        assert!(
            result.findings.iter().any(|f| f.id == "web.rust-bake-type"
                && f.message
                    .contains("App source defaultLocation: Shape Location")
                && f.message.contains("[\"lon\", \"lat\"]")
                && f.message.contains("[\"lat\", \"lon\"]")),
            "{:?}",
            result.findings
        );
    }
    fs::write(entry, authored).unwrap();
}

#[test]
fn rust_bake_checks_names_in_lists_and_nested_records() {
    let location = Value::record(vec![Value::Number(10.0), Value::Number(20.0)]);
    for (shape, selection, value, outer_orders) in [
        (
            "Location[]",
            "(match first(locations) { case some(point) => point.lat, case none => 0 })",
            Value::list(vec![location.clone()]),
            vec![],
        ),
        (
            "Reply",
            "locations.point.lat",
            Value::record(vec![location]),
            vec![&["point"][..]],
        ),
    ] {
        let compile = |fields| {
            contract::compile(&format!(
                "type Location = {{\n{fields}\n}}\ntype Reply = {{ point: Location }}\n\ncomponent App:\n  resource locations = getLocations() as shape {shape}\n  view:\n    text {selection}.toString() testId=\"latitude\"\n"
            )).unwrap()
        };
        let mut orders = outer_orders;
        orders.push(&["lat", "lon"]);
        let answer = named(value.clone(), &orders);
        let correct = compile("  lat: number,\n  lon: number,");
        let entry = exact_static_web::RustBakeEntry::new(&correct).unwrap();
        let baked = entry.evaluate(|_| Ok(answer.clone())).unwrap();
        let folded = entry.fold(baked).unwrap();
        let runner = exact_core_engine::project_static_snapshot(&folded, &[]).unwrap();
        let key = runner.tree().find_by_test_id("latitude")[0];
        let node = runner.tree().node_by_key(key).unwrap();
        assert_eq!(node.props.str(exact_kernel_style::PropId::Text), Some("10"));
        assert!(
            entry.evaluate(|_| Ok(value.clone())).is_err(),
            "unnamed positional records"
        );
        for (fields, expected) in [
            ("  lon: number,\n  lat: number,", "[\"lon\", \"lat\"]"),
            (
                "  lat: number,\n  renamed: number,",
                "[\"lat\", \"renamed\"]",
            ),
        ] {
            let compiled = compile(fields);
            let entry = exact_static_web::RustBakeEntry::new(&compiled).unwrap();
            let refusal = entry.evaluate(|_| Ok(answer.clone())).unwrap_err();
            assert_order(&refusal, expected, "[\"lat\", \"lon\"]");
        }
    }
}

#[test]
fn native_caltrain_rust_publication_requires_a_carrier_before_baking() {
    let app = Path::new(super::ROOT).join("../apps/caltrain/app.contract");
    let plan = contract::compile_path(&app).unwrap();
    match exact_static_web::RustBakeEntry::new(&plan) {
        Ok(_) => panic!("native Caltrain still needs runtime Rust queries"),
        Err(error) => assert_eq!(error.id, "web.rust-bake-carrier", "{error:?}"),
    }
}
