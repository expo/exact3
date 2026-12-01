//! The SDK matrix's programs on the floor: each pinned bundle linked and
//! compiled as the matrix links it, evaluated (`ready`) and then asked its
//! operation (`runFixture`), printing how far each got and the first thing
//! it lacked. `js/vm`'s record is the matrix's pinned ledger.
//!
//!     sdk BUNDLE-DIRECTORY MATRIX-TOML
use exact_js_floor::{heap::Vm, Config};
use exact_js_syntax::{analyze, modules, Mode};
use exact_js_vm_api::platform::{HostEntry, UNITS};

const BELL: &str = "export function silence(request) {}";

fn operations(matrix: &str) -> Vec<(String, String)> {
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
        out.push((name, op));
    }
    out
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
    for (name, operation) in operations(&matrix) {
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
                operation: 0,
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
            vm.fuel = 32_000_000;
            match vm.run_export("ready", &[]) {
                Err(e) => {
                    if std::env::var_os("SDK_SITE").is_some() {
                        let (f, i, _) = vm.stop_site();
                        let code = exact_js_floor::decode::decode(&artifact.functions[f as usize]);
                        for inst in code.iter().skip((i as usize).saturating_sub(6)).take(8) {
                            eprintln!("{name} fn {f} {:?} {:?}", inst.op, inst.args);
                        }
                        for k in &artifact.constants[..artifact.constants.len().min(0)] {
                            eprintln!("{k:?}");
                        }
                    }
                    format!("ready\t{:?}: {} {}", e.0, e.1, message(&mut vm))
                }
                Ok(_) => {
                    vm.fuel = 32_000_000;
                    match vm.run_export("runFixture", &[]) {
                        Err(e) => format!("operation\t{:?}: {} {}", e.0, e.1, message(&mut vm)),
                        Ok(v) => format!("answered\t{}", vm.describe(v)),
                    }
                }
            }
        };
        println!("{name}\t{line}");
    }
}
