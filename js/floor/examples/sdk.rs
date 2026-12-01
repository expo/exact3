//! The SDK matrix's programs on the floor: each pinned bundle linked and
//! compiled as the matrix links it, evaluated (`ready`) and then asked its
//! operation (`runFixture`) through the engine interface, printing how far
//! each got and the first thing it lacked. `js/vm`'s record is the matrix's
//! pinned ledger.
//!
//!     sdk BUNDLE-DIRECTORY MATRIX-TOML
#[allow(dead_code)]
#[path = "../../conformance/tests/sdk/trace.rs"]
mod trace;
use exact_js_floor::realm::{FloorProgram, FloorRealm};
use exact_js_syntax::{analyze, modules, Mode};
use exact_js_vm_api::platform::{HostEntry, UNITS};
use exact_js_vm_api::{CallOutcome, Failure, JsRealm, Limits, Shape, Value};

const BELL: &str = "export function silence(request) {}";

fn operations(matrix: &str) -> Vec<(String, String, String)> {
    let mut out = vec![];
    for block in matrix.split("[[bundle]]").skip(1) {
        let name = block
            .lines()
            .find_map(|l| l.strip_prefix("name = "))
            .unwrap()
            .trim_matches('"')
            .to_string();
        let op = block
            .split("operation = '''")
            .nth(1)
            .and_then(|s| s.split("'''").next())
            .unwrap_or("")
            .to_string();
        let answer = block
            .lines()
            .find_map(|l| l.strip_prefix("answer = '"))
            .map(|a| a.trim_end_matches('\'').to_string())
            .unwrap_or_default();
        out.push((name, op, answer));
    }
    out
}

/// An operation's answer, compared with the matrix's pinned answer.
fn answered(r: Result<Value, Failure>, expected: &str) -> String {
    match r {
        Ok(v) => {
            let text = v.as_str().unwrap_or_default().to_string();
            let same = if text == expected {
                "equal"
            } else {
                "different"
            };
            format!("answered\t{same}\t{text}")
        }
        Err(e) => format!("operation\t{}", failure(&e)),
    }
}
fn failure(e: &Failure) -> String {
    match e {
        Failure::Thrown(t) => format!("thrown: {}", t.text),
        Failure::Limit(k) => format!("limit: {k:?}"),
        Failure::Refused(r) => format!("{}: {}", r.code, r.message),
    }
}

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    let matrix = std::fs::read_to_string(std::env::args().nth(2).unwrap()).unwrap();
    let options = exact_js_syntax::Options {
        platform_units: UNITS,
        ..Default::default()
    };
    for (name, operation, expected) in operations(&matrix) {
        let source = std::fs::read_to_string(dir.join(format!("{name}.mjs"))).unwrap();
        let Ok(bundle) = analyze(&source, Mode::Module, &options) else {
            println!("{name}\tinput\trefused at admission, as js/vm refuses it");
            continue;
        };
        let wrapper = format!(
            r#"
        import * as sdk from "./bundle.mjs";
        async function fixtureOperation() {{ {operation} }}
        export function ready() {{}}
        export async function runFixture() {{
            return JSON.stringify(await fixtureOperation());
        }}
    "#
        );
        let fixture_units = analyze(&wrapper, Mode::Module, &options)
            .unwrap()
            .required_units;
        let units: Vec<_> =
            exact_js_platform::selected(bundle.required_units | fixture_units).collect();
        let imports: String = units
            .iter()
            .map(|unit| format!("import {:?};\n", unit.module))
            .collect();
        let wrapper = imports + &wrapper;
        let graph = modules::link("fixture.mjs", &wrapper, &options, |from, path| {
            match (from, path) {
                ("fixture.mjs", "./bundle.mjs") => Some(modules::Source {
                    name: "bundle.mjs".into(),
                    text: source.clone(),
                }),
                ("bundle.mjs", "@fixture/bell") => Some(modules::Source {
                    name: path.into(),
                    text: BELL.into(),
                }),
                (from, module) if from == "fixture.mjs" || from.starts_with("exact:") => units
                    .iter()
                    .find(|unit| unit.module == module)
                    .map(|unit| modules::Source {
                        name: unit.module.into(),
                        text: unit.source.into(),
                    }),
                _ => None,
            }
        });
        let Ok(graph) = graph else {
            println!("{name}\tlink\t-");
            continue;
        };
        let mut entries: Vec<HostEntry> = units
            .iter()
            .flat_map(|unit| unit.entries.iter().copied())
            .collect();
        if graph.parts.iter().any(|part| part.name == "@fixture/bell") {
            entries.push(HostEntry {
                module: "@fixture/bell",
                name: "silence",
                operation: trace::SILENCE,
                arguments: 1,
                asynchronous: true,
            });
        }
        let Ok((artifact, _)) = exact_js_compile::compile_graph_with_provenance(&graph, &entries)
        else {
            println!("{name}\tcompile\t-");
            continue;
        };
        // Through the engine interface: `ready` evaluates the bundle, then
        // `runFixture` is asked and the recorded replies are delivered one
        // a turn, in the realm's generation, as the matrix delivers them.
        let limits = Limits {
            heap_bytes: 64 << 20,
            call_fuel: 32_000_000,
            task_fuel: 32_000_000,
            ..Default::default()
        };
        let line = match FloorProgram::new(artifact) {
            Err(e) => format!("verify\t{}: {}", e.code, e.message),
            Ok(program) => {
                let mut realm = FloorRealm::new(limits, Default::default());
                let mut host = trace::Trace::new(trace::recorded(&name));
                match realm
                    .load(program)
                    .map(|_| realm.start_call("ready", &[], &[], &Shape::Unit, &mut host))
                {
                    Err(e) => format!("load\t{e:?}"),
                    Ok(CallOutcome::Settled(Err(e))) => format!("ready\t{}", failure(&e)),
                    Ok(CallOutcome::Pending(_)) => "ready\tleft pending".into(),
                    Ok(CallOutcome::Settled(Ok(_))) => {
                        match realm.start_call("runFixture", &[], &[], &Shape::String, &mut host) {
                            CallOutcome::Settled(r) => answered(r, &expected),
                            CallOutcome::Pending(id) => {
                                let mut out = None;
                                while out.is_none() {
                                    let Some((request, completion)) = host.reply() else {
                                        break;
                                    };
                                    let generation = realm.generation();
                                    let turn =
                                        realm.deliver(generation, request, completion, &mut host);
                                    if let Some(e) = turn.failed {
                                        out = Some(format!("deliver\t{}", failure(&e)));
                                    } else if let Some(r) = host.refusal() {
                                        out = Some(format!("host\t{r}"));
                                    } else if let Some((_, r)) =
                                        turn.settled.into_iter().find(|(c, _)| *c == id)
                                    {
                                        out = Some(answered(r, &expected));
                                    }
                                }
                                out.unwrap_or_else(|| "operation\tleft pending".into())
                            }
                        }
                    }
                }
            }
        };
        println!("{name}\t{line}");
    }
}
