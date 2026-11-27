use exact_js_quickjs::Realm as Quick;
use exact_js_vm::Realm as Rust;
use exact_js_vm_api::*;
use std::{fs, path::Path, time::Instant};
mod bench;
mod corpus;
mod shared_cases;
mod state;

#[derive(Copy, Clone)]
enum Expect<'a> {
    Truth,
    Async,
    Parse(&'a str),
    Runtime(&'a str),
}
use Expect::*;
include!(concat!(env!("OUT_DIR"), "/fixtures.rs"));

type Check<T> = Result<T, String>;
struct NoHost;
impl Host for NoHost {
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
    fn post(&mut self, _: RequestId, op: u32, _: Vec<HostArg>) {
        panic!("unexpected host op {op}")
    }
}

trait Candidate: JsRealm {
    type Prepared: Clone;
    fn register(&mut self, sh: &Shape) -> Check<()>;
    fn bake(src: &str) -> Check<Self::Prepared>;
    fn bounded(p: Self::Prepared, limits: Limits) -> Check<Self>;
    fn open(p: Self::Prepared) -> Check<Self> {
        Self::bounded(p, limits())
    }
}
fn limits() -> Limits {
    Limits {
        heap_bytes: 256 << 20,
        call_fuel: 2_000_000_000,
        ..Default::default()
    }
}
impl Candidate for Quick {
    type Prepared = exact_js_quickjs::Module;
    fn register(&mut self, _: &Shape) -> Check<()> {
        Ok(())
    }
    fn bake(src: &str) -> Check<Self::Prepared> {
        Self::verify_bytecode(src.as_bytes()).map_err(|r| format!("{} {}", r.code, r.message))
    }
    fn bounded(p: Self::Prepared, l: Limits) -> Check<Self> {
        let mut r = Self::new(l, Default::default());
        r.load(p).map_err(|e| format!("{e:?}"))?;
        Ok(r)
    }
}
impl Candidate for Rust {
    type Prepared = (exact_js_vm::VerifiedBytecode, bool);
    fn register(&mut self, sh: &Shape) -> Check<()> {
        self.register_shape(sh).map_err(|e| format!("{e:?}"))
    }
    fn bake(src: &str) -> Check<Self::Prepared> {
        exact_js_compile::compile_and_verify::<Rust>(
            src,
            exact_js_syntax::Mode::Module,
            &Default::default(),
        )
        .map(|(a, p)| (p, a.required_units & BuiltinUnit::TypedArrays as u32 != 0))
        .map_err(|ds| {
            format!(
                "{} {} at {}..{}",
                ds[0].code, ds[0].message, ds[0].start_offset, ds[0].end_offset
            )
        })
    }
    fn bounded(p: Self::Prepared, l: Limits) -> Check<Self> {
        let mut r = if p.1 {
            Self::with_builtins(l, Default::default(), &exact_js_typed_arrays::TypedArrays)
        } else {
            Self::new(l, Default::default())
        };
        r.load(p.0).map_err(|e| format!("{e:?}"))?;
        Ok(r)
    }
}
fn checked<R: JsRealm>(
    realm: &mut R,
    name: &str,
    args: &[Value],
    shapes: &[Shape],
    answer: &Shape,
    expected: &Value,
) -> Check<()> {
    match realm.start_call(name, args, shapes, answer, &mut NoHost) {
        CallOutcome::Settled(Ok(v)) if v == *expected => Ok(()),
        CallOutcome::Settled(Ok(_)) => Err(format!("{name} returned a different value")),
        other => Err(format!("{other:?}")),
    }
}

fn case<R: Candidate>(expect: Expect, body: &str) -> Check<()> {
    let src=match expect{
        Parse(code)=>return match R::bake(body){
            Err(e) if e.split_whitespace().next()==Some(code)=>Ok(()),
            Err(e)=>Err(format!("expected {code}, got {e}")),
            Ok(_)=>Err(format!("accepted source requiring {code}"))
        },
        Truth=>format!("export function main(){{{body}}}"),
        Runtime(name)=>format!("export function main(){{try{{{body}}}catch(e){{if(e instanceof {name} && e.name==='{name}')throw '{name}';throw 'wrong exception'}}}}"),
        Async=>format!("let calls=0,ok=false;function $DONE(err){{calls++;ok=err===undefined}}export function main(){{{body}}}export function outcome(){{return calls===1 && ok}}")
    };
    let mut r = R::open(R::bake(&src)?)?;
    match expect {
        Truth => checked(&mut r, "main", &[], &[], &Shape::Bool, &Value::Bool(true)),
        Runtime(name) => match r.start_call("main", &[], &[], &Shape::Unit, &mut NoHost) {
            CallOutcome::Settled(Err(Failure::Thrown(s))) if s == name => Ok(()),
            v => Err(format!("expected thrown {name}, got {v:?}")),
        },
        Async => {
            checked(&mut r, "main", &[], &[], &Shape::Unit, &Value::Unit)?;
            checked(
                &mut r,
                "outcome",
                &[],
                &[],
                &Shape::Bool,
                &Value::Bool(true),
            )
        }
        Parse(_) => unreachable!(),
    }
}
fn cases<R: Candidate>() -> Check<()> {
    let mut passes = 0;
    let mut failures = 0;
    for (dir, rows) in dirs() {
        for (i, (expect, body)) in rows.iter().enumerate() {
            match case::<R>(*expect, body) {
                Ok(()) => {
                    passes += 1;
                    println!("CASE {dir}/{} pass", i + 1)
                }
                Err(e) => {
                    failures += 1;
                    println!("CASE {dir}/{} {e}", i + 1)
                }
            }
        }
    }
    for (expect, body) in [
        (Truth, "return false"),
        (Async, "Promise.resolve(1)"),
        (Async, "$DONE();$DONE()"),
        (Async, "$DONE('error')"),
        (Runtime("TypeError"), "throw new RangeError()"),
        (Parse("e6.with-statement"), "export const x=1"),
    ] {
        if case::<R>(expect, body).is_ok() {
            return Err(format!("harness accepted wrong outcome: {body}"));
        }
    }
    println!("CASES {passes} passed, {failures} failed; 6 wrong outcomes refused");
    if passes < 80 || failures != 0 {
        return Err("conformance floor".into());
    }
    Ok(())
}

struct Work {
    src: String,
    export: &'static str,
    args: Vec<Value>,
    shapes: Vec<Shape>,
    answer: Shape,
    expected: Value,
}
impl Work {
    fn new(id: &str, dir: &Path) -> Self {
        let bundle =
            || fs::read_to_string(dir.join(format!("{id}.mjs"))).expect("prepared ESM fixture");
        let numeric = |src: String, n: f64| Self {
            src,
            export: "main",
            args: vec![],
            shapes: vec![],
            answer: Shape::Number,
            expected: Value::Number(n),
        };
        match id {
            "J1-1" | "J1-2" | "J1-4" => {
                let n = id[3..].parse().unwrap();
                numeric(j1(n), f64::from(8192 * (19 + n)))
            }
            "J2-512" | "J2-4096" => {
                let (shape, input, expected) = data(id[3..].parse().unwrap());
                Self {
                    src: J2.into(),
                    export: "transform",
                    args: vec![input],
                    shapes: vec![shape.clone()],
                    answer: shape,
                    expected,
                }
            }
            "J3" => {
                let text = Value::str(&reply());
                Self {
                    src: J3.into(),
                    export: "main",
                    args: vec![text.clone()],
                    shapes: vec![Shape::String],
                    answer: Shape::String,
                    expected: text,
                }
            }
            "J4" => numeric(bundle(), 9375.),
            "J5" => numeric(bundle(), 49995000.),
            "J6" => {
                let prose = "The local service stops at every station. ".repeat(32);
                let block = format!("# Stops\n\n- North\n\n{prose}See [map](route)\n\n");
                let html = format!("<h1>Stops</h1>\n<ul>\n<li>North</li>\n</ul>\n<p>{prose}See <a href=\"route\">map</a></p>\n");
                let n = 200_000 / block.len();
                let tail = ".".repeat(200_000 % block.len());
                let text = format!("{}{tail}", block.repeat(n));
                let output = format!("{}<p>{tail}</p>\n", html.repeat(n));
                assert_eq!(text.len(), 200_000);
                Self {
                    src: bundle(),
                    export: "main",
                    args: vec![Value::str(&text)],
                    shapes: vec![Shape::String],
                    answer: Shape::String,
                    expected: Value::str(&output),
                }
            }
            "J7" => numeric(J7.into(), 50331652.),
            "J8" => numeric(launch_module(), 64000.),
            _ => panic!("unknown workload {id}"),
        }
    }
    fn run<R: JsRealm>(&self, r: &mut R) -> Check<()> {
        checked(
            r,
            self.export,
            &self.args,
            &self.shapes,
            &self.answer,
            &self.expected,
        )
    }
}
fn measure<R: Candidate>(id: &str, dir: &Path) -> Check<()> {
    if id == "cases" {
        return cases::<R>();
    }
    if id == "empty" {
        let r = R::new(limits(), Default::default());
        println!("EMPTY {} charged bytes", r.charged_bytes());
        return Ok(());
    }
    let work = Work::new(id, dir);
    let baked = R::bake(&work.src)?;
    let mut samples = Vec::new();
    if id == "J8" {
        for _ in 0..5 {
            let start = Instant::now();
            let mut r = R::open(baked.clone())?;
            work.run(&mut r)?;
            samples.push(start.elapsed());
        }
    } else {
        let mut r = R::open(baked)?;
        work.run(&mut r)?;
        for _ in 0..5 {
            let start = Instant::now();
            work.run(&mut r)?;
            samples.push(start.elapsed());
        }
    }
    samples.sort();
    println!("TIME {:.3}", samples[2].as_secs_f64() * 1000.);
    Ok(())
}
fn main() {
    let baseline = rss("VmRSS:");
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (engine, id) = (&args[0], &args[1]);
    if args[0] == "state" {
        state::run(&args[1], &args[2]);
        return;
    }
    if args[0] == "bench" {
        bench::run(&args[1], &args[2]);
        return;
    }
    let result = (|| match (engine.as_str(), id.as_str()) {
        ("quick", "sdk") => shared_cases::sdk::<Quick>(),
        ("rust", "sdk") => shared_cases::sdk::<Rust>(),
        ("quick", "limits") => shared_cases::limits::<Quick>(),
        ("rust", "limits") => shared_cases::limits::<Rust>(),
        ("rust", "J8-snapshot") => rust_launch(true),
        ("rust", "J8") => rust_launch(false),
        ("quick", "J8-snapshot") => {
            let baked = Quick::bake(&launch_module())?;
            println!("ARTIFACT {} module bytes", baked.byte_len());
            let r = Quick::open(baked)?;
            Err(r.snapshot().unwrap_err().code)
        }
        ("quick", "corpus") => corpus::check::<Quick>(Path::new(&args[2])),
        ("rust", "corpus") => corpus::check::<Rust>(Path::new(&args[2])),
        ("quick", id) => measure::<Quick>(id, Path::new(&args[2])),
        ("rust", id) => measure::<Rust>(id, Path::new(&args[2])),
        _ => panic!("unknown engine"),
    })();
    println!("MEM {baseline} {}", rss("VmHWM:"));
    if let Err(e) = result {
        println!("REFUSED {e}");
        std::process::exit(2)
    }
}

fn rss(field: &str) -> u64 {
    fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find_map(|line| {
            line.strip_prefix(field)?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
        .expect("Linux RSS field")
}
fn rust_launch(snapshot: bool) -> Check<()> {
    let w = Work::new("J8", Path::new("."));
    let (artifact, code) = exact_js_compile::compile_and_verify::<Rust>(
        &w.src,
        exact_js_syntax::Mode::Module,
        &Default::default(),
    )
    .map_err(|e| format!("{e:?}"))?;
    let bytes = artifact.encode();
    let image = if snapshot {
        Some(Rust::build_launch_snapshot(code, limits()).map_err(|e| format!("{e:?}"))?)
    } else {
        None
    };
    println!(
        "ARTIFACT {} bytes",
        image.as_ref().map_or(bytes.len(), |s| s.bytes.len())
    );
    let mut samples = vec![];
    for _ in 0..5 {
        let t = Instant::now();
        let mut r = if let Some(image) = &image {
            Rust::from_launch_snapshot(image, limits(), Default::default())
                .map_err(|e| e.message)?
        } else {
            Rust::open((Rust::verify_bytecode(&bytes).map_err(|e| e.message)?, false))?
        };
        w.run(&mut r)?;
        samples.push(t.elapsed());
    }
    samples.sort();
    println!("TIME {:.3}", samples[2].as_secs_f64() * 1000.);
    Ok(())
}
