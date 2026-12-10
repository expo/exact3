//! Hostile reply bodies decoded under a counting allocator on a small stack: each
//! settles as the current engine settles it, with peak heap and bytes read under the
//! decoder's own budget, whatever the body carries that the type does not select.
use exact_plan::{Plan, Value};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(live, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Heap the decoder may hold above the body it was handed, for these selections.
const PEAK_BUDGET: usize = 64 << 10;

const PLAN: &str = r#"type Item = {
  name: string,
  note: string?,
}

type Answer = {
  item: Item,
  count: number,
}

source read() -> Answer:
  url "https://data.example.test/items"

component App:
  resource answer = read() as shape Answer
  view:
    text `${answer.count}`
"#;

fn plan() -> Plan {
    let plan = contract::compile(PLAN).unwrap();
    Plan::decode(&plan.encode()).unwrap()
}

fn decode(plan: &Plan, body: &[u8]) -> (Option<Value>, usize) {
    let row = &plan.fetches[0];
    let ty = plan.resources[0].ty;
    PEAK.store(LIVE.load(Relaxed), Relaxed);
    let start = LIVE.load(Relaxed);
    let value = (exact_core_fetch::FETCHES.reply)(plan, row, ty, body, None);
    (value, PEAK.load(Relaxed) - start)
}

/// The same body through the entry for a reply bound to a collection.
fn decode_bound(plan: &Plan, body: &[u8]) -> (Option<Value>, usize) {
    let row = &plan.fetches[0];
    let ty = plan.resources[0].ty;
    PEAK.store(LIVE.load(Relaxed), Relaxed);
    let start = LIVE.load(Relaxed);
    let value = exact_core_fetch::decode_bound(plan, row, ty, body).0;
    (value, PEAK.load(Relaxed) - start)
}

/// Cases whose selected number no `f64` holds: refused converted, handed over bound.
const SPELLED: [&str; 2] = ["huge number", "long integer"];

fn bodies() -> Vec<(&'static str, Vec<u8>, bool)> {
    let valid = |count: &str, rest: &str| {
        format!(r#"{{"item":{{"name":"hostile"}},"count":{count}{rest}}}"#).into_bytes()
    };
    let n = 100_000;
    let mut junk = "0,".repeat(1_000_000);
    junk.pop();
    let mut spaced = vec![b' '; 4 << 20];
    spaced.extend(valid("2", ""));
    let mut bom = b"\xef\xbb\xbf".to_vec();
    bom.extend(valid("1", ""));
    let mut trailing = valid("1", "");
    trailing.extend(b" x");
    let mut objects = String::from(r#"{"item":{"name":"hostile"},"count":1,"junk":["#);
    for i in 0..200_000 {
        objects.push_str(&format!(r#"{{"k{i}":"vvvvvvvvvvvvvvvv"}},"#));
    }
    objects.push_str("0]}");
    let long_string = valid("1", &format!(r#","junk":"{}""#, "x".repeat(2 << 20)));
    vec![
        (
            "deep nesting",
            valid(
                "1",
                &format!(r#","junk":{}{}"#, "[".repeat(n), "]".repeat(n)),
            ),
            false,
        ),
        (
            "million-element ignored array",
            valid("1", &format!(r#","junk":[{junk}]"#)),
            true,
        ),
        ("ignored objects", objects.into_bytes(), true),
        ("ignored long string", long_string, true),
        ("megabytes of whitespace", spaced, true),
        ("huge number", valid("1e400", ""), false),
        ("long integer", valid(&"9".repeat(400), ""), false),
        (
            "long fraction",
            valid(&format!("0.{}", "3".repeat(5000)), ""),
            true,
        ),
        (
            "duplicate keys",
            br#"{"count":1,"item":{"name":"a","name":"b"},"count":2}"#.to_vec(),
            true,
        ),
        (
            "invalid UTF-8",
            b"{\"item\":{\"name\":\"\xff\"},\"count\":1}".to_vec(),
            false,
        ),
        ("byte-order mark", bom, false),
        ("trailing bytes", trailing, false),
    ]
}

#[test]
fn hostile_replies_settle_within_the_decoder_budget_on_a_small_stack() {
    let plan = plan();
    let cases = bodies();
    let report = std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(move || {
            let mut over = Vec::new();
            for (name, body, settles) in &cases {
                let bound = *settles || SPELLED.contains(name);
                for (entry, (value, peak), settles) in [
                    ("decode", decode(&plan, body), *settles),
                    ("decode_bound", decode_bound(&plan, body), bound),
                ] {
                    println!(
                        "{name} ({entry}): {} bytes, {}, peak heap {peak} B",
                        body.len(),
                        if value.is_some() { "settled" } else { "failed" }
                    );
                    if value.is_some() != settles {
                        over.push(format!("{name} ({entry}): settled {}", value.is_some()));
                    }
                    // The long integer is handed over bound digit for digit.
                    let count = match &value {
                        Some(Value::Record(fields)) => fields[1].as_str(),
                        _ => None,
                    };
                    let digits = "9".repeat(400);
                    if (*name, entry) == ("long integer", "decode_bound") && count != Some(&digits)
                    {
                        over.push(format!("{name} ({entry}): count {count:?}"));
                    }
                    if peak > PEAK_BUDGET {
                        over.push(format!(
                            "{name} ({entry}): peak {peak} B over {PEAK_BUDGET} B"
                        ));
                    }
                }
            }
            over
        })
        .unwrap()
        .join()
        .expect("decoding finishes on a small stack");
    assert!(report.is_empty(), "{report:#?}");
}

#[test]
fn duplicate_keys_keep_the_last_member_as_the_current_engine_does() {
    let plan = plan();
    let (value, _) = decode(
        &plan,
        br#"{"count":1,"item":{"name":"a","name":"b"},"count":2}"#,
    );
    let value = value.unwrap();
    let mut text = String::new();
    exact_core_plan_untyped(&value, &mut text);
    assert!(text.contains("\"b\"") && text.contains('2'), "{text}");
}

fn exact_core_plan_untyped(value: &Value, out: &mut String) {
    out.push_str(&format!("{value:?}"));
}
