//! The SDK matrix's programs on the floor: each pinned bundle linked and
//! compiled as the matrix links it, evaluated (`ready`) and then asked its
//! operation (`runFixture`), printing how far each got and the first thing
//! it lacked. `js/vm`'s record is the matrix's pinned ledger.
//!
//!     sdk BUNDLE-DIRECTORY MATRIX-TOML
#[allow(dead_code)]
#[path = "../../conformance/tests/sdk/trace.rs"]
mod trace;
use exact_js_floor::{heap::Vm, Config};
use exact_js_syntax::{analyze, modules, Mode};
use exact_js_vm_api::platform::{HostEntry, UNITS};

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

/// An operation's answer: a settled promise's value, compared with the
/// matrix's pinned answer.
unsafe fn answered(vm: &mut Vm, v: exact_js_floor::value::V, expected: &str) -> String {
    use exact_js_floor::value::*;
    let mut v = v;
    if vm.is_promise(v) {
        let state = vm.atom(b"\0promiseState");
        let value = vm.atom(b"\0promiseValue");
        let s = *vm.own(v, state).unwrap().0;
        v = *vm.own(v, value).unwrap().0;
        if as_int(s) != 1 {
            let m = vm.atom(b"message");
            let text = if is_obj(v) {
                vm.get(v, m).map(|m| vm.describe(m)).unwrap_or_default()
            } else {
                vm.describe(v)
            };
            return format!("operation\tpromise state {}: {}", as_int(s), text);
        }
    }
    let text = if is_str(v) {
        String::from_utf8_lossy(vm.bytes(v)).into_owned()
    } else {
        vm.describe(v)
    };
    let same = if text == expected {
        "equal"
    } else {
        "different"
    };
    format!("answered\t{same}\t{text}")
}

/// A thrown record's message, if it has one.
unsafe fn message(vm: &mut Vm) -> String {
    let thrown = vm.thrown;
    if !exact_js_floor::value::is_obj(thrown) {
        return String::new();
    }
    let atom = vm.atom(b"message");
    match vm.get(thrown, atom) {
        Ok(m) => vm.describe(m),
        Err(_) => String::new(),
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
        // SAFETY: the realm is used on this thread alone.
        let line = unsafe {
            let config = Config {
                fuel: 2,
                mem: true,
                roots: 2,
                ..Default::default()
            };
            let mut vm = Vm::new(2 * (64 << 17));
            config.install(&mut vm);
            vm.load(&artifact, config.options());
            vm.fuel = std::env::var("SDK_FUEL")
                .ok()
                .and_then(|f| f.parse().ok())
                .unwrap_or(32_000_000);
            match vm.run_export("ready", &[]) {
                Err(e) => {
                    if std::env::var_os("SDK_SITE").is_some() {
                        let (f, i, _) = vm.stop_site();
                        let code = exact_js_floor::decode::decode(&artifact.functions[f as usize]);
                        for inst in code.iter().skip((i as usize).saturating_sub(12)).take(16) {
                            eprintln!("{name} fn {f} {:?} {:?}", inst.op, inst.args);
                        }
                        for inst in code.iter().skip((i as usize).saturating_sub(12)).take(16) {
                            for &x in &inst.args[..inst.op.operands().len()] {
                                if let Some(k) = artifact.constants.get(x as usize) {
                                    eprintln!("  arg {x}: {k:?}");
                                }
                            }
                        }
                        for k in &artifact.constants[..artifact.constants.len().min(0)] {
                            eprintln!("{k:?}");
                        }
                    }
                    if std::env::var_os("SDK_FUEL").is_some() {
                        eprintln!("stop {:?}", vm.stop_site());
                    }
                    format!("ready\t{:?}: {} {}", e.0, e.1, message(&mut vm))
                }
                Ok(_) => {
                    vm.fuel = 32_000_000;
                    // The recorded replies, delivered one a turn as the
                    // matrix delivers them to js/vm.
                    let mut host = trace::Trace::new(trace::recorded(&name));
                    match vm.run_export_with("runFixture", &[], &mut host) {
                        Err(e) => format!("operation\t{:?}: {} {}", e.0, e.1, message(&mut vm)),
                        Ok(v) => {
                            vm.scratch.push(v);
                            let mut failed = None;
                            while let Some((request, completion)) = host.reply() {
                                vm.fuel = 32_000_000;
                                if let Err(e) = vm.deliver_with(request, completion, &mut host) {
                                    failed = Some(format!("deliver\t{:?}: {}", e.0, e.1));
                                    break;
                                }
                                if let Some(r) = host.refusal() {
                                    failed = Some(format!("host\t{r}"));
                                    break;
                                }
                            }
                            let v = vm.scratch.pop().unwrap();
                            failed.unwrap_or_else(|| answered(&mut vm, v, &expected))
                        }
                    }
                }
            }
        };
        println!("{name}\t{line}");
    }
}
