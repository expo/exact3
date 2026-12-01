#![forbid(unsafe_code)]
//! The limits of the fetch family (LLP 1189 E7): every loop over what a
//! host sends is charged, so fuel ends it; and a body that does not fit the
//! heap is refused by the heap's own limit, at the turn that would hold it.
use exact_js_bridge::Manifest;
use exact_js_syntax::modules::Source;
use exact_js_vm_api::{platform::Operation, *};
use std::collections::VecDeque;

const AMPLE: Limits = Limits {
    heap_bytes: 256 << 20,
    call_fuel: 4_000_000_000,
    task_fuel: 4_000_000_000,
    snapshot_holder_bytes: 64 << 20,
};

/// A host that answers at once: a head with `headers` pairs, then a body
/// of `chunks` one-byte chunks, or of `whole` bytes for a read of all of it.
#[derive(Default)]
struct Feed {
    headers: usize,
    chunks: u64,
    whole: usize,
    read: u64,
    ready: VecDeque<(RequestId, Completion)>,
}

impl Host for Feed {
    fn post(&mut self, request: RequestId, op: u32, args: Vec<HostArg>) {
        let answer = if op == Operation::Fetch as u32 {
            let pairs = (0..self.headers)
                .map(|i| Value::list(vec![Value::str(&format!("h{i}")), Value::str("v")]));
            HostValue::Plan(
                Value::record(vec![
                    Value::Number(200.0),
                    Value::str("OK"),
                    Value::list(pairs.collect()),
                ]),
                Shape::Record(vec![
                    ("status".into(), Shape::Number),
                    ("statusText".into(), Shape::String),
                    (
                        "headers".into(),
                        Shape::List(Box::new(Shape::List(Box::new(Shape::String)))),
                    ),
                ]),
            )
        } else if op == Operation::FetchRead as u32 {
            match args.get(1) {
                Some(HostValue::Number(mode)) if *mode == 0.0 => {
                    self.read += 1;
                    if self.read > self.chunks {
                        HostValue::Null
                    } else {
                        HostValue::Bytes(vec![self.read as u8].into())
                    }
                }
                Some(HostValue::Number(mode)) if *mode == 1.0 => {
                    HostValue::String("x".repeat(self.whole))
                }
                _ => HostValue::Bytes(vec![7; self.whole].into()),
            }
        } else {
            panic!("unexpected operation {op}")
        };
        self.ready.push_back((request, Completion::Ok(answer)));
    }

    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        Err(format!("unexpected synchronous operation {op}"))
    }
}

struct Run {
    result: Result<String, Failure>,
    /// The fuel the modules' own evaluation spent before the call.
    start: u64,
    /// The fuel of the dearest turn, and of the whole run.
    turn: u64,
    fuel: u64,
    turns: u64,
}

fn run(body: &str, limits: Limits, mut host: Feed) -> Run {
    let mut manifest = Manifest {
        units: platform::AUTHOR_UNITS
            | BuiltinUnit::RegExp as u32
            | BuiltinUnit::TypedArrays as u32,
        ..Default::default()
    };
    manifest.providers.regexp = Some(&exact_js_regexp::RegExp);
    manifest.providers.typed = Some(&exact_js_typed_arrays::TypedArrays);
    let source = Source {
        name: "limits.ts".into(),
        text: format!("export async function run() {{\n{body}\n}}\n"),
    };
    let started = exact_js_authoring::start(
        &manifest,
        &source,
        |_, _| None,
        limits,
        SessionInputs::default(),
        &mut host,
    )
    .unwrap_or_else(|errors| panic!("{errors:?}"));
    let mut realm = started.realm;
    let mut run = Run {
        result: Ok(String::new()),
        start: realm.fuel_spent(),
        turn: 0,
        fuel: 0,
        turns: 0,
    };
    let call = match realm.start_call("run", &[], &[], &Shape::String, &mut host) {
        CallOutcome::Pending(id) => id,
        CallOutcome::Settled(result) => {
            run.result = result.map(|value| value.text().to_owned());
            run.fuel = realm.fuel_spent();
            run.turn = run.fuel;
            return run;
        }
    };
    let mut before = realm.fuel_spent();
    let mut settled = None;
    while let Some((request, completion)) = host.ready.pop_front() {
        let turn = realm.deliver(realm.generation(), request, completion, &mut host);
        let after = realm.fuel_spent();
        run.turn = run.turn.max(after - before);
        before = after;
        run.turns += 1;
        if let Some(failure) = turn.failed {
            settled = Some(Err(failure));
            break;
        }
        for (id, result) in turn.settled {
            if id == call {
                settled = Some(result.map(|value| value.text().to_owned()));
            }
        }
    }
    run.result = settled.expect("the call settles before the host runs dry");
    run.fuel = realm.fuel_spent();
    run
}

const STREAMED: &str = "const response = await fetch('https://fixture.invalid/big');
let bytes = 0, chunks = 0;
for await (const chunk of response.body) { bytes += chunk.byteLength; chunks += 1; }
return bytes + ' bytes in ' + chunks + ' chunks';";

#[test]
fn a_stream_of_a_million_chunks_is_read_a_turn_a_chunk_each_within_its_fuel() {
    // A development build reads a fiftieth of the stream; a chunk's charge
    // is the same.
    let chunks: u64 = if cfg!(debug_assertions) {
        20_000
    } else {
        1_000_000
    };
    let feed = || Feed {
        chunks,
        ..Default::default()
    };
    let whole = run(STREAMED, AMPLE, feed());
    assert_eq!(
        whole.result,
        Ok(format!("{chunks} bytes in {chunks} chunks"))
    );
    assert!(whole.turns > chunks);
    // No turn costs more for the stream being long: the dearest of them is
    // the price of a chunk, not of the stream.
    let short = run(
        STREAMED,
        AMPLE,
        Feed {
            chunks: 100,
            ..Default::default()
        },
    );
    assert_eq!(whole.turn, short.turn);
    assert!(whole.fuel > chunks * 100, "{}", whole.fuel);
}

#[test]
fn a_program_stream_of_a_million_chunks_in_one_call_ends_at_the_call_fuel() {
    let body = "let made = 0;
const stream = new ReadableStream({ pull(controller) { made += 1; controller.enqueue(made); } });
const reader = stream.getReader();
let sum = 0;
for (let i = 0; i < 1000000; ++i) sum += (await reader.read()).value;
return String(sum);";
    let limits = Limits {
        call_fuel: 2_000_000,
        ..AMPLE
    };
    let refused = run(body, limits, Feed::default());
    assert_eq!(refused.result, Err(Failure::Limit(LimitKind::Fuel)));
    assert!(
        refused.fuel - refused.start <= 2_000_000,
        "{}",
        refused.fuel
    );
    if !cfg!(debug_assertions) {
        let whole = run(body, AMPLE, Feed::default());
        assert_eq!(whole.result, Ok("500000500000".into()));
    }
}

#[test]
fn a_header_list_of_a_hundred_thousand_entries_is_charged_an_entry_at_a_time() {
    // A development build walks a fiftieth of the list.
    let entries: usize = if cfg!(debug_assertions) {
        2_000
    } else {
        100_000
    };
    let body = format!(
        "const response = await fetch('https://fixture.invalid/wide');
let count = 0;
for (const pair of response.headers) count += 1;
return count + ' ' + response.headers.get('h{}');",
        entries - 1
    );
    let feed = |headers| Feed {
        headers,
        ..Default::default()
    };
    let whole = run(&body, AMPLE, feed(entries));
    assert_eq!(whole.result, Ok(format!("{entries} v")));
    let tenth = run(&body, AMPLE, feed(entries / 10));
    assert!(whole.fuel > 5 * tenth.fuel, "{} {}", whole.fuel, tenth.fuel);
    assert!(whole.fuel > entries as u64 * 20, "{}", whole.fuel);
    // The turn that receives the head is the one that walks it: a budget
    // that a tenth of the list fits ends the whole list there, by fuel.
    let tight = Limits {
        call_fuel: tenth.fuel,
        ..AMPLE
    };
    let refused = run(&body, tight, feed(entries));
    assert_eq!(refused.result, Err(Failure::Limit(LimitKind::Fuel)));
    assert_eq!(refused.turns, 1);
}

#[test]
fn any_over_ten_thousand_signals_is_charged_a_signal_at_a_time() {
    let body = |count: u32| {
        format!(
            "const controllers = [];
for (let i = 0; i < {count}; ++i) controllers.push(new AbortController());
const any = AbortSignal.any(controllers.map(controller => controller.signal));
let fired = 0;
any.addEventListener('abort', () => {{ fired += 1; }});
controllers[{count} - 1].abort('last');
return [any.aborted, any.reason, fired].join(' ');"
        )
    };
    let whole = run(&body(10_000), AMPLE, Feed::default());
    assert_eq!(whole.result, Ok("true last 1".into()));
    let tenth = run(&body(1_000), AMPLE, Feed::default());
    assert!(whole.fuel > 5 * tenth.fuel, "{} {}", whole.fuel, tenth.fuel);
    let tight = Limits {
        call_fuel: tenth.fuel,
        ..AMPLE
    };
    let refused = run(&body(10_000), tight, Feed::default());
    assert_eq!(refused.result, Err(Failure::Limit(LimitKind::Fuel)));
}

#[test]
fn a_body_larger_than_the_heap_is_refused_by_the_heap_limit_at_the_turn_that_reads_it() {
    let small = Limits {
        heap_bytes: 4 << 20,
        ..AMPLE
    };
    let feed = |whole| Feed {
        whole,
        ..Default::default()
    };
    let text = "const response = await fetch('https://fixture.invalid/big');
return String((await response.text()).length);";
    // The head arrives (turn 1); the body is refused as it arrives (turn 2).
    assert_eq!(run(text, small, feed(1 << 20)).result, Ok("1048576".into()));
    let refused = run(text, small, feed(8 << 20));
    assert_eq!(refused.result, Err(Failure::Limit(LimitKind::Heap)));
    assert_eq!(refused.turns, 2);
    // Bytes are the host's own buffer, lent: they are refused the same.
    let bytes = "const response = await fetch('https://fixture.invalid/big');
return String((await response.arrayBuffer()).byteLength);";
    assert_eq!(
        run(bytes, small, feed(1 << 20)).result,
        Ok("1048576".into())
    );
    let refused = run(bytes, small, feed(8 << 20));
    assert_eq!(refused.result, Err(Failure::Limit(LimitKind::Heap)));
    assert_eq!(refused.turns, 2);
}
