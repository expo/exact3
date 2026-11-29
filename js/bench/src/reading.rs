use super::*;
use exact_js_bridge::Bridge;
use std::{fs, hint::black_box, time::Duration};

/// The J2 callee's resident rows and checked answer, the same text for every
/// engine: preparation and the answer check are outside the clock.
const J2_BENCH: &str = "
let benchResult;
let benchSaved;
function benchPrep(text){benchSaved=JSON.parse(text)}
function benchRun(){benchResult=transform(benchSaved)}
function benchAnswer(){return benchResult}
function benchCheck(text) {
  const expected=JSON.parse(text);
  if (benchResult.length !== expected.length) return false;
  for (let i=0;i<expected.length;i++) {
    const a=benchResult[i], b=expected[i];
    if (Object.keys(a).length !== 6) return false;
    for (const k of ['id','platform','minute','line','station','notice'])
      if (a[k] !== b[k]) return false;
  }
  return true;
}
";
const J2_NAMES: [&str; 8] = [
    "incoming",
    "outgoing",
    "transform",
    "wire",
    "benchPrep",
    "benchRun",
    "benchAnswer",
    "benchCheck",
];

fn loadavg() -> String {
    fs::read_to_string("/proc/loadavg").unwrap()
}

fn row(kind: &str, elapsed: Duration, load: &str, charge: usize) {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let rss = status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .unwrap();
    println!(
        "{kind},{:.9},{},{},{charge}",
        elapsed.as_secs_f64() * 1000.,
        load.split_whitespace().next().unwrap(),
        rss.split_whitespace().next().unwrap()
    );
}

fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_else(|err| panic!("{path}: {err}"))
}

fn write(name: &str, text: impl AsRef<[u8]>) {
    fs::write(format!("input/{name}"), text).unwrap();
}

fn launch_answer(strings: usize) -> f64 {
    (125 * strings + strings.saturating_sub(1000)) as f64
}

fn text(v: &Value, shape: &Shape) -> String {
    exact_js_value::to_json(v, shape).unwrap().to_string()
}

/// Writes each generated workload's body and the names its wrappers expose;
/// the preparation step makes every engine's form from these bytes.
fn generate() {
    fs::create_dir_all("input").unwrap();
    let body = |job: &str, src: String, names: &[&str]| {
        write(&format!("{job}.js"), src);
        write(&format!("{job}.names"), names.join(" "));
    };
    for n in [1, 2, 4] {
        body(&format!("j1-{n}"), ray_body(n), &["main"]);
    }
    for size in [1, 4] {
        body(&format!("j3-{size}"), JSON_BODY.into(), &["main"]);
        write(&format!("j3-{size}.json"), j3_input(size));
    }
    body("j7", CHECKSUM_BODY.into(), &["main"]);
    for n in [512, 4096] {
        body(
            &format!("j2-{n}"),
            format!("{}{J2_BENCH}", seam::BODY),
            &J2_NAMES,
        );
        let (shape, input, expected) = seam::data(n);
        let input = text(&input, &shape);
        if n == 4096 {
            assert_eq!(input.len(), 1 << 20);
        }
        write(&format!("j2-{n}.json"), input);
        write(&format!("j2-{n}-answer.json"), text(&expected, &shape));
    }
    for n in [512, 1400] {
        let job = format!("j8-{n}");
        let src = launch_body(n);
        let (a, p) = program(&module(&src, &["main"]));
        let bytes = a.encode();
        assert!((60_000..220_000).contains(&bytes.len()), "{}", bytes.len());
        body(&job, src, &["main"]);
        write(&format!("{job}.bc"), bytes);
        let snap = Realm::build_launch_snapshot(p, limits()).unwrap();
        write(&format!("{job}.snapshot"), snap.bytes);
        write(&format!("{job}.digest"), snap.digest);
    }
    let mut listed = String::new();
    for (name, prelude, step, answer) in super::micro::MICRO {
        let job = format!("m-{name}");
        body(&job, super::micro::body(prelude, step), &["main"]);
        write(&format!("{job}.answer"), answer.to_string());
        listed.push_str(name);
        listed.push('\n');
    }
    write("micro.list", listed);
    launch_refusal();
}

/// Compiles a module form in its own process, so a reading can start from
/// bytecode with no compiler memory in the measured process.
fn compile_job(job: &str) {
    let m = exact_js_syntax::parse(
        &read(&format!("input/{job}.mjs")),
        Mode::Module,
        &Default::default(),
    )
    .unwrap();
    let a = exact_js_compile::compile_artifact(&m).unwrap();
    let mut bytes = a.required_units.to_le_bytes().to_vec();
    bytes.extend(a.encode());
    write(&format!("{job}.exbc"), bytes);
}

fn package_realm(units: u32) -> Realm {
    use exact_js_bigint::{BigIntTypedArrays, BigInts};
    let has = |u: BuiltinUnit| units & u as u32 != 0;
    let inputs = SessionInputs::default();
    let mut r = match (has(BuiltinUnit::TypedArrays), has(BuiltinUnit::BigInt)) {
        (true, true) => Realm::with_builtins(limits(), inputs, &BigIntTypedArrays),
        (true, false) => Realm::with_builtins(limits(), inputs, &TypedArrays),
        (false, _) => Realm::new(limits(), inputs),
    };
    if has(BuiltinUnit::BigInt) {
        r = r.with_bigint_provider(&BigInts);
    }
    if has(BuiltinUnit::Normalize) {
        r = r.with_normalizer(&exact_js_normalize::Unicode18);
    }
    if has(BuiltinUnit::Intl) {
        r = r.with_intl(&exact_js_intl::EN);
    }
    if has(BuiltinUnit::RegExp) {
        r = r.with_regexp(if has(BuiltinUnit::RegExpProperties) {
            &exact_js_regexp::REGEXP_WITH_PROPERTIES
        } else {
            &exact_js_regexp::RegExp
        });
    }
    r
}

/// A realm with the job's module loaded from source (compiled in this
/// process) or from bytecode compiled by another, and its module evaluated:
/// every engine evaluates the module before its clock starts.
fn ready(job: &str, from_bytecode: bool) -> Realm {
    let (units, encoded) = if from_bytecode {
        let bytes = fs::read(format!("input/{job}.exbc")).unwrap();
        let (units, encoded) = bytes.split_at(4);
        (
            u32::from_le_bytes(units.try_into().unwrap()),
            encoded.to_vec(),
        )
    } else {
        let m = exact_js_syntax::parse(
            &read(&format!("input/{job}.mjs")),
            Mode::Module,
            &Default::default(),
        )
        .unwrap();
        let a = exact_js_compile::compile_artifact(&m).unwrap();
        (a.required_units, a.encode())
    };
    let p = exact_js_vm::verify_with_units(&encoded, units).unwrap();
    let mut r = package_realm(units);
    if std::env::var_os("EXACT_JS_NO_AOT").is_none() {
        r = r.with_compiled(super::aot_baked::MODULES);
    }
    if matches!(job, "j4" | "j5" | "j6" | "package") {
        r = r.with_throw_sites();
    }
    r.load(p).unwrap();
    assert_eq!(
        call(&mut r, "__init__", &[], &[], &Shape::Unit),
        Value::Unit
    );
    r
}

/// Warm-up calls, then one timed call whose answer `call` checks; the clock
/// stops at the checked answer and `check` runs after it.
fn measure(
    r: &mut Realm,
    kind: &str,
    warmups: usize,
    mut call: impl FnMut(&mut Realm),
    check: impl FnOnce(&mut Realm),
) {
    for _ in 0..warmups {
        call(r);
    }
    let load = loadavg();
    let start = Instant::now();
    call(r);
    let elapsed = start.elapsed();
    check(r);
    row(kind, elapsed, &load, r.charged_bytes());
}

/// The same for a leg that runs on the host alone.
fn measure_host(kind: &str, warmups: usize, mut call: impl FnMut()) {
    for _ in 0..warmups {
        call();
    }
    let load = loadavg();
    let start = Instant::now();
    call();
    let elapsed = start.elapsed();
    row(kind, elapsed, &load, 0);
}

fn j2(job: &str, n: usize, leg: &str, warmups: usize, kind: &str) {
    let (shape, input, expected) = seam::data(n);
    let input_text = read(&format!("input/{job}.json"));
    let (sh, ins) = (std::slice::from_ref(&shape), std::slice::from_ref(&input));
    let decode =
        |s: &str| exact_js_value::from_json(&serde_json::from_str(s).unwrap(), &shape).unwrap();
    let typed = |r: &mut Realm| Bridge::register_shape(r, &shape).unwrap();
    match leg {
        "callee" => {
            let mut r = ready(job, false);
            let prep = [Value::str(&input_text)];
            assert_eq!(
                call(&mut r, "benchPrep", &prep, &[Shape::String], &Shape::Unit),
                Value::Unit
            );
            measure(
                &mut r,
                kind,
                warmups,
                |r| assert_eq!(call(r, "benchRun", &[], &[], &Shape::Unit), Value::Unit),
                |r| assert_eq!(call(r, "benchAnswer", &[], &[], &shape), expected),
            );
        }
        "in" => {
            let mut r = ready(job, false);
            typed(&mut r);
            measure(
                &mut r,
                "in",
                warmups,
                |r| assert_eq!(call(r, "incoming", ins, sh, &Shape::Unit), Value::Unit),
                |r| assert_eq!(call(r, "outgoing", &[], &[], &shape), input),
            );
        }
        "out" => {
            let mut r = ready(job, false);
            typed(&mut r);
            assert_eq!(call(&mut r, "incoming", ins, sh, &Shape::Unit), Value::Unit);
            measure(
                &mut r,
                "out",
                warmups,
                |r| assert_eq!(call(r, "outgoing", &[], &[], &shape), input),
                |_| {},
            );
        }
        "json_in" => measure_host("json_in", warmups, || {
            assert_eq!(text(&input, &shape), input_text)
        }),
        "json_out" => measure_host("json_out", warmups, || {
            assert_eq!(decode(&input_text), input)
        }),
        "bridge" => {
            let mut r = ready(job, false);
            typed(&mut r);
            measure(
                &mut r,
                "bridge_total",
                warmups,
                |r| assert_eq!(call(r, "transform", ins, sh, &shape), expected),
                |_| {},
            );
        }
        "json" => {
            let mut r = ready(job, false);
            measure(
                &mut r,
                "json_total",
                warmups,
                |r| {
                    let wire = [Value::str(&text(&input, &shape))];
                    let res = call(r, "wire", &wire, &[Shape::String], &Shape::String);
                    assert_eq!(decode(res.text()), expected)
                },
                |_| {},
            );
        }
        _ => panic!("unknown J2 leg {leg}"),
    }
}

fn launch(job: &str, n: usize, snapshot: bool) {
    let bytes = fs::read(format!("input/{job}.bc")).unwrap();
    let snap = fs::read(format!("input/{job}.snapshot")).unwrap();
    let digest = fs::read(format!("input/{job}.digest"))
        .unwrap()
        .try_into()
        .unwrap();
    let encoded = EncodedSnapshot {
        bytes: snap,
        digest,
    };
    let average = loadavg();
    let start = Instant::now();
    let mut r = if snapshot {
        Realm::from_launch_snapshot(&encoded, limits(), Default::default()).unwrap()
    } else {
        load(&Realm::verify_bytecode(&bytes).unwrap(), false)
    };
    assert_eq!(
        call(&mut r, "main", &[], &[], &Shape::Number),
        Value::Number(launch_answer(n))
    );
    let elapsed = start.elapsed();
    row(
        if snapshot { "snapshot" } else { "eval" },
        elapsed,
        &average,
        r.charged_bytes(),
    );
}

/// The call a throughput job times, with its checked answer.
fn job_call(job: &str) -> (Vec<Value>, Vec<Shape>, Shape, Value) {
    if job.starts_with("j3-") {
        let text = Value::str(&read(&format!("input/{job}.json")));
        (vec![text.clone()], vec![Shape::String], Shape::String, text)
    } else if job == "j6" {
        let answer = Value::str(&read("input/j6.answer"));
        (vec![], vec![], Shape::String, answer)
    } else {
        let expected = match job {
            _ if job.starts_with("m-") => super::micro::answer(job).unwrap() as f64,
            "j7" => 3. * 16777216. + 4.,
            "j4" => 49_995_000.,
            "j5" => 10_000.,
            "package" => 2.,
            _ => 8192. * (19 + job[3..].parse::<usize>().unwrap()) as f64,
        };
        (vec![], vec![], Shape::Number, Value::Number(expected))
    }
}

fn timed(job: &str, warmups: usize, repetitions: usize, from_bytecode: bool) {
    let mut r = ready(job, from_bytecode);
    let (args, shapes, answer, expected) = job_call(job);
    let run = |r: &mut Realm| {
        for _ in 0..repetitions {
            assert_eq!(call(r, "main", &args, &shapes, &answer), expected);
        }
    };
    let kind = if warmups == 0 { "cold" } else { "warm" };
    measure(&mut r, kind, warmups, run, |_| {});
}

/// One warm call's work, from the VM's development counts, and the realm's
/// holdings at its largest charge.
#[cfg(debug_assertions)]
fn counts(job: &str, warmups: usize) {
    let mut r = ready(job, false);
    let (args, shapes, answer, expected) = job_call(job);
    for _ in 0..warmups {
        assert_eq!(call(&mut r, "main", &args, &shapes, &answer), expected);
    }
    r.reset_counts();
    let ic = r.ic_stats();
    assert_eq!(call(&mut r, "main", &args, &shapes, &answer), expected);
    let c = r.counts();
    let ic_after = r.ic_stats();
    let interp_total: u64 = c.ops.iter().map(|n| n.get()).sum();
    let aot_total: u64 = c.aot_instructions.get();
    let total: u64 = interp_total + aot_total;
    println!("count,instructions,{total}");
    println!("count,interp instructions,{interp_total}");
    println!("count,aot instructions,{aot_total}");
    for (byte, n) in c.ops.iter().enumerate().filter(|(_, n)| n.get() > 0) {
        let name =
            bytecode::Op::decode(byte as u8).map_or(format!("op{byte}"), |o| format!("{o:?}"));
        println!("op,{name},{}", n.get());
    }
    for (byte, n) in c.general.iter().enumerate().filter(|(_, n)| n.get() > 0) {
        let name =
            bytecode::Op::decode(byte as u8).map_or(format!("op{byte}"), |o| format!("{o:?}"));
        println!("general,{name},{}", n.get());
    }
    for (name, n) in exact_js_vm::CALLS.iter().zip(&c.calls) {
        println!("call,{name},{}", n.get());
    }
    for kind in 0..64u8 {
        let (n, bytes) = (
            c.allocations[kind as usize].get(),
            c.allocated_bytes[kind as usize].get(),
        );
        if n > 0 {
            println!("allocation,{kind},{n},{bytes}");
        }
    }
    for (name, n) in [
        ("reductions", c.reductions.get()),
        ("frames", c.frames.get()),
        ("inline reads", c.inline_reads.get()),
        (
            "cache hits",
            ic_after.monomorphic_hits + ic_after.polymorphic_hits + ic_after.megamorphic_hits
                - ic.monomorphic_hits
                - ic.polymorphic_hits
                - ic.megamorphic_hits,
        ),
        ("cache misses", ic_after.misses - ic.misses),
        (
            "shape walks",
            ic_after.shape_tree_walks - ic.shape_tree_walks,
        ),
        (
            "dictionary scans",
            ic_after.dictionary_lookups - ic.dictionary_lookups,
        ),
        ("prototype steps", c.prototype_steps.get()),
        ("attribute probes", c.attribute_probes.get()),
        ("feedback probes", c.feedback_probes.get()),
        ("string index searches", c.string_probes.get()),
        ("fuel checks", c.fuel_checks.get()),
        ("suspended words out", c.suspended_words[0].get()),
        ("suspended words in", c.suspended_words[1].get()),
        ("collections", c.collections.get()),
        ("handle lookups", c.handle_lookups.get()),
        ("page lookups", c.page_lookups.get()),
        ("collector slots", c.collector_slots.get()),
        ("cache entries cleared", c.cache_entries_cleared.get()),
        ("feedback entries", c.feedback_entries.get()),
    ] {
        println!("count,{name},{n}");
    }
    let peak = r.peak_breakdown();
    println!(
        "peak,charge {},handles {} vacant {},pages {},large bytes {},closure source bytes {},suspended words {},threshold {},collections {}",
        peak.charge, peak.handles.0, peak.handles.1, peak.pages, peak.large_bytes,
        peak.closure_source_bytes, peak.suspended_words, peak.threshold, peak.collections
    );
    for (kind, n, bytes) in peak.live {
        println!("live,{kind},{n},{bytes}");
    }
}

#[cfg(debug_assertions)]
fn profile(job: &str, warmups: usize) {
    let mut r = ready(job, false);
    let (args, shapes, answer, expected) = job_call(job);
    for _ in 0..warmups {
        assert_eq!(call(&mut r, "main", &args, &shapes, &answer), expected);
    }
    r.reset_counts();
    assert_eq!(call(&mut r, "main", &args, &shapes, &answer), expected);
    let c = r.counts();
    let total_ops: u64 = c.ops.iter().map(|n| n.get()).sum();
    let mut funcs: Vec<_> = c.func_ops.borrow().iter().map(|(&f, &(ops, calls))| (ops, calls, f)).collect();
    funcs.sort_by(|a, b| b.0.cmp(&a.0));
    println!("total_ops,{total_ops},executed_funcs,{}", funcs.len());
    let mut cum = 0u64;
    for (rank, (ops, calls, f)) in funcs.iter().enumerate() {
        cum += ops;
        println!(
            "func,{rank},{f},{ops},{calls},{:.2}%,{:.2}%",
            *ops as f64 * 100.0 / total_ops as f64,
            cum as f64 * 100.0 / total_ops as f64
        );
    }
    let mut bcalls: Vec<_> = c.builtin_calls.borrow().iter().map(|(&id, &n)| (n, id)).collect();
    bcalls.sort_by(|a, b| b.0.cmp(&a.0));
    for (n, id) in bcalls.iter().take(25) {
        let (g, op) = exact_js_builtins_core::method(*id).unwrap_or(("?", "?"));
        println!("builtin,{g},{op:?},{n}");
    }
    let edges = c.call_edges.borrow();
    let mut mono_calls = 0u64;
    let mut poly_calls = 0u64;
    let mut mono_sites = 0usize;
    let mut poly_sites = 0usize;
    for targets in edges.values() {
        let sum: u64 = targets.values().sum();
        if targets.len() == 1 {
            mono_sites += 1;
            mono_calls += sum;
        } else {
            poly_sites += 1;
            poly_calls += sum;
        }
    }
    println!("call_sites,mono_sites={mono_sites},mono_calls={mono_calls},poly_sites={poly_sites},poly_calls={poly_calls}");
}

#[cfg(not(debug_assertions))]
fn profile(_: &str, _: usize) {
    panic!("profile needs debug assertions")
}

#[cfg(not(debug_assertions))]
fn counts(_: &str, _: usize) {
    panic!("counts are kept in development builds; build with debug assertions")
}

pub(super) fn run(job: &str) {
    let mut args = std::env::args().skip(2);
    match job {
        "generate" => return generate(),
        "micro-list" => {
            for &(name, _, _, _) in super::micro::MICRO {
                println!("{name}");
            }
            return;
        }
        "compile" => return compile_job(&args.next().unwrap()),
        "counts" => return counts(&args.next().unwrap(), 10),
        "profile" => return profile(&args.next().unwrap(), 10),
        _ => {}
    }
    let warmups = args.next().map(|s| s.parse().unwrap()).unwrap_or(0);
    let mode = args.next();
    let kind = if warmups == 0 { "cold" } else { "warm" };
    match job {
        "empty" => {
            let load = loadavg();
            row("process", Duration::ZERO, &load, 0);
            let r = black_box(Realm::new(limits(), Default::default()));
            row("realm", Duration::ZERO, &load, r.charged_bytes());
        }
        _ if job.starts_with("j2-") => j2(
            job,
            job[3..].parse().unwrap(),
            mode.as_deref().unwrap_or("callee"),
            warmups,
            kind,
        ),
        _ if job.starts_with("j8-") => launch(
            job,
            job[3..].parse().unwrap(),
            mode.as_deref() == Some("snapshot"),
        ),
        _ => {
            let repetitions = mode.map_or(1, |s| s.parse().unwrap());
            let from_bytecode = args.next().as_deref() == Some("bytecode");
            timed(job, warmups, repetitions, from_bytecode)
        }
    }
}
