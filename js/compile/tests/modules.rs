use exact_js_compile::compile_graph;
use exact_js_syntax::modules::{link, Source};
use exact_js_vm::Realm;
use exact_js_vm_api::*;

struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host post");
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host call");
    }
}
fn load(text: &str, sources: &[(&str, &str)]) -> Realm {
    load_exports(text, sources, &[])
}

fn load_exports(text: &str, sources: &[(&str, &str)], direct: &[&str]) -> Realm {
    let graph = link("main.js", text, &Default::default(), |_, name| {
        let name = name.strip_prefix("./")?;
        let text = if name == "main.js" {
            text
        } else {
            sources.iter().find(|(part, _)| part == &name)?.1
        };
        Some(Source {
            name: name.into(),
            text: text.into(),
        })
    })
    .unwrap();
    let artifact = compile_graph(&graph, direct).unwrap();
    let mut realm = Realm::new(Limits::default(), SessionInputs::default());
    realm
        .load(Realm::verify_bytecode(&artifact.encode()).unwrap())
        .unwrap();
    realm
}
fn call(realm: &mut Realm, export: &str, shape: &Shape) -> CallOutcome {
    realm.start_call(export, &[], &[], shape, &mut Local)
}

#[test]
fn seeded_cycles_and_namespace_reads_share_bindings_after_restore() {
    let mut realm = load(
        "
        import {value, increment} from './middle.js';
        import * as namespace from './dependency.js';
        export function offset() { return 6 }
        export function mutate() { increment() }
        export function read() {
            return value === namespace.value &&
                Object.getPrototypeOf(namespace) === null &&
                !Object.isExtensible(namespace) &&
                Reflect.set(namespace, 'value', 0) === false &&
                Object.getOwnPropertyDescriptor(namespace, 'value').value === value
                ? value : -1
        }",
        &[
            ("middle.js", "export * from './dependency.js'"),
            ("dependency.js", "import {offset} from './main.js'; export let value = offset(); export function increment() { value++ }"),
        ],
    );
    assert_eq!(
        call(&mut realm, "read", &Shape::Number),
        CallOutcome::Settled(Ok(Value::Number(6.)))
    );
    let snapshot = realm.snapshot().unwrap();
    let mut fork = Realm::fork(&snapshot).unwrap();
    let mut restored =
        Realm::from_checkpoint(&Realm::encode_snapshot(&snapshot), Limits::default()).unwrap();
    for current in [&mut fork, &mut restored] {
        assert_eq!(
            call(current, "mutate", &Shape::Unit),
            CallOutcome::Settled(Ok(Value::Unit))
        );
        assert_eq!(
            call(current, "read", &Shape::Number),
            CallOutcome::Settled(Ok(Value::Number(7.)))
        );
    }
    assert_eq!(
        call(&mut realm, "read", &Shape::Number),
        CallOutcome::Settled(Ok(Value::Number(6.)))
    );
}

#[test]
fn seeded_early_access_to_a_cyclic_binding_throws() {
    let mut realm = load(
        "import './other.js'; export let value = 1; export function run() {}",
        &[("other.js", "import {value} from './main.js'; value")],
    );
    let result = call(&mut realm, "run", &Shape::Unit);
    assert!(
        matches!(result, CallOutcome::Settled(Err(Failure::Thrown(error))) if error.starts_with("ReferenceError"))
    );
}

#[test]
fn seeded_a_missing_named_export_is_refused_during_linking() {
    let result = link(
        "main.js",
        "import {value} from './empty.js'",
        &Default::default(),
        |_, specifier| {
            Some(Source {
                name: specifier.to_owned(),
                text: String::new(),
            })
        },
    );
    assert!(
        matches!(result, Err(errors) if errors[0].code == "s2.resolution" && errors[0].message.contains("missing export value"))
    );
}

#[test]
fn seeded_literal_import_uses_one_lazy_evaluation_and_one_namespace() {
    let mut realm = load(
        "globalThis.evaluations = 0;
         export async function run() {
            const initial = evaluations;
            const first = import('./chunk.js'), second = import('./chunk.js');
            if (evaluations !== initial || first === second) return -1;
            const a = await first, b = await second;
            return a === b && a.meta === b.meta &&
                Object.getPrototypeOf(a.meta) === null && a.meta.url === 'exact:/chunk.js' &&
                a.value === 7 ? evaluations : -2;
         }
         export async function missing() {
            try { await import('./missing.js'); } catch (error) { return error instanceof TypeError; }
            return false;
         }",
        &[("chunk.js", "globalThis.evaluations++; export const meta = import.meta; export let value = await 7;")],
    );
    for _ in 0..2 {
        assert_eq!(
            call(&mut realm, "run", &Shape::Number),
            CallOutcome::Settled(Ok(Value::Number(1.)))
        );
    }
    assert_eq!(
        call(&mut realm, "missing", &Shape::Bool),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
}

#[test]
fn seeded_top_level_await_replays_its_pending_exports() {
    let mut realm = load_exports(
        "import { value } from './chunk.js';
         export function read() { return value }
         export function signal() { globalThis.release(7); }",
        &[(
            "chunk.js",
            "export const value = await new Promise(resolve => { globalThis.release = resolve; });",
        )],
        &["signal"],
    );
    let outcome = call(&mut realm, "read", &Shape::Number);
    let CallOutcome::Pending(id) = outcome else {
        panic!("top-level await did not hold the export: {outcome:?}");
    };
    let snapshot = realm.snapshot().unwrap();
    let mut fork = Realm::fork(&snapshot).unwrap();
    let mut restored =
        Realm::from_checkpoint(&Realm::encode_snapshot(&snapshot), Limits::default()).unwrap();
    let mut expected = None;
    for current in [&mut realm, &mut fork, &mut restored] {
        assert_eq!(
            call(current, "signal", &Shape::Unit),
            CallOutcome::Settled(Ok(Value::Unit))
        );
        let turn = current.step_task(&mut Local);
        assert_eq!(turn.settled, vec![(id, Ok(Value::Number(7.)))]);
        let reading = (
            current.fuel_spent(),
            current.charged_bytes(),
            Realm::encode_snapshot(&current.snapshot().unwrap()).digest,
        );
        assert_eq!(expected.get_or_insert(reading), &reading);
    }
}

#[test]
fn seeded_dynamic_import_defers_resolution_and_checks_its_options() {
    let mut realm = load(
        "import { valid } from './good.js' with {};
         export async function run() {
            let checks = 0;
            try { await import('./broken.js'); } catch (e) { if (e instanceof SyntaxError) checks++; }
            try { await import('./good.js', null); } catch (e) { if (e instanceof TypeError) checks++; }
            try { await import('./good.js', { get with() { throw 7 } }); } catch (e) { if (e === 7) checks++; }
            try { await import('./good.js', { with: { type: 'json' } }); } catch (e) { if (e instanceof TypeError) checks++; }
            const imported = await import('./good.js', { with: {} });
            return checks === 4 && imported.valid && valid;
         }",
        &[
            ("good.js", "export const valid = true;"),
            ("broken.js", "import { missing } from './good.js';"),
        ],
    );
    assert_eq!(
        call(&mut realm, "run", &Shape::Bool),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
}
