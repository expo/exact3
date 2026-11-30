use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_compile::compile_artifact;
use exact_js_conformance::{module, LocalHost};
use exact_js_syntax::{parse, Mode};
use exact_js_value::Shape;
use exact_js_vm::{verify_with_units, Realm};
use exact_js_vm_api::{CallOutcome, JsRealm, Limits};
use exact_plan::Value;

const CALL_PATHS: &[(&str, &str)] = &[
    (
        "call",
        "function f(n){return n ? 1+f.call(null,n-1) : 0} return f(5000)===5000",
    ),
    (
        "apply",
        "function f(n){return n ? 1+f.apply(null,[n-1]) : 0} return f(5000)===5000",
    ),
    (
        "bound",
        "function f(n){return n ? 1+bound(n-1) : 0} const bound=f.bind(null).bind(null); return bound(5000)===5000",
    ),
    (
        "spread",
        "const f=(...a)=>a[0] ? 1+f(...[a[0]-1]) : 0; return f(5000)===5000",
    ),
    (
        "new with spread",
        "function F(n){this.n=n ? 1+new F(...[n-1]).n : 0} return new F(5000).n===5000",
    ),
    (
        "class field",
        "let n=5000; class C { value = n-- ? 1+new C().value : 0 } return new C().value===5000",
    ),
    (
        "explicit class field",
        "let n=5000; class C { value = n-- ? 1+new C(1).value : 0; constructor(x){this.value *= x} } return new C(1).value===5000",
    ),
    (
        "derived class field",
        "let n=5000; class B {} class C extends B { value = n-- ? 1+new C().value : 0 } return new C().value===5000",
    ),
    (
        "get",
        "let n=5000; const o={get x(){return n-- ? 1+this.x : 0}}; return o.x===5000",
    ),
    (
        "set",
        "let answer=0; const o={set x(n){if(n) this['x']=n-1; answer++}}; o.x=5000; return answer===5001",
    ),
    (
        "private accessor",
        "let n=5000; class C { get #x(){return n-- ? 1+this.#x : 0} value(){return this.#x} } return new C().value()===5000",
    ),
    (
        "private setter",
        "let answer=0; class C { set #x(n){if(n) this.#x=n-1; answer++} run(){this.#x=5000} } new C().run(); return answer===5001",
    ),
    (
        "generator next",
        "function* f(n){return n ? 1+f(n-1).next().value : 0} return f(5000).next().value===5000",
    ),
    (
        "yield delegation",
        "function* f(n){return n ? 1+(yield* f(n-1)) : 0} return f(5000).next().value===5000",
    ),
];

fn number(realm: &mut Realm, name: &str) -> CallOutcome {
    realm.start_call(name, &[], &[], &Shape::Number, &mut LocalHost)
}

fn load(src: &str) -> Realm {
    module(src, Mode::Module, limits()).unwrap()
}

fn limits() -> Limits {
    Limits {
        call_fuel: 10_000_000,
        ..Limits::default()
    }
}

fn native_depth(realm: &Realm, expected: u32) {
    #[cfg(debug_assertions)]
    assert_eq!(realm.peak_native_dispatch_depth(), expected);
    #[cfg(not(debug_assertions))]
    let _ = (realm, expected);
}

#[test]
fn javascript_frames() {
    let mut failures = Vec::new();
    for &(name, body) in CALL_PATHS {
        let run = |body: &str| {
            let src = format!(
                "export function main(){{return +function(){{{body}}}()}} export const alive=()=>7"
            );
            let mut realm = load(&src);
            let answer = number(&mut realm, "main");
            assert_eq!(
                number(&mut realm, "alive"),
                CallOutcome::Settled(Ok(Value::Number(7.))),
                "{name}: {answer:?}"
            );
            native_depth(&realm, 1);
            answer
        };
        let deep = run(body);
        let beyond = format!(
            "try{{{}}}catch(e){{return e instanceof RangeError}}",
            body.replace("5000", "20000")
        );
        let refusal = run(&beyond);
        let want = CallOutcome::Settled(Ok(Value::Number(1.)));
        if deep != want || refusal != want {
            failures.push((name, deep, refusal));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn async_frames() {
    let src = "async function f(n){return n ? 1+await f(n-1) : 0}
               async function* g(n){return n ? 1+(await g(n-1).next()).value : 0}
               export async function main(){return await f(5000)}
               export async function generator(){return (await g(5000).next()).value}
               export async function limit(){try{await f(20000)}catch(e){return +(e instanceof RangeError)} return 0}
               export async function generatorLimit(){try{await g(20000).next()}catch(e){return +(e instanceof RangeError)} return 0}";
    let mut realm = load(src);
    for (name, answer) in [
        ("main", 5000.),
        ("generator", 5000.),
        ("limit", 1.),
        ("generatorLimit", 1.),
    ] {
        assert_eq!(
            number(&mut realm, name),
            CallOutcome::Settled(Ok(Value::Number(answer))),
            "{name}"
        );
        native_depth(&realm, 1);
    }
}

#[test]
fn the_frame_limit_throws_and_unwinds_finally() {
    let mut realm = load(
        "let entered=0,left=0;
         function f(){entered++;try{f.call(null)}finally{left++}}
         export function main(){
             try{f()}catch(e){return +(e instanceof RangeError && left===entered && entered===9998)}
             return 0
         }",
    );
    assert_eq!(
        number(&mut realm, "main"),
        CallOutcome::Settled(Ok(Value::Number(1.)))
    );
    native_depth(&realm, 1);
}

#[test]
fn a_refused_generator_resumption_keeps_the_suspended_finally() {
    let mut realm = load(
        "let closed=0,reached=false;
         function* parked(){try{yield 1; return 2}finally{closed++}}
         const g=parked(); g.next();
         function f(n){
             if(n) return f(n-1);
             reached=true;
             return g.next();
         }
         export function main(){
             try{f(9997)}catch(e){if(!(e instanceof RangeError) || !reached || closed!==0) return 0}
             return +(g.next().value===2 && closed===1)
         }",
    );
    assert_eq!(
        number(&mut realm, "main"),
        CallOutcome::Settled(Ok(Value::Number(1.)))
    );
    native_depth(&realm, 1);
}

#[test]
fn native_callback_refusal_unwinds_finally_and_keeps_the_realm_live() {
    let mut realm = load(
        "let entered=0,left=0;
         function f(){entered++;try{[1].map(f)}finally{left++}}
         export function main(){
             try{f()}catch(e){return +(e instanceof RangeError && left===entered && entered===33)}
             return 0
         }
         export const alive=()=>7",
    );
    assert_eq!(
        number(&mut realm, "main"),
        CallOutcome::Settled(Ok(Value::Number(1.)))
    );
    native_depth(&realm, 33);
    assert_eq!(
        number(&mut realm, "alive"),
        CallOutcome::Settled(Ok(Value::Number(7.)))
    );
}

/// The least stack a host gives a thread that runs a realm, and what the
/// deepest native nesting leaves of it (LLP 1189 E1).
const STACK_FLOOR: usize = 2 << 20;
const STACK_MARGIN: usize = 16 << 10;

/// Routes by which a native operation calls back into script: `f` reenters
/// itself through one until the realm refuses an entry, and the route states
/// how many entries that takes. An entry is one level of nesting, or two
/// where the operation itself takes a level before it calls `f`.
const NATIVE_ROUTES: &[(&str, &str, u32)] = &[
    // A built-in that takes a function.
    ("array callback", "[1].map(f)", 33),
    ("comparator", "[2,1].sort(f)", 33),
    ("replacement", "'a'.replace('a',f)", 33),
    ("construction", "Reflect.construct(f,[])", 33),
    ("application", "Reflect.apply(f,null,[])", 33),
    ("getter", "Reflect.get({get x(){return f()}},'x')", 33),
    ("setter", "Reflect.set({set x(v){f()}},'x',1)", 33),
    ("reviver", "JSON.parse('1',f)", 33),
    ("replacer", "JSON.stringify(1,f)", 33),
    ("serialization", "JSON.stringify({a:{toJSON:f}})", 33),
    ("grouping", "Object.groupBy([1],f)", 33),
    (
        "collection callback",
        "(f.m??=new Map([[1,1]])).forEach(f)",
        33,
    ),
    ("computed entry", "new Map().getOrInsertComputed(1,f)", 33),
    ("typed callback", "(f.t??=new Uint8Array(1)).find(f)", 33),
    ("typed comparator", "(f.u??=new Uint8Array(2)).sort(f)", 33),
    ("iterator helper", "[1].values().map(f).next()", 33),
    ("iterator callback", "[1,2].values().reduce(f)", 33),
    ("regular expression replacement", "'a'.replace(/a/,f)", 16),
    // An instruction that converts an operand.
    ("template", "`${{toString:f}}`", 33),
    ("unary plus", "+{valueOf:f}", 33),
    ("negation", "-{valueOf:f}", 33),
    ("complement", "~{valueOf:f}", 33),
    ("increment", "(()=>{let o={valueOf:f}; o++})()", 33),
    ("addition", "1+{valueOf:f}", 33),
    ("arithmetic", "2*{valueOf:f}", 33),
    ("exponent", "2**{valueOf:f}", 33),
    ("comparison", "1<{valueOf:f}", 33),
    ("equality", "1=={valueOf:f}", 33),
    ("key", "({})[{toString:f}]", 33),
    ("key test", "({toString:f}) in {}", 33),
    ("key removal", "delete ({})[{toString:f}]", 33),
    ("computed key", "({[{toString:f}]:1})", 33),
    ("instance test", "0 instanceof {[Symbol.hasInstance]:f}", 33),
    // An instruction that iterates or copies.
    ("spread", "[...{[Symbol.iterator]:f}]", 33),
    (
        "spread step",
        "[...{[Symbol.iterator](){return {next:f}}}]",
        33,
    ),
    ("argument spread", "Math.max(...{[Symbol.iterator]:f})", 33),
    ("destructuring", "const [x]={[Symbol.iterator]:f}", 33),
    (
        "iterator close",
        "const [x]={[Symbol.iterator](){return {next(){return {done:false}},return:f}}}",
        33,
    ),
    ("object spread", "({...{get x(){return f()}}})", 33),
    // A built-in that converts an argument or reads a property.
    ("conversion", "String({toString:f})", 33),
    ("number conversion", "Math.abs({valueOf:f})", 33),
    ("big integer conversion", "BigInt({valueOf:f})", 33),
    ("error message", "new Error({toString:f})", 33),
    ("date value", "new Date(0).setFullYear({valueOf:f})", 33),
    ("date construction", "new Date({valueOf:f})", 17),
    ("string argument", "'a'.padStart({valueOf:f})", 33),
    ("element text", "[{toString:f}].join()", 33),
    (
        "element locale text",
        "[{toLocaleString:f}].toLocaleString()",
        33,
    ),
    (
        "length",
        "[].includes.call({get length(){return f()}},1)",
        33,
    ),
    (
        "spreadable test",
        "[].concat({get [Symbol.isConcatSpreadable](){return f()}})",
        33,
    ),
    (
        "tag",
        "Object.prototype.toString.call({get [Symbol.toStringTag](){return f()}})",
        33,
    ),
    (
        "species",
        "Object.assign([1],{constructor:{[Symbol.species]:f}}).map(x=>x)",
        33,
    ),
    (
        "descriptor",
        "Object.defineProperty({},'x',{get value(){return f()}})",
        33,
    ),
    (
        "copied getter",
        "Object.assign({},{get x(){return f()}})",
        33,
    ),
    (
        "format operand",
        "new Intl.NumberFormat().format({valueOf:f})",
        33,
    ),
    (
        "format option",
        "new Intl.NumberFormat('en',{get style(){return f()}})",
        17,
    ),
    ("pattern protocol", "'a'.split({[Symbol.split]:f})", 33),
    ("pattern step", "/a/.test.call({exec:f},'a')", 33),
    (
        "pattern flags",
        "/a/[Symbol.replace].call({get flags(){return f()}},'a','b')",
        33,
    ),
    // A built-in that iterates its argument.
    (
        "array from an iterable",
        "Array.from({[Symbol.iterator]:f})",
        33,
    ),
    ("entries", "Object.fromEntries({[Symbol.iterator]:f})", 33),
    (
        "collection from an iterable",
        "new Map({[Symbol.iterator]:f})",
        17,
    ),
    ("iterator zip", "Iterator.zip([{[Symbol.iterator]:f}])", 33),
    // A proxy's trap, and a constructor a promise operation calls.
    ("trap", "new Proxy({},{get:f}).x", 17),
    ("membership trap", "'x' in new Proxy({},{has:f})", 17),
    ("key trap", "Reflect.ownKeys(new Proxy({},{ownKeys:f}))", 17),
    (
        "construction trap",
        "new (new Proxy(function(){},{construct:f}))()",
        33,
    ),
    (
        "promise constructor",
        "Promise.resolve.call(function(ex){f(); ex(()=>{},()=>{})},1)",
        33,
    ),
    // A unit a program links by naming it: a getter the clone's walk
    // reads, and the form `normalize` converts.
    ("clone getter", "structuredClone({get x(){return f()}})", 33),
    ("normalization form", "'a'.normalize({toString:f})", 33),
];

/// A realm with every provider linked, so a route may go through any
/// built-in.
fn linked(src: &str) -> Realm {
    let m = parse(src, Mode::Module, &Default::default()).unwrap();
    let artifact = compile_artifact(&m).unwrap();
    let program = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    let mut realm = Realm::with_builtins(limits(), Default::default(), &BigIntTypedArrays)
        .with_bigint_provider(&BigInts)
        .with_regexp(&exact_js_regexp::RegExp)
        .with_intl(&exact_js_intl::EN)
        .with_normalizer(&exact_js_normalize::Unicode18)
        .with_structured_clone(&exact_js_structured_clone::StructuredClone);
    realm.load(program).unwrap();
    realm
}

#[test]
fn the_deepest_native_nesting_fits_the_stack_floor() {
    for &(name, reenter, entries) in NATIVE_ROUTES {
        let src = format!(
            "let entered=0;
             function f(){{entered++; {reenter}; return 0}}
             export function main(){{
                 try{{f()}}catch(e){{return e instanceof RangeError ? entered : -1}}
                 return 0
             }}"
        );
        let worker = std::thread::Builder::new()
            .stack_size(STACK_FLOOR - STACK_MARGIN)
            .spawn(move || {
                let mut realm = linked(&src);
                assert_eq!(
                    number(&mut realm, "main"),
                    CallOutcome::Settled(Ok(Value::Number(entries.into()))),
                    "{name}"
                );
                native_depth(&realm, entries);
            })
            .unwrap();
        worker.join().unwrap_or_else(|_| panic!("{name}"));
    }
}

#[test]
fn suspended_calls_restore_and_fork() {
    for &(name, body) in CALL_PATHS {
        let src = format!(
            "function* f(){{yield 3; {body}}} const g=f();
                          export const park=()=>g.next().value;
                          export const resume=()=>+g.next().value"
        );
        let mut realm = load(&src);
        assert_eq!(
            number(&mut realm, "park"),
            CallOutcome::Settled(Ok(Value::Number(3.))),
            "{name}"
        );
        let saved = realm.snapshot().unwrap();
        let mut fork = Realm::fork(&saved).unwrap();
        let mut restored =
            Realm::from_checkpoint(&Realm::encode_snapshot(&saved), limits()).unwrap();
        for r in [&mut realm, &mut fork, &mut restored] {
            assert_eq!(
                number(r, "resume"),
                CallOutcome::Settled(Ok(Value::Number(1.))),
                "{name}"
            );
            native_depth(r, 1);
        }
        assert_eq!(
            Realm::encode_snapshot(&realm.snapshot().unwrap()).bytes,
            Realm::encode_snapshot(&restored.snapshot().unwrap()).bytes,
            "{name}"
        );
        assert_eq!(
            Realm::encode_snapshot(&realm.snapshot().unwrap()).bytes,
            Realm::encode_snapshot(&fork.snapshot().unwrap()).bytes,
            "{name}"
        );
    }
}

#[test]
fn awaited_frames_restore_and_fork() {
    let src = "let release;
               const pending=new Promise(resolve=>{release=resolve});
               async function f(n){return n ? 1+await f(n-1) : await pending}
               async function* g(n){return n ? 1+(await g(n-1).next()).value : await pending}
               export async function call(){return await f(32)}
               export async function generator(){return (await g(32).next()).value}
               export const settle=()=>{release(7); return 1}";
    let mut realm = load(src);
    let pending = ["call", "generator"].map(|name| {
        let CallOutcome::Pending(id) = number(&mut realm, name) else {
            panic!("{name} must await delivery")
        };
        id
    });
    let snapshot = realm.snapshot().unwrap();
    let mut fork = Realm::fork(&snapshot).unwrap();
    let mut restored =
        Realm::from_checkpoint(&Realm::encode_snapshot(&snapshot), limits()).unwrap();
    for r in [&mut realm, &mut fork, &mut restored] {
        assert_eq!(
            number(r, "settle"),
            CallOutcome::Settled(Ok(Value::Number(1.)))
        );
        let turn = r.step_task(&mut LocalHost);
        assert_eq!(turn.failed, None);
        for id in pending {
            assert!(turn
                .settled
                .iter()
                .any(|row| *row == (id, Ok(Value::Number(39.)))));
        }
    }
    let encode = |r: &Realm| Realm::encode_snapshot(&r.snapshot().unwrap()).bytes;
    assert_eq!(encode(&realm), encode(&fork));
    assert_eq!(encode(&realm), encode(&restored));
}
