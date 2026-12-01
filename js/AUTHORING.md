# Running a TypeScript module

A build tool compiles a module with `exact_js_authoring::bundle`. A product loads its bytecode with `exact_js_bridge::Manifest::load`. The example uses `exact_js_authoring::start` to build and run the entry in one process. The entry's filename ends in `.ts` or `.mts`. Imports can resolve to JavaScript or TypeScript. For each application import, the resolver receives the importing filename and the original specifier and returns a canonical module name and its source. The linker takes care of platform modules and the functions declared by the host.

## A storage operation and a timer

The module exports an asynchronous function. It posts two notes in one save, waits for its acknowledgement, waits for a timer, and returns elapsed session time.
```typescript
import { save } from "notes:store";

export async function persist(text: string): Promise<number> {
    const started = Date.now();
    const rows = [{ text, due: null }, { due: "tomorrow", text: "review" }];
    await save(rows);
    await new Promise<void>(done => setTimeout(done, 50));
    return Date.now() - started;
}
```

The host owns its pending requests. An asynchronous entry posts once and returns a promise. A synchronous entry calls `Host::call_sync` in the same turn. The application assigns the operation number. Built-in operation numbers and reply contracts are documented on `exact_js_vm_api::platform::Operation`.
```rust
#![forbid(unsafe_code)]
use exact_js_bridge::Manifest;
use exact_js_syntax::modules::Source;
use exact_js_vm::Realm;
use exact_js_vm_api::{
    platform::{DeclaredHostEntry, Operation},
    *,
};

#[derive(Default)]
struct Storage {
    posts: Vec<(RequestId, u32, Vec<HostArg>)>,
}
impl Host for Storage {
    fn post(&mut self, id: RequestId, op: u32, args: Vec<HostArg>) {
        self.posts.push((id, op, args));
    }
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        Err(format!("unknown synchronous operation {op}"))
    }
}
```

## Declare the shape and start the realm

The seam admits unit, booleans, finite numbers, strings, options, lists and named records. Every record key is required, including an option-valued key. An own key containing `null` or `undefined` represents an absent option. Omitting that key refuses the call and identifies its field path. Records may add their fields in any order. An empty list carries its declared element shape.

`SessionInputs` supplies the starting clock in milliseconds, random seed, locale, time zone and optional zone rules. The default clock starts at zero. The timer unit below installs the functions the module calls. An application with a separate build step can store the bundle's bytes and pass them to `Manifest::load`. A module with top-level await can return an initialization call ID. Deliver its pending requests and inspect the settlement.
```rust
pub fn replay() {
    let rows = Shape::List(Box::new(Shape::Record(vec![
        ("text".into(), Shape::String),
        ("due".into(), Shape::Option(Box::new(Shape::String))),
    ])));
    let entry = DeclaredHostEntry {
        module: "notes:store",
        name: "save",
        operation: 1,
        asynchronous: true,
        parameters: &[("rows", rows.clone())],
    };
    let manifest = Manifest {
        units: BuiltinUnit::Timers as u32,
        entries: &[entry],
        ..Default::default()
    };
    let source = Source {
        name: "notes.ts".into(),
        text: include_str!("notes.ts").into(),
    };
    let mut host = Storage::default();
    let limits = Limits {
        task_fuel: 1,
        ..Limits::default()
    };
    let started = exact_js_authoring::start(
        &manifest,
        &source,
        |_, _| None,
        limits,
        SessionInputs::default(),
        &mut host,
    )
    .unwrap();
    assert!(started.initializing.is_none());
    let mut live = started.realm;
```

## Call the export and receive the save

The call supplies argument shapes and the export's answer shape. The declared host operation delivers a plan value and its shape, including for scalar arguments. A record's plan slots follow declaration order.
```rust
    let result = live.start_call(
        "persist",
        &[Value::str("draft")],
        &[Shape::String],
        &Shape::Number,
        &mut host,
    );
    let CallOutcome::Pending(call) = result else {
        panic!("expected a storage request: {result:?}")
    };
    let (request, op, args) = host.posts.pop().unwrap();
    assert_eq!(op, 1);
    let expected = Value::list(vec![
        Value::record(vec![Value::str("draft"), Value::NONE]),
        Value::record(vec![
            Value::str("review"),
            Value::some(Value::str("tomorrow")),
        ]),
    ]);
    assert_eq!(args, [HostArg::Plan(expected, rows)]);
```

## Restore and replay

Keep the manifest's provider registrations and the original limits with the checkpoint. Record host completions and clock advances in delivery order. Deliver each completion with the receiving realm's current generation and the original request ID. A successful storage acknowledgement carries `HostValue::Undefined`. A failed acknowledgement uses `Completion::Err { code, message }` and rejects the JavaScript promise with the string `code: message`.

The pending save below schedules a timer when acknowledged. A timer post carries its identity and delay in milliseconds. The host advances session time and delivers true when due, or false after cancellation. `set_clock_ms` also returns the input to keep in a replay log.
```rust
    let image = Realm::encode_snapshot(&live.snapshot().unwrap());
    let mut restored = manifest.restore_checkpoint(&image, limits).unwrap();
    let clock = SessionInput::ClockMs(50);
    let mut timers = Vec::new();
    for realm in [&mut live, &mut restored] {
        let saved = realm.deliver(
            realm.generation(),
            request,
            Completion::Ok(HostValue::Undefined),
            &mut host,
        );
        let (timer, op, args) = host.posts.pop().unwrap();
        assert_eq!(saved.posted, [timer]);
        assert_eq!(op, Operation::TimerSchedule as u32);
        assert_eq!(args, [HostArg::Number(1.), HostArg::Number(50.)]);
        timers.push(timer);
        realm.apply_session_input(clock).unwrap();
        let fired = realm.deliver(
            realm.generation(),
            timer,
            Completion::Ok(HostValue::Bool(true)),
            &mut host,
        );
        assert_eq!(fired.settled, [(call, Ok(Value::Number(50.)))]);
    }
    assert_eq!(timers[0], timers[1]);
    assert_eq!(live.fuel_spent(), restored.fuel_spent());
    assert_eq!(live.charged_bytes(), restored.charged_bytes());
    assert_eq!(
        Realm::encode_snapshot(&live.snapshot().unwrap()).digest,
        Realm::encode_snapshot(&restored.snapshot().unwrap()).digest
    );
}

fn main() {
    replay();
}
```

Run the example from the repository root with `cargo run -p exact-js-bridge --example authoring`. For wasm32, build with `RUSTFLAGS='-C link-arg=-zstack-size=67108864' cargo build --release -p exact-js-bridge --example authoring --target wasm32-unknown-unknown`. Run the same assertions with `node -e 'const fs = require("node:fs"); const module = new WebAssembly.Module(fs.readFileSync(process.argv[1])); process.exit(new WebAssembly.Instance(module).exports.main(0, 0))' target/wasm32-unknown-unknown/release/examples/authoring.wasm`. The ordinary executable entry works with unsafe code forbidden.

## Grants, providers and failures

Grant each required `BuiltinUnit` in `Manifest.units` and register its implementation in `Manifest.providers`. The build reports missing registrations before running the module.

| Unit | Cargo package | Field and provider |
| --- | --- | --- |
| `Intl` | `exact-js-intl` | `intl`, e.g. `&exact_js_intl::EN_AND_GB` for English and British English |
| `RegExp` | `exact-js-regexp` | `regexp`, `&exact_js_regexp::RegExp` |
| `RegExpProperties` | `exact-js-regexp` | `regexp`, `&exact_js_regexp::REGEXP_WITH_PROPERTIES` with its Unicode property data |
| `TypedArrays` | `exact-js-typed-arrays` | `typed`, `&exact_js_typed_arrays::TypedArrays` |
| `BigInt` | `exact-js-bigint` | `bigint`, `&exact_js_bigint::BigInts` |
| `Normalize` | `exact-js-normalize` | `normalizer`, `&exact_js_normalize::Unicode18` |
| `StructuredClone` | `exact-js-structured-clone` | `cloner`, `&exact_js_structured_clone::StructuredClone` |

Use `Some(provider)` in the indicated field. The `Fetch` unit posts a fetch identity, method, URL, header pairs and the request body (null, text, bytes, or `true` for a body that follows by `FetchWrite`) to the host, which completes it with the head of the response: status, status text and header pairs. The program then reads the body from the host by `FetchRead` and abandons the transfer by `FetchCancel`; `js/vm-api/src/platform.rs` states each operation. Timers, intervals, base64, elapsed performance time and seeded random bytes also have platform units, as do events with abort signals (`Abort`), requests (`Request`) and streams (`Streams`). A grant covers the units its module imports. To read a body as a stream or as a byte view, grant `Streams` and `TypedArrays` with its provider. `FormData`, `Blob`, `File`, `WritableStream`, `TransformStream`, `XMLHttpRequest` and `EventSource` are refused at build with what to use in their place.

Starting an export and delivering a host completion each spend call fuel, which defaults to 16,000,000 per turn. Only `step_task` spends task fuel, which defaults to 1,000,000. The example gives a task step one fuel and completes both deliveries. The largest module initialization in the SDK replay costs 7,729,199. For a failed turn, `realm.failure_message(&failure)` reports the spent fuel, its limit and the field to raise. Restore with budgets that admit the recorded limits.

To inspect a thrown value, enable `realm.with_throw_sites()` before the call. A retained handle can read `realm.thrown_stack(handle)` for error objects and `realm.throw_site(handle)` for an instruction position. Builds that retain `compile_graph_with_provenance`'s source map can resolve that position with `Provenance::position`. Release the handle with `realm.release_thrown(handle)` before snapshotting, or let the next call, accepted delivery or task step expire it.

## Generate bindings from the contract

The example's [shape declaration](bridge/examples/bindings/notes.json) names record fields, export signatures and host operations. Scalar types are `number`, `bool`, `string` and `unit`. Append `?` for an option or `[]` for a list. The declaration rejects optional unit, nested options and a host entry named like a record. For example, `string?[]` is a list of nullable strings. Every declared field must appear in the JavaScript record. Each host entry has a module, operation number, parameters, answer and call kind.

From the repository root, run `python3 js/bridge/generate.py js/bridge/examples/bindings/notes.json --entry ./notes --typescript js/bridge/examples/notes.d.ts --rust js/bridge/examples/bindings/notes.rs`. The entry path is relative to the declaration file. Include the declarations and the entry in the same TypeScript project with strict checking and declaration checking enabled. Run the example’s ordinary project check with `tsc -p js/bridge/examples`. The generated declarations check that the entry exports its promised functions and type every host import.

Include the generated Rust as a module in the host. `entries()` returns definitions whose `entry()` values go into the manifest. The generated `exports::persist` takes a Rust string and yields a typed call with a numeric answer. `store::save::decode` gives the host a vector of typed notes and `store::save::reply(())` returns its checked acknowledgement. An export argument or host reply containing a non-finite number fails during binding conversion. A pending call's `take` retrieves its own answer from a delivery. The [binding test](bridge/tests/bindings.rs) drives this exchange end to end.
