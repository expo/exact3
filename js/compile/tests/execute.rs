use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::*;
use exact_plan::Value;
struct NoHost;
impl Host for NoHost {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request")
    }

    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}
fn realm(src: &str, mode: Mode, limits: Limits) -> Realm {
    let (_, program) = compile_and_verify::<Realm>(src, mode, &Default::default()).unwrap();
    let mut r = Realm::new(limits, Default::default());
    r.load(program).unwrap();
    r
}
fn call(r: &mut Realm, shape: &Shape) -> CallOutcome {
    r.start_call("main", &[], &[], shape, &mut NoHost)
}
fn num(src: &str, want: f64) {
    let src = format!("export function main(){{{src}}}");
    assert_eq!(
        call(
            &mut realm(&src, Mode::Module, Limits::default()),
            &Shape::Number
        ),
        CallOutcome::Settled(Ok(Value::Number(want))),
        "{src}"
    );
}
#[test]
fn seeded_execution() {
    for (src, n) in [
        ("return 3+4*2", 11.),
        (
            "let next=make();return next()+next();function make(){let i=0; return (()=>()=>++i)()}",
            3.,
        ),
        (
            "return fib(8);function fib(n){return n<2?n:fib(n-1)+fib(n-2)}",
            21.,
        ),
        (
            "const {a,b:c}={a:3,b:4}; const [x,y]=[5,6];return a*c+x+y",
            23.,
        ),
        (
            "let s=0; outer:for(let i=0;i<4;i++){for(let j of [1,2]){if(i===2) continue outer;s+=j}}while(s<12)s++;switch(s){case 12:s+=2;break;default:s=0}return s",
            14.,
        ),
        (
            "let s=0; function f(){try{return ++s}finally{s+=4}}return f()+s",
            6.,
        ),
        (
            "try{try{throw 3}catch(e){throw e+2}finally{}}catch(e){return e}",
            5.,
        ),
        (
            "function f(a=3,...xs){return a+xs.length}return f(undefined,2,3)",
            5.,
        ),
        (
            "class A { constructor(x){this.x=x} get twice(){return this.x*2} add(n){return this.twice+n} }return new A(3).add(4)",
            10.,
        ),
    ] {
        num(src, n);
    }
}
#[test]
fn refused_forms_eval_at_runtime() {
    for expr in [
        "new Function('return 1')()",
        "eval('1')",
        "Function('x')",
        "new AsyncFunction('')",
        "GeneratorFunction('')",
    ] {
        let src = format!(
            "export function main(){{try{{{expr};return 'bad'}}catch(e){{return `fallback:${{e.name}}`}}}}"
        );
        assert_eq!(
            call(
                &mut realm(&src, Mode::Module, Limits::default()),
                &Shape::String
            ),
            CallOutcome::Settled(Ok(Value::str("fallback:EvalError")))
        );
    }
}

#[test]
fn seeded_limit_bypasses_finally() {
    let mut r = realm(
        "export function main(){try{while(true){}}finally{return 1}}",
        Mode::Module,
        Limits {
            call_fuel: 300,
            ..Default::default()
        },
    );
    assert_eq!(
        call(&mut r, &Shape::Number),
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Fuel)))
    );
    assert!(r.is_retired());
}

#[test]
fn seeded_abrupt_completions() {
    num(
        "let n=0; outer: for(let i=0;i<4;i++){try{if(i==1)continue outer;if(i==2)break outer;n++}finally{n+=10}}return n",
        31.,
    );
    num(
        "let n=0; function f(){try{try{return 3}finally{n++}}finally{n+=2}}return f()*10+n",
        33.,
    );
    num(
        "try { try { return 1 } finally { throw 3 } } catch(e){return e+2}",
        5.,
    );
    num(
        "let n=0; try{throw 0}catch(e){n++}finally{n*=3}return n",
        3.,
    );
    num(
        "let n=0;try{while(n<5){if(++n==2)break}n*=2}finally{n+=3}return n",
        7.,
    );
    num("function f(){try{throw 4}finally{return 2}}return f()", 2.);
}
#[test]
fn seeded_lexical_captures() {
    num(
        "let a=[];for(let i=0;i<3;i++){a[i]=()=>i}return a[0]()*100+a[1]()*10+a[2]()",
        12.,
    );
    num("let x=1;{let x=3;var f=()=>x}return f()+x", 4.);
    num("const o={x:5,f(){return ()=>this.x}};return o.f()()", 5.);
    num(
        "let a=(function fact(n){return n<2?1:n*fact(n-1)});return a(5)",
        120.,
    );
    num(
        "let n=0;const o={};function obj(){n++;return o}obj().x=2;obj().x+=3;return n*10+o.x",
        25.,
    );
    num(
        "try{let x=x}catch(e){return e.name==='ReferenceError'?1:0}return 0",
        1.,
    );
}
#[test]
fn seeded_operators_and_iterables() {
    num(
        "let n=0;do{n++}while(n<2); let x=(n++,3);x*=2;x/=3; x<<=2; x|=2; return x+~0+(16>>>2)+(4>>1)+(7%5)",
        17.,
    );
    num(
        "let n=0; false && ++n;true || ++n; (null ?? ++n); 0 ?? ++n; return n+(2!='2')+(2!=='2')+(1<=1)+(2>=2)",
        4.,
    );
    num(
        "let o={a:null};let before='a' in o;delete o.a;return before && !('a' in o)?1:0",
        1.,
    );
    num("let n=0;for(let c of 'a😀') n+=c.length;return n", 3.);
    num(
        "const seq={ [Symbol.iterator]() {let i=0;return {next(){return {value:i++,done:i>3}}}}};let n=0;for(const v of seq)n+=v;return n",
        3.,
    );
    num(
        "class A{constructor(x){this.x=x}get v(){return this.x+1}}class B extends A{constructor(x){super(x*2)}}let b=new B(3);return (b instanceof A) && (b instanceof B)?b.v:0",
        7.,
    );
    num(
        "let r=globalThis[Symbol.for('effect/GlobalValue')]??={};r.n=3;return globalThis[Symbol.for('effect/GlobalValue')].n",
        3.,
    );
}
#[test]
fn refused_forms_error_identity() {
    num(
        "try{new globalThis.Function('1')}catch(e){return e instanceof EvalError && e instanceof Error ? 1:0}",
        1.,
    );
}
#[test]
fn seeded_exports_and_arguments() {
    let src =
        "export default function(a,b=3,...rest){return a+b+rest.length} export const answer=7";
    let mut r = realm(src, Mode::Module, Limits::default());
    let args = [1., 2., 3., 4., 5., 6.].map(Value::Number);
    let result = r.start_call(
        "default",
        &args,
        &vec![Shape::Number; args.len()],
        &Shape::Number,
        &mut NoHost,
    );
    assert_eq!(result, CallOutcome::Settled(Ok(Value::Number(7.))));
    let result = r.start_call("answer", &[], &[], &Shape::Number, &mut NoHost);
    assert_eq!(result, CallOutcome::Settled(Ok(Value::Number(7.))));
}
#[test]
fn seeded_sites_fuel_and_wire_operands() {
    use exact_js_vm_api::bytecode::*;
    let src = format!(
        "export function main(){{let o={{x:0}};{}while(o.x<3000){{o.x++}}return o.x}}",
        "o.x++;".repeat(2800)
    );
    let (artifact, _) =
        compile_and_verify::<Realm>(&src, Mode::Module, &Default::default()).unwrap();
    let module = exact_js_syntax::parse(&src, Mode::Module, &Default::default()).unwrap();
    let earlier = exact_js_compile::compile_artifact_with_helpers(&module).unwrap();
    let previous = exact_js_compile::compile_artifact_for_schedule_11(&module).unwrap();
    for (schedule, artifact) in [(12, artifact), (11, previous), (9, earlier)] {
        let markers = schedule == 9;
        let mut saw_back = false;
        let mut longest = 0;
        for f in artifact.functions {
            let mut used = vec![];
            let mut i = 0;
            let mut since = 0;
            let mut prev = Op::Return;
            while i < f.code.len() {
                let start = i;
                let wide = f.code[i] == WIDE;
                i += usize::from(wide);
                let op = Op::decode(f.code[i]).unwrap();
                i += 1;
                if markers && start == 0 {
                    assert_eq!(op, Op::CheckFuel)
                }
                let mut args = vec![];
                for kind in op.operands() {
                    let a = if wide {
                        let a = u32::from_le_bytes(f.code[i..i + 4].try_into().unwrap());
                        i += 4;
                        a
                    } else {
                        let a = f.code[i];
                        i += 1;
                        a as u32
                    };
                    args.push(a);
                    if *kind == Operand::Site {
                        used.push(a)
                    }
                }
                if op == Op::CheckFuel {
                    since = 0
                } else {
                    since += 1;
                    longest = longest.max(since);
                    if markers {
                        assert!(since <= 1024)
                    }
                }
                if let Some(k) = op.operands().iter().position(|k| *k == Operand::Target) {
                    if (args[k] as usize) < start {
                        if schedule < 12 {
                            assert_eq!((op, prev), (Op::Jump, Op::CheckFuel));
                        } else {
                            assert_eq!(op, Op::JumpIfTrue);
                        }
                        saw_back = true;
                    }
                }
                prev = op;
            }
            used.sort_unstable();
            assert_eq!(used, (0..f.sites).collect::<Vec<_>>());
        }
        assert!(saw_back);
        if !markers {
            assert!(longest > 1024);
        }
    }
    // The span still stops before the budget is exceeded, even on the
    // straight-line part that no longer contains periodic markers.
    for budget in [301, 2408] {
        let mut r = realm(
            &src,
            Mode::Module,
            Limits {
                call_fuel: budget,
                ..Default::default()
            },
        );
        assert_eq!(
            call(&mut r, &Shape::Number),
            CallOutcome::Settled(Err(Failure::Limit(LimitKind::Fuel)))
        );
        assert_eq!(r.fuel_spent(), budget);
    }
}

#[test]
fn seeded_iterator_close() {
    let factory = "let closed=0; const iterable={[Symbol.iterator](){let i=0;return {next(){return {done:i>=3,value:i++}},return(){closed++;return {}}}}};";
    for (loop_body, expected) in [
        (
            "for(const v of iterable){if(v<1)continue;break}return closed",
            1.,
        ),
        ("for(const v of iterable){continue}return closed", 0.),
        (
            "function f(){for(const v of iterable){return 2}}return f()+closed",
            3.,
        ),
        (
            "try{for(const v of iterable){throw 3}}catch(e){return e+closed}",
            4.,
        ),
    ] {
        num(&format!("{factory}{loop_body}"), expected)
    }
}
#[test]
fn seeded_parameter_scope_and_super() {
    num(
        "function f(a=b,b=2){return a}try{f()}catch(e){return e.name==='ReferenceError'?1:0}return 0",
        1.,
    );
    num(
        "class A{ f(){return this.x}get n(){return this.x+1}} class B extends A{f(){return super.f()+super.n}} let b=new B();b.x=5;return b.f()",
        11.,
    );
}

#[test]
fn seeded_s1_array_and_string_operations() {
    num(
        "const a=[];a.push(2,3);const obj={push(x){return x*2}};return a.length+a[1]+obj.push(4)",
        13.,
    );
    num(
        r"const t='\uD800';return t.charCodeAt(0)+'😀'.length",
        55298.,
    );
    num(
        "const a=[];a.push(a);const b=[1];b.push(b);return a.join()==='' && b.join()==='1,' ? 1 : 0",
        1.,
    );
}

#[test]
fn seeded_corrupt_compiled_site_is_refused_before_load() {
    let (mut a, _) = compile_and_verify::<Realm>(
        "export const main=()=>({x:4}).x",
        Mode::Module,
        &Default::default(),
    )
    .unwrap();
    let body = a.functions.iter_mut().find(|f| f.sites > 0).unwrap();
    body.sites = 0;
    assert!(exact_js_vm::verify_bytecode(&a.encode()).is_err());
}
#[test]
fn seeded_refused_forms_stand_in_fallback() {
    let mut r = realm(
        "export function main(){try{new Function('return 1')()}catch(e){return 'fallback:' + e.name}}",
        Mode::Module,
        Limits::default(),
    );
    assert_eq!(
        call(&mut r, &Shape::String),
        CallOutcome::Settled(Ok(Value::str("fallback:EvalError")))
    );
}
#[test]
fn seeded_module_init_failure_is_retained() {
    let src =
        "globalThis.count=(globalThis.count??0)+1;throw globalThis.count;export const main=()=>9";
    let mut r = realm(src, Mode::Module, Limits::default());
    for _ in 0..2 {
        let result = call(&mut r, &Shape::Number);
        let CallOutcome::Settled(Err(Failure::Thrown(thrown))) = result else {
            panic!("module initialization should throw: {result:?}");
        };
        assert_eq!(thrown.text, "1");
        r.release_thrown(&thrown.handle.unwrap()).unwrap();
    }
}

#[test]
fn seeded_core_library() {
    num(
        "return Math.imul(7,6)+Number.isSafeInteger(1)+Math.floor(Math.sqrt(16))",
        47.,
    );
    num(
        "let a=[3,1,2];return a.map(x=>x*2).sort((a,b)=>a-b).reduce((a,b)=>a+b,0)",
        12.,
    );
    num(
        "const o=Object.create({p:4});o.x=2;return Object.keys(o).length+o.p+o.x",
        7.,
    );
    num(
        r#"return ('\uD83D'+'\uDE00').codePointAt(0)+'x'.repeat(3).length"#,
        128515.,
    );
}
