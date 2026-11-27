use super::*;
use exact_js_bridge::Bridge;
use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;

fn load<R: Candidate>(work: &Work) -> R {
    R::open(R::bake(&work.src).unwrap()).unwrap()
}

fn call<R: JsRealm>(
    r: &mut R,
    name: &str,
    args: &[Value],
    shapes: &[Shape],
    answer: &Shape,
) -> Value {
    match Bridge::call(r, name, args, shapes, answer, &mut NoHost) {
        CallOutcome::Settled(Ok(value)) => value,
        other => panic!("{name}: {other:?}"),
    }
}

pub(super) fn reading(label: &str, run: impl FnOnce()) {
    let load = fs::read_to_string("/proc/loadavg").unwrap();
    let load = load.split_whitespace().next().unwrap();
    let t = Instant::now();
    run();
    let elapsed = t.elapsed().as_secs_f64() * 1000.;
    println!("{label},{elapsed:.9},{load},{}", rss("VmHWM:"));
}

fn warm(run: &mut impl FnMut(), label: &str) {
    for _ in 0..10 {
        run();
    }
    reading(label, run);
}

fn throughput<R: Candidate>(job: &str) {
    let work = Work::new(job, Path::new("."));
    let mut realm = load::<R>(&work);
    warm(&mut || work.run(&mut realm).unwrap(), job);
}

const J2_CALLEE: &str = "
let benchResult;
export function benchRun(){benchResult=transform(saved)}
export function benchAnswer(){return benchResult}
";

fn seam<R: Candidate>(job: &str) {
    let (key, leg) = job.rsplit_once('-').unwrap();
    let mut work = Work::new(key, Path::new("."));
    if leg == "callee" {
        work.src.push_str(J2_CALLEE);
    }
    let mut r = load::<R>(&work);
    r.register(&work.answer).unwrap();
    let incoming = |r: &mut R| {
        assert_eq!(
            call(r, "incoming", &work.args, &work.shapes, &Shape::Unit),
            Value::Unit
        );
    };
    match leg {
        "in" => warm(&mut || incoming(&mut r), job),
        "out" => {
            incoming(&mut r);
            warm(
                &mut || {
                    assert_eq!(
                        call(&mut r, "outgoing", &[], &[], &work.answer),
                        work.args[0]
                    );
                },
                job,
            );
        }
        "transform" => warm(
            &mut || {
                assert_eq!(
                    call(&mut r, "transform", &work.args, &work.shapes, &work.answer),
                    work.expected
                );
            },
            job,
        ),
        "callee" => {
            incoming(&mut r);
            warm(
                &mut || {
                    assert_eq!(
                        call(&mut r, "benchRun", &[], &[], &Shape::Unit),
                        Value::Unit
                    );
                },
                job,
            );
            assert_eq!(
                call(&mut r, "benchAnswer", &[], &[], &work.answer),
                work.expected
            );
        }
        _ => panic!("unknown seam leg {leg}"),
    }
}

fn quick_launch(job: &str) {
    let work = Work::new("J8", Path::new("."));
    let cached =
        (job == "J8-cached").then(|| exact_js_quickjs::Module::linked_launch_fixture(&work.src));
    let bytes = cached
        .as_ref()
        .map_or(work.src.len(), |code| code.byte_len());
    reading(job, || {
        let code = cached.unwrap_or_else(|| Quick::bake(&work.src).unwrap());
        let mut r = Quick::open(code).unwrap();
        work.run(&mut r).unwrap();
    });
    println!("artifact,{bytes}");
}

fn rust_launch_sample(job: &str) {
    let work = Work::new("J8", Path::new("."));
    let (artifact, code) =
        compile_and_verify::<Rust>(&work.src, Mode::Module, &Default::default()).unwrap();
    let bytes = artifact.encode();
    let snapshot =
        (job == "J8-cached").then(|| Rust::build_launch_snapshot(code, limits()).unwrap());
    reading(job, || {
        let mut realm = match &snapshot {
            Some(image) => Rust::from_launch_snapshot(image, limits(), Default::default()).unwrap(),
            None => Rust::open((Rust::verify_bytecode(&bytes).unwrap(), false)).unwrap(),
        };
        work.run(&mut realm).unwrap();
    });
    println!(
        "artifact,{}",
        snapshot.as_ref().map_or(bytes.len(), |s| s.bytes.len())
    );
}

pub(super) fn run(engine: &str, job: &str) {
    match (engine, job) {
        ("quick", id) if id.starts_with("J8") => quick_launch(job),
        ("rust", id) if id.starts_with("J8") => rust_launch_sample(job),
        ("quick", id) if id.starts_with("J2-") => seam::<Quick>(job),
        ("rust", id) if id.starts_with("J2-") => seam::<Rust>(job),
        ("quick", _) => throughput::<Quick>(job),
        ("rust", _) => throughput::<Rust>(job),
        _ => panic!("unknown benchmark engine {engine}"),
    }
}
