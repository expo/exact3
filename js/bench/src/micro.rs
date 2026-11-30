//! The per-kind microbenchmarks: one million of one call or one allocation in
//! a loop, the same body for every engine, with a checked answer. Each callee
//! is read from an array at module level, so no engine's optimiser can see
//! which function a call reaches. Each answer is a sum over the measured
//! operation's results, and each allocated value is read after it is made
//! (a field or an element) and compared with the one made before, which a
//! module binding keeps, so a wrong operation changes the answer and no
//! engine can delete the allocation or replace it by its fields.

/// Iterations of each loop.
pub(crate) const N: u64 = 1_000_000;
/// Half of them: the answer of a sum over `i & 1`.
const HALF: u64 = N / 2;

/// (name, module prelude, loop body, answer). The loop is
/// `for (let i = 0; i < N; i++) { body }` in `main`, which answers `s`.
pub(crate) const MICRO: &[(&str, &str, &str, u64)] = &[
    ("loop", "", "s+=i&1", HALF),
    (
        "call-closure0",
        "const f=opaque(function(){return 1});",
        "s+=f()",
        N,
    ),
    (
        "call-closure1",
        "const f=opaque(function(a){return a});",
        "s+=f(i&1)",
        HALF,
    ),
    (
        "call-closure3",
        "const f=opaque(function(a,b,c){return c});",
        "s+=f(0,0,i&1)",
        HALF,
    ),
    (
        "call-closure8",
        "const f=opaque(function(a,b,c,d,e,g,h,j){return j});",
        "s+=f(0,0,0,0,0,0,0,i&1)",
        HALF,
    ),
    (
        "call-method",
        "class C{m(){return 1}} const o=opaque(new C());",
        "s+=o.m()",
        N,
    ),
    (
        "call-bound",
        "const f=opaque(function(a,b){return a+b}.bind(null,1));",
        "s+=f(i&1)",
        N + HALF,
    ),
    (
        "call-native",
        "const f=opaque(Math.abs);",
        "s+=f(-(i&1))",
        HALF,
    ),
    (
        "call-getter",
        "const o=opaque({get g(){return 1}});",
        "s+=o.g",
        N,
    ),
    (
        "call-new",
        "class C{constructor(v){this.v=v}} const K=opaque(C);",
        "s+=new K(i&1).v",
        HALF,
    ),
    (
        "call-generator-next",
        "const it=opaque(function*(){for(let k=0;;k++)yield k&1})();",
        "s+=it.next().value",
        HALF,
    ),
    (
        "call-generator-delegate-1",
        "function* g0(){for(let k=0;;k++)yield k&1} const it=opaque(function*(){yield* g0()})();",
        "s+=it.next().value",
        HALF,
    ),
    (
        "call-generator-delegate-3",
        "function* g0(){for(let k=0;;k++)yield k&1} function* g1(){yield* g0()} function* g2(){yield* g1()} const it=opaque(function*(){yield* g2()})();",
        "s+=it.next().value",
        HALF,
    ),
    (
        "call-generator-delegate-plain",
        "class S{constructor(v){this.v=v;this.c=false} next(a){return this.c?{value:a,done:true}:(this.c=true,{value:this.v,done:false})} [Symbol.iterator](){return this}} const it=opaque(function*(){for(let k=0;;k++){const r=yield* new S(k&1);if(r!==undefined)throw 0}})();",
        "s+=it.next().value",
        HALF,
    ),
    (
        "call-apply",
        "const f=opaque(function(a,b,c){return c}); const args=[0,0,1];",
        "s+=f.apply(null,args)",
        N,
    ),
    (
        "call-spread",
        "const f=opaque(function(a,b,c){return c}); const args=[0,0,1];",
        "s+=f(...args)",
        N,
    ),
    (
        "store-computed-key",
        "const ring=opaque([0,0,0,0,0,0,0,0]);",
        "ring[i&7]=i&1;s+=ring[i&7]",
        HALF,
    ),
    (
        "alloc-object0",
        "let last=null;",
        "const o={};if(o!==last)s++;last=o",
        N,
    ),
    (
        "alloc-object1",
        "let last=null;",
        "const o={a:i&1};if(o!==last)s+=o.a;last=o",
        HALF,
    ),
    (
        "alloc-object4",
        "let last=null;",
        "const o={a:i&1,b:1,c:2,d:3};if(o!==last)s+=o.a+o.d-3;last=o",
        HALF,
    ),
    (
        "alloc-object16",
        "let last=null;",
        "const o={a:i&1,b:1,c:2,d:3,e:4,f:5,g:6,h:7,j:8,k:9,l:10,m:11,n:12,o:13,p:14,q:15};if(o!==last)s+=o.a+o.q-15;last=o",
        HALF,
    ),
    (
        "alloc-array0",
        "let last=null;",
        "const a=[];if(a!==last)s+=1+a.length;last=a",
        N,
    ),
    (
        "alloc-array4",
        "let last=null;",
        "const a=[i&1,1,2,3];if(a!==last)s+=a[0]+a[3]-3;last=a",
        HALF,
    ),
    ("alloc-array64", "let last=null;", ARRAY64, HALF),
    (
        "alloc-closure",
        "let last=null;",
        "const c=()=>i&1;if(c!==last)s+=c();last=c",
        HALF,
    ),
    (
        "alloc-concat",
        "const parts=opaque(['ab','cd','ef','gh']);",
        "s+=(parts[i&3]+parts[(i+1)&3]).length-3",
        N,
    ),
    (
        "alloc-bound",
        "const f=opaque(function(a){return a});",
        "s+=f.bind(null,i&1)()",
        HALF,
    ),
    (
        "alloc-iterator-result",
        "const xs=opaque(new Array(1000).fill(1)); let it=xs.values();",
        "let r=it.next();if(r.done){it=xs.values();r=it.next()}s+=r.value",
        N,
    ),
    (
        "alloc-generator",
        "const g=opaque(function*(){yield 1}); let last=null;",
        "const x=g();if(x!==last)s++;last=x",
        N,
    ),
    (
        "alloc-promise",
        "const P=opaque(Promise); let last=null;",
        "const p=P.resolve(i);if(p!==last)s++;last=p",
        N,
    ),
    (
        "read-shape1",
        "const os=opaque([{a:1,b:0},{a:1,b:0},{a:1,b:0}]);",
        "s+=os[i%3].a",
        N,
    ),
    (
        "read-shape3",
        "const os=opaque([{a:1,b:0},{b:0,a:1},{c:0,a:1}]);",
        "s+=os[i%3].a",
        N,
    ),
    (
        "write-shape1",
        "const os=opaque([{a:0,b:0},{a:0,b:0},{a:0,b:0}]);",
        "const o=os[i%3];o.a=i&1;s+=o.a",
        HALF,
    ),
    (
        "write-shape3",
        "const os=opaque([{a:0,b:0},{b:0,a:0},{c:0,a:0}]);",
        "const o=os[i%3];o.a=i&1;s+=o.a",
        HALF,
    ),
    (
        "read-symbol",
        "const k=Symbol('k');const o={a:0};o[k]=1;const os=opaque([o]);",
        "s+=os[0][k]",
        N,
    ),
    (
        "instanceof",
        "class B{} class L extends B{} const o=opaque(new L());const C=opaque(B);",
        "if(o instanceof C)s++",
        N,
    ),
    (
        "call-argument-count",
        "const f=opaque(function(a,b){return arguments.length});",
        "s+=f(i&1,0)",
        2 * N,
    ),
];

const ARRAY64: &str = "const a=[i&1,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,49,50,51,52,53,54,55,56,57,58,59,60,61,62,63];if(a!==last)s+=a[0]+a[63]-63;last=a";

/// The body of one microbenchmark.
pub(crate) fn body(prelude: &str, step: &str) -> String {
    loop_body(prelude, step, N)
}

/// The body of one microbenchmark at `n` iterations.
fn loop_body(prelude: &str, step: &str, n: u64) -> String {
    format!(
        "const opaqueCells=[];
function opaque(x){{opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}}
{prelude}
function main(){{let s=0;for(let i=0;i<{n};i++){{{step}}}return s}}
"
    )
}

/// The body of one microbenchmark at `n` iterations, and its answer there.
#[cfg(test)]
fn scaled(prelude: &str, step: &str, answer: u64, n: u64) -> (String, u64) {
    (loop_body(prelude, step, n), answer * n / N)
}

/// The checked answer of a job named `m-<name>`.
pub(crate) fn answer(job: &str) -> Option<u64> {
    let name = job.strip_prefix("m-")?;
    MICRO.iter().find(|m| m.0 == name).map(|m| m.3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_js_vm::Realm;
    use exact_js_vm_api::*;

    struct Local;
    impl Host for Local {
        fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
            panic!("unexpected effect")
        }
        fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
            panic!("unexpected synchronous host operation {op}")
        }
    }

    fn run(source: &str) -> f64 {
        let module = format!("{source}export {{ main }};\n");
        let (_, code) = exact_js_compile::compile_and_verify::<Realm>(
            &module,
            exact_js_syntax::Mode::Module,
            &Default::default(),
        )
        .unwrap();
        let limits = Limits {
            call_fuel: 1 << 32,
            ..Default::default()
        };
        let mut realm = Realm::new(limits, Default::default());
        realm.load(code).unwrap();
        match realm.start_call("main", &[], &[], &Shape::Number, &mut Local) {
            CallOutcome::Settled(Ok(Value::Number(n))) => n,
            other => panic!("{other:?}"),
        }
    }

    /// Every workload answers its stated sum at two loop counts, and that
    /// sum is not the loop count alone, so it depends on what each
    /// operation answered.
    #[test]
    fn seeded_each_answer_depends_on_the_operation() {
        let mut failures = vec![];
        for &(name, prelude, step, answer) in MICRO {
            for n in [64, 512] {
                let (source, want) = scaled(prelude, step, answer, n);
                let got = run(&source);
                if got != want as f64 {
                    failures.push(format!("{name} at {n}: {got}, want {want}"));
                }
            }
        }
        // The seed: a closure call answering 0 instead of its argument.
        let (_, prelude, step, answer) = MICRO[2];
        let wrong = prelude.replace("return a", "return 0");
        let (source, want) = scaled(&wrong, step, answer, 64);
        assert_ne!(run(&source), want as f64, "a wrong call keeps the answer");
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
