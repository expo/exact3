use super::{bench::reading, *};

const MODULE: &str = "
let state=1, data;
export function allocate(n){data=new Uint8Array(n);data[0]=29;data[n-1]=17}
export function revise(n){data[0]=n}
export function read(){return state+data[0]+data[data.length-1]}
export function turn(n,x){state=(state+n+x)%65521;return state}
";

#[derive(Default)]
struct Door(Option<RequestId>);
impl Host for Door {
    fn post(&mut self, id: RequestId, op: u32, args: Vec<HostArg>) {
        assert_eq!(op, 7);
        assert!(matches!(args.as_slice(), [HostArg::Number(_)]));
        assert!(self.0.replace(id).is_none());
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous operation")
    }
}
fn checked_number<R: JsRealm>(r: &mut R, value: f64) {
    checked(r, "read", &[], &[], &Shape::Number, &Value::Number(value)).unwrap();
}
fn set<R: JsRealm>(r: &mut R, name: &str, value: f64) {
    checked(
        r,
        name,
        &[Value::Number(value)],
        &[Shape::Number],
        &Shape::Unit,
        &Value::Unit,
    )
    .unwrap();
}
struct Entry {
    call: f64,
    reply: f64,
    answer: f64,
}
fn posted<R: JsRealm>(r: &mut R, entry: &Entry) {
    let mut h = Door::default();
    let CallOutcome::Pending(call) = r.start_call(
        "posted",
        &[Value::Number(entry.call)],
        &[Shape::Number],
        &Shape::Number,
        &mut h,
    ) else {
        panic!("expected a posted host input");
    };
    let request = h.0.take().unwrap();
    let out = r.deliver(
        r.generation(),
        request,
        Completion::Ok(HostValue::Number(entry.reply)),
        &mut h,
    );
    assert_eq!(out.settled, [(call, Ok(Value::Number(entry.answer)))]);
    assert!(out.failed.is_none() && out.posted.is_empty() && h.0.is_none());
}
fn trace(n: usize) -> Vec<Entry> {
    let mut total = 1u32;
    (0..n as u32)
        .map(|call| {
            let reply = (call * 19 + 71) % 41;
            total = (total + call + reply) % 65521;
            Entry {
                call: call.into(),
                reply: reply.into(),
                answer: total.into(),
            }
        })
        .collect()
}
fn initialise<R: JsRealm>(r: &mut R, heap: usize, history: &[Entry]) {
    set(r, "allocate", heap as f64);
    for entry in history {
        checked(
            r,
            "turn",
            &[Value::Number(entry.call), Value::Number(entry.reply)],
            &[Shape::Number, Shape::Number],
            &Shape::Number,
            &Value::Number(entry.answer),
        )
        .unwrap();
    }
    checked_number(r, history.last().map_or(1., |e| e.answer) + 46.);
}
fn replay(n: usize) {
    let source =
        format!("{MODULE}\nexport async function posted(n){{return turn(n,await hostCall(7,n))}}");
    let prepared = Quick::bake(&source).unwrap();
    let trace = trace(n);
    let run = |r: &mut Quick| {
        set(r, "allocate", (1 << 20) as f64);
        for entry in &trace {
            posted(r, entry);
        }
        checked_number(r, trace.last().unwrap().answer + 46.);
    };
    let mut recorded = Quick::open(prepared.clone()).unwrap();
    run(&mut recorded);
    reading("replay", || {
        let mut r = Quick::open(prepared).unwrap();
        run(&mut r);
        assert_eq!(r.fuel_spent(), recorded.fuel_spent());
    });
}
fn rust_history(n: usize) {
    let mut r = Rust::open(Rust::bake(MODULE).unwrap()).unwrap();
    let trace = trace(n);
    initialise(&mut r, 1 << 20, &trace);
    let snapshot = r.snapshot().unwrap();
    let image = Rust::encode_snapshot(&snapshot);
    let answer = trace.last().unwrap().answer + 46.;
    let mut restored = None;
    reading("encoded-restore", || {
        restored = Some(r.restore_in_session(&image, limits(), None).unwrap());
    });
    checked_number(restored.as_mut().unwrap(), answer);
    println!("artifact,{}", image.bytes.len());
}
fn quick_image(heap: usize) {
    let prepared = Quick::bake(MODULE).unwrap();
    let mut r = Quick::new_checkpoint_trial(limits(), Default::default()).unwrap();
    r.load(prepared).unwrap();
    let trace = trace(100);
    initialise(&mut r, heap, &trace);
    let answer = trace.last().unwrap().answer + 46.;
    let mut image = None;
    reading("copy", || {
        image = Some(r.local_checkpoint().unwrap());
    });
    let image = image.unwrap();
    set(&mut r, "revise", 8.);
    checked_number(&mut r, answer - 21.);
    reading("copy-restore", || r.restore_local(&image).unwrap());
    checked_number(&mut r, answer);
    println!("artifact,{}", image.bytes());
}
fn rust_image(heap: usize) {
    let mut r = Rust::open(Rust::bake(MODULE).unwrap()).unwrap();
    let trace = trace(100);
    initialise(&mut r, heap, &trace);
    let answer = trace.last().unwrap().answer + 46.;
    let mut snapshot = None;
    reading("snapshot", || {
        snapshot = Some(r.snapshot().unwrap());
    });
    let snapshot = snapshot.unwrap();
    let mut fork = None;
    reading("fork", || {
        fork = Some(Rust::fork(&snapshot).unwrap());
    });
    let mut fork = fork.unwrap();
    checked_number(&mut fork, answer);
    set(&mut fork, "revise", 8.);
    checked_number(&mut fork, answer - 21.);
    checked_number(&mut r, answer);
    let mut image = None;
    reading("encode", || {
        image = Some(Rust::encode_snapshot(&snapshot));
    });
    let image = image.unwrap();
    let mut restored = None;
    reading("encoded-restore", || {
        restored = Some(r.restore_in_session(&image, limits(), None).unwrap());
    });
    checked_number(restored.as_mut().unwrap(), answer);
    println!("artifact,{}", image.bytes.len());
}
pub(super) fn run(operation: &str, size: &str) {
    let size = size.parse().unwrap();
    match operation {
        "replay" => replay(size),
        "rust-history" => rust_history(size),
        "quick-image" => quick_image(size),
        "rust-image" => rust_image(size),
        _ => panic!("unknown state workload {operation}"),
    }
}
