#![forbid(unsafe_code)]
//! Hand-written strict module cases with phase-specific negative expectations (LLP 1189).
use exact_js_compile::compile;
use exact_js_syntax::{parse, Mode};
use exact_js_typed_arrays::TypedArrays;
use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::*;
use exact_plan::Value;
use std::{collections::BTreeMap, fmt};

pub struct LocalHost;
impl Host for LocalHost {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host operation")
    }

    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}
#[derive(Clone, Copy)]
pub enum Expect<'a> {
    Truth,
    Async,
    Parse(&'a str),
    Runtime(&'a str),
}
pub struct Case<'a> {
    pub body: &'a str,
    pub expect: Expect<'a>,
}
pub fn module(src: &str, mode: Mode, limits: Limits) -> Result<Realm, String> {
    let m = parse(src, mode, &Default::default()).map_err(|e| format!("{e:?}"))?;
    let (artifact, p) = compile::<Realm>(&m).map_err(|e| format!("{e:?}"))?;
    let mut r = if artifact.required_units & BuiltinUnit::TypedArrays as u32 != 0 {
        Realm::with_builtins(limits, Default::default(), &TypedArrays)
    } else {
        Realm::new(limits, Default::default())
    };
    r.load(p).map_err(|e| format!("{e:?}"))?;
    Ok(r)
}
impl Case<'_> {
    pub fn run(&self) -> Result<(), String> {
        let src = match self.expect {
            Expect::Parse(code) => {
                return match parse(self.body, Mode::Module, &Default::default()) {
                    Err(errors) if errors.iter().any(|d| d.code == code) => Ok(()),
                    Err(errors) => Err(format!("expected {code}, got {errors:?}")),
                    Ok(_) => Err(format!("expected parse refusal {code}")),
                };
            }
            Expect::Truth => format!("export function main() {{ {} }}", self.body),
            Expect::Async => format!(
                "let calls=0,ok=false;
                 function $DONE(err){{calls++;ok=err===undefined}}
                 export function main(){{ {} }}
                 export function outcome(){{return calls===1 && ok}}",
                self.body
            ),
            Expect::Runtime(name) => format!(
                "export function main(){{
                    try{{ {} }}catch(e){{
                        if(e instanceof {name} && e.name==='{name}')throw '{name}';
                        throw 'wrong exception';
                    }}
                }}",
                self.body
            ),
        };
        let mut r = module(&src, Mode::Module, Limits::default())?;
        let call = |r: &mut Realm, name, shape| r.start_call(name, &[], &[], shape, &mut LocalHost);
        let result = match self.expect {
            Expect::Async => {
                let init = call(&mut r, "main", &Shape::Unit);
                if init != CallOutcome::Settled(Ok(Value::Unit)) {
                    return Err(format!("async setup: {init:?}"));
                }
                call(&mut r, "outcome", &Shape::Bool)
            }
            Expect::Runtime(name) => {
                let res = call(&mut r, "main", &Shape::Unit);
                return if matches!(&res,CallOutcome::Settled(Err(Failure::Thrown(s))) if s==name) {
                    Ok(())
                } else {
                    Err(format!("expected thrown {name}, got {res:?}"))
                };
            }
            _ => call(&mut r, "main", &Shape::Bool),
        };
        if result == CallOutcome::Settled(Ok(Value::Bool(true))) {
            Ok(())
        } else {
            Err(format!("{result:?}"))
        }
    }
}
#[derive(Default)]
pub struct Report {
    topics: BTreeMap<String, (usize, usize)>,
    pub failures: Vec<String>,
}
impl Report {
    pub fn run(&mut self, topic: &str, case: Case<'_>) {
        let row = self.topics.entry(topic.into()).or_default();
        match case.run() {
            Ok(()) => row.0 += 1,
            Err(e) => {
                row.1 += 1;
                self.failures.push(format!("{topic}: {}: {e}", case.body));
            }
        }
    }
    pub fn passed(&self) -> usize {
        self.topics.values().map(|r| r.0).sum()
    }
}
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "| Topic | Pass | Fail |\n|---|---:|---:|")?;
        for (topic, (pass, fail)) in &self.topics {
            writeln!(f, "| {topic} | {pass} | {fail} |")?;
        }
        for e in &self.failures {
            writeln!(f, "{e}")?;
        }
        Ok(())
    }
}
