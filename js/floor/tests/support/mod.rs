//! Two independent runs of one verified artifact. The floor's byte charge
//! is the part its heap limit actually bounds, measured before any image
//! operation that could collect. This intentionally exposes representation
//! differences in the oracle's absolute charge.
use exact_js_floor::{gc, heap::Vm, value::*, Config, Stop};
use exact_js_syntax::Mode;
use exact_js_vm::{Realm, VerifiedBytecode};
use exact_js_vm_api::{bytecode::BytecodeArtifact, *};

pub struct Quiet;
impl Host for Quiet {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) { panic!("unexpected post") }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected host call")
    }
}

#[derive(Debug, PartialEq)]
pub enum Answer { Number(u64), Fuel, Heap, Other(String) }
impl Answer {
    fn number(n: f64) -> Self {
        Self::Number(if n.is_nan() { f64::NAN.to_bits() } else { n.to_bits() })
    }
}
#[derive(Debug, PartialEq)]
pub struct Reading { pub answer: Answer, pub spent: u64, pub bytes: usize }

pub struct Program { pub artifact: BytecodeArtifact, pub verified: VerifiedBytecode }
impl Program {
    pub fn new(source: &str) -> Self {
        let m = exact_js_syntax::parse(source, Mode::Module, &Default::default()).unwrap();
        let artifact = exact_js_compile::compile_artifact(&m).unwrap();
        let verified = exact_js_vm::verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
        Self { artifact, verified }
    }
    pub fn oracle(&self) -> Realm {
        let mut r = Realm::new(Default::default(), Default::default());
        r.load(self.verified.clone()).unwrap();
        r
    }
    pub fn floor(&self) -> Box<Vm> {
        // SAFETY: the verified artifact and all its realm state are local.
        unsafe {
            let mut r = Vm::new(8 << 20);
            config().install(&mut r);
            r.load(&self.artifact, config().options());
            r.fuel = i64::MAX / 2;
            r
        }
    }
}
pub fn config() -> Config {
    Config { fuel: 2, mem: true, roots: 2, ..Default::default() }
}
pub fn oracle(r: &mut Realm, name: &str, args: &[i32], limits: Limits) -> Reading {
    r.measure_call_limits(limits);
    let at = r.fuel_spent();
    let values: Vec<_> = args.iter().map(|&i| Value::Number(i.into())).collect();
    let result = r.start_call(name, &values, &vec![Shape::Number; args.len()], &Shape::Number, &mut Quiet);
    let answer = match result {
        CallOutcome::Settled(Ok(Value::Number(n))) => Answer::number(n),
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Fuel))) => Answer::Fuel,
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Heap))) => Answer::Heap,
        e => Answer::Other(format!("{e:?}")),
    };
    Reading { answer, spent: r.fuel_spent() - at, bytes: r.charged_bytes() }
}
pub fn floor(r: &mut Vm, name: &str, args: &[i32], limits: Limits) -> Reading {
    let args: Vec<_> = args.iter().map(|&i| int(i)).collect();
    r.fuel = i64::try_from(limits.call_fuel).unwrap();
    r.budget_words = (limits.heap_bytes / 8).min(r.arena_words / 2 - gc::SLACK);
    unsafe {
        gc::set_limit(r);
        let answer = match r.run_export(name, &args) {
            Ok(v) if is_num(v) => Answer::number(to_f64(v)),
            Err((Stop::Fuel,_)) => Answer::Fuel,
            Err((Stop::Heap,_)) => Answer::Heap,
            other => Answer::Other(format!("{other:?}")),
        };
        let bytes = r.top.offset_from(r.arena.add(r.space)) as usize * 8;
        Reading { answer, spent: limits.call_fuel - r.fuel.max(0) as u64, bytes }
    }
}
