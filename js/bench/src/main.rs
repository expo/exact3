#![forbid(unsafe_code)]
use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::{Realm, VerifiedBytecode};
use exact_js_vm_api::*;
use std::time::Instant;
mod micro;
mod reading;
mod seam;
struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected effect")
    }

    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}
/// The design's 64 MiB heap unless `EXACT_JS_HEAP_MIB` names another; call
/// fuel well above what any workload spends, so fuel never stops a reading.
fn limits() -> Limits {
    let mib = std::env::var("EXACT_JS_HEAP_MIB").map_or(64, |s| s.parse().unwrap());
    Limits {
        heap_bytes: mib << 20,
        call_fuel: 2_000_000_000,
        ..Default::default()
    }
}
/// Exact's form of a workload: its body and an export list.
fn module(body: &str, names: &[&str]) -> String {
    format!(
        "{body}
export {{ {} }};
",
        names.join(", ")
    )
}
fn program(src: &str) -> (bytecode::BytecodeArtifact, VerifiedBytecode) {
    compile_and_verify::<Realm>(src, Mode::Module, &Default::default()).unwrap()
}
fn load(p: &VerifiedBytecode, typed: bool) -> Realm {
    let mut r = if typed {
        Realm::with_builtins(limits(), Default::default(), &TypedArrays)
    } else {
        Realm::new(limits(), Default::default())
    };
    r.load(p.clone()).unwrap();
    r
}
fn call(r: &mut Realm, name: &str, args: &[Value], shapes: &[Shape], answer: &Shape) -> Value {
    match r.start_call(name, args, shapes, answer, &mut Local) {
        CallOutcome::Settled(Ok(v)) => v,
        e => panic!("{name}: {e:?}"),
    }
}
fn median(mut f: impl FnMut()) -> f64 {
    let mut samples = [0.; 11];
    for t in &mut samples {
        let start = Instant::now();
        f();
        *t = start.elapsed().as_secs_f64() * 1000.;
    }
    samples.sort_by(f64::total_cmp);
    samples[5]
}
fn ray_body(shapes: usize) -> String {
    format!(
        r#"
            class Vec3 {{constructor(i){{this.x=i+1;this.y=2;this.z=3;
            if(i>=1)this.color=1;if(i>=2)this.opacity=1;if(i>=3)this.tag=1;}}}}
            const rays=[];for(let i=0;i<{shapes};i++)rays.push(new Vec3(i));
            function main(){{let sum=0;for(let i=0;i<8192;i++){{const v=rays[i%{shapes}];
            sum+=v.x*2+v.y*3+v.z*4}}return sum}}
"#
    )
}
fn j1() {
    println!(
        "\n| J1 shapes | Cold ms | Warm ms | Dot products/s | Dictionary lookups | Shape walks | Mono hits | Poly hits |\n|---:|---:|---:|---:|---:|---:|---:|---:|"
    );
    for shapes in [1, 2, 4] {
        let (_, p) = program(&module(&ray_body(shapes), &["main"]));
        let expected = Value::Number((8192 * (19 + shapes)) as f64);
        let run = |r: &mut Realm| assert_eq!(call(r, "main", &[], &[], &Shape::Number), expected);
        let cold = median(|| run(&mut load(&p, false)));
        let mut r = load(&p, false);
        run(&mut r);
        let warm = median(|| run(&mut r));
        let before = r.ic_stats();
        run(&mut r);
        let after = r.ic_stats();
        println!(
            "| {shapes} | {cold:.3} | {warm:.3} | {:.0} | {} | {} | {} | {} |",
            8192000. / warm,
            after.dictionary_lookups - before.dictionary_lookups,
            after.shape_tree_walks - before.shape_tree_walks,
            after.monomorphic_hits - before.monomorphic_hits,
            after.polymorphic_hits - before.polymorphic_hits
        );
    }
}
fn j3_input(mib: usize) -> String {
    let stops = (0..512)
        .map(|i| serde_json::json!({"id":i,"station":"Central","notice":""}))
        .collect::<Vec<_>>();
    let mut document = serde_json::json!({"route":"local","stops":stops});
    let remaining = (mib << 20) - document.to_string().len();
    let notice = "Board at the north platform. ".repeat(80 * mib);
    let stops = document["stops"].as_array_mut().unwrap();
    let count = stops.len();
    for (i, stop) in stops.iter_mut().enumerate() {
        let length = remaining / count + usize::from(i < remaining % count);
        stop["notice"] = notice[..length].into();
    }
    let reply = document.to_string();
    assert_eq!(reply.len(), mib << 20);
    reply
}
fn j3() {
    let reply = j3_input(1);
    let input = [Value::str(&reply)];
    let (_, p) = program(&module(JSON_BODY, &["main"]));

    let run = |r: &mut Realm| {
        assert_eq!(
            call(r, "main", &input, &[Shape::String], &Shape::String),
            input[0]
        )
    };
    let mut r = load(&p, false);
    run(&mut r);
    let cold = median(|| run(&mut load(&p, false)));
    let warm = median(|| run(&mut r));
    println!(
        "\nJ3 JSON round trip, {} bytes. Cold {cold:.3} ms, warm {warm:.3} ms, {:.1} MB/s of input.",
        reply.len(),
        reply.len() as f64 / (warm * 1000.)
    );
}
const JSON_BODY: &str = "function main(text){return JSON.stringify(JSON.parse(text))}\n";
const CHECKSUM_BODY: &str = "function main(){const n=16777216;const a=new Uint8Array(n);a.fill(3);a[n-1]=7;let sum=0;for(let i=0;i<n;i++)sum+=a[i];return sum}\n";
fn j7() {
    let (_, p) = program(&module(CHECKSUM_BODY, &["main"]));
    let run = |r: &mut Realm| {
        assert_eq!(
            call(r, "main", &[], &[], &Shape::Number),
            Value::Number(3. * 16777216. + 4.)
        )
    };
    let cold = median(|| run(&mut load(&p, true)));
    let mut r = load(&p, true);
    run(&mut r);
    let warm = median(|| run(&mut r));
    println!(
        "\nJ7 Uint8Array checksum, 16 MiB. Cold {cold:.3} ms, warm {warm:.3} ms, {:.2} MB/s.",
        16777216. / (warm * 1000.)
    );
}
fn launch_body(strings: usize) -> String {
    let mut src = String::from("const names=[");
    for i in 0..strings {
        src.push_str(&format!(
            "'platform-{i:03}-{}',",
            "local-express-".repeat(8)
        ));
    }
    src.push_str(
        "];let total=0;for(const name of names)total+=name.length;function main(){return total}\n",
    );
    src
}
fn launch_refusal() {
    use bytecode::{BytecodeArtifact, Function, HandlerRange, Op};
    let mut init = Function::new("__init__", 2);
    let start = init.emit(Op::HostCall, &[0, 7, 0, 0]);
    let end = init.emit(Op::LoadUndef, &[0]);
    init.emit(Op::Return, &[0]);
    init.handlers.push(HandlerRange {
        start,
        end,
        handler_pc: end,
        catch_reg: 1,
    });
    let code = Realm::verify_bytecode(&BytecodeArtifact::new(vec![init]).encode()).unwrap();
    assert!(
        matches!(Realm::build_launch_snapshot(code,limits()),Err(Failure::Refused(e)) if e.code=="LaunchEffect")
    );
    let (_, p) =
        program("let x=0;try{x=Math.random()}catch(e){x=1}export function main(){return x}");
    assert!(
        matches!(Realm::build_launch_snapshot(p,limits()),Err(Failure::Refused(e)) if e.code=="LaunchEffect")
    );
}
fn j8() {
    let (a, p) = program(&module(&launch_body(512), &["main"]));
    let bytes = a.encode();
    let snapshot = Realm::build_launch_snapshot(p, limits()).unwrap();
    let run = |r: &mut Realm| {
        assert_eq!(
            call(r, "main", &[], &[], &Shape::Number),
            Value::Number(512. * 125.)
        )
    };
    let cold = median(|| run(&mut load(&Realm::verify_bytecode(&bytes).unwrap(), false)));
    let restore = median(|| {
        run(&mut Realm::from_launch_snapshot(&snapshot, limits(), Default::default()).unwrap())
    });
    let empty = Realm::new(limits(), Default::default()).charged_bytes();
    assert!(empty <= 128 << 10);
    launch_refusal();
    println!(
        "\nJ8 first answer, {} byte module. Cold evaluation {cold:.3} ms, launch snapshot {restore:.3} ms, {} raw snapshot bytes, {empty} empty-realm charged bytes. Guarded host call and session read both discarded.",
        bytes.len(),
        snapshot.bytes.len()
    );
}
fn main() {
    if let Some(job) = std::env::args().nth(1) {
        reading::run(&job);
        return;
    }
    println!(
        "# Exact JS benchmarks\n\nMedian of 11 checked runs on {} {}. Cold starts use a fresh realm. Warm runs reuse an initialized realm.",
        std::env::consts::ARCH,
        std::env::consts::OS
    );
    j1();
    seam::j2();
    j3();
    j8();
    j7();
}
#[cfg(test)]
mod tests {
    #[test]
    fn seeded_launch_refusal() {
        super::launch_refusal()
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use reading::warm_fuel_observed;
