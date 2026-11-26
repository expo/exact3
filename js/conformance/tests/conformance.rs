#![forbid(unsafe_code)]
use exact_js_conformance::{Case, Expect, Report};
use Expect::{Async, Parse, Runtime, Truth};

#[test]
fn seeded_es2024_core_directories() {
    let dirs: &[(&str, &[(Expect<'_>, &str)])] = &[
        (
            "language/expressions",
            &[
                (Truth, "return 1+2*3===7"),
                (Truth, "return (1<<3 | 2)===10"),
                (Truth, "return null??true"),
                (Truth, "let n=0; false && ++n; true || ++n; return n===0"),
                (Truth, "return 2=='2' && 2!=='2'"),
                (Truth, "return (16>>>2)===4"),
            ],
        ),
        (
            "language/statements",
            &[
                (Truth, "let x=0;do{x++}while(x<3);return x===3"),
                (Truth, "let s=0;for(let i=1;i<=4;i++)s+=i;return s===10"),
                (Truth, "let x=0;outer:for(let i=0;i<4;i++){for(let j=0;j<4;j++){x++;if(j===1)continue outer}}return x===8"),
                (Truth, "let x=0;while(true){if(++x===2)break}return x===2"),
                (Truth, "let s='';for(const v of 'a😀')s+=v.length;return s==='12'"),
            ],
        ),
        (
            "language/closures",
            &[
                (Truth, "let x=1;const f=()=>++x;return f()===2 && f()===3"),
                (Truth, "let a=[];for(let i=0;i<3;i++)a.push(()=>i);return a[0]()===0 && a[2]()===2"),
                (Truth, "function make(x){return y=>x+y}return make(4)(5)===9"),
                (Truth, "const o={x:7,f(){return ()=>this.x}};return o.f()()===7"),
                (Truth, "const f=function fact(x){return x?x*fact(x-1):1};return f(5)===120"),
            ],
        ),
        (
            "language/classes",
            &[
                (Truth, "class A{constructor(n){this.n=n}}return new A(3).n===3"),
                (Truth, "class A{get x(){return 9}}return new A().x===9"),
                (Truth, "class A{} class B extends A{} return new B() instanceof A"),
                (Truth, "class A{constructor(n){this.x=n}}class B extends A{constructor(){super(4)}}return new B().x===4"),
            ],
        ),
        (
            "language/destructuring",
            &[
                (Truth, "let [x,,z]=[3,4,5];return x+z===8"),
                (Truth, "const {x:y}={x:7};return y===7"),
                (Truth, "const {x=9}={};return x===9"),
                (Truth, "const {a:[x]}={a:[4]};return x===4"),
            ],
        ),
        (
            "language/exceptions",
            &[
                (Truth, "let x=0;try{throw 5}catch(e){x=e}finally{x++}return x===6"),
                (Truth, "function f(){try{return 4}finally{return 2}}return f()===2"),
                (Truth, "let c={};return new TypeError('bad',{cause:c}).cause===c"),
                (Runtime("RangeError"), "throw new RangeError('bad')"),
            ],
        ),
        (
            "built-ins/Object",
            &[
                (Truth, "return Object.is(NaN,NaN) && !Object.is(0,-0)"),
                (Truth, "let p={x:3};return Object.create(p).x===3"),
                (Truth, "let x={a:1,b:2};delete x.a;return Object.keys(x).join() === 'b'"),
                (Truth, "let x=Object.assign({a:1},{a:2});return x.a===2"),
                (Runtime("TypeError"), "const x=Object.freeze({n:1});x.n=2"),
            ],
        ),
        (
            "built-ins/Array",
            &[
                (Truth, "return [1,2,3].filter(x=>x%2).join(',')==='1,3'"),
                (Truth, "return [1,2,3].reduce((a,b)=>a+b,0)===6"),
                (Truth, "return ! (1 in [1,,3].map(x=>x*2))"),
                (Truth, "return [10,2,5].sort((a,b)=>a-b).join() === '2,5,10'"),
                (Truth, "return [NaN].includes(NaN) && [NaN].indexOf(NaN)===-1"),
            ],
        ),
        (
            "built-ins/String",
            &[
                (Truth, "return '😀'.length===2 && '😀'.codePointAt(0)===128512"),
                (Truth, "return '  train  '.trim()==='train'"),
                (Truth, "return 'abc'.slice(-2)==='bc'"),
                (Truth, "return 'ab'.repeat(3)==='ababab'"),
                (Truth, "return 'x:y'.split(':')[1]==='y'"),
            ],
        ),
        (
            "built-ins/Number",
            &[
                (Truth, "return Number.isNaN(NaN) && !Number.isNaN('bad')"),
                (Truth, "return Number.isSafeInteger(9007199254740991) && !Number.isSafeInteger(9007199254740992)"),
                (Truth, "return Number.parseInt('ff',16)===255"),
                (Truth, "return (10.25).toFixed(1)==='10.3'"),
            ],
        ),
        (
            "built-ins/Math",
            &[
                (Truth, "return Math.imul(0xffffffff,5)===-5"),
                (Truth, "return Math.clz32(1)===31"),
                (Truth, "return Math.hypot(3,4)===5"),
                (Truth, "return Math.floor(-1.5)===-2 && Math.trunc(-1.5)===-1"),
            ],
        ),
        (
            "built-ins/JSON",
            &[
                (Truth, r#"return JSON.parse('{"x":[3]}').x[0]===3"#),
                (Truth, "return JSON.stringify([undefined,NaN])==='[null,null]'"),
                (Truth, r#"return JSON.stringify({b:1,a:2})==='{"b":1,"a":2}'"#),
                (Runtime("SyntaxError"), "JSON.parse('[1,]')"),
            ],
        ),
        (
            "built-ins/Map",
            &[
                (Truth, "let m=new Map();let x={};m.set(x,3);return m.get(x)===3 && !m.has({})"),
                (Truth, "let m=new Map([[1,2]]);m.set(1,5);return m.size===1 && m.get(1)===5"),
                (Truth, "let m=new Map([[1,3],[2,4]]);m.delete(1);return m.keys().next().value===2"),
                (Truth, "let m=new Map();m.set(NaN,1);return m.has(NaN)"),
            ],
        ),
        (
            "built-ins/Set",
            &[
                (Truth, "return new Set([1,2,1]).size===2"),
                (Truth, "let s=new Set();return s.add('a')===s && s.has('a')"),
                (Truth, "let s=new Set([1]);return s.delete(1) && !s.delete(1)"),
                (Truth, "let s=new Set([1]);s.clear();return s.size===0"),
            ],
        ),
        (
            "built-ins/WeakMap",
            &[
                (Truth, "let m=new WeakMap(),x={};m.set(x,0);return m.has(x) && m.get(x)===0"),
                (Truth, "let m=new WeakMap(),x={};m.set(x,3);return m.delete(x) && m.get(x)===undefined"),
                (Runtime("TypeError"), "new WeakMap().set(2,3)"),
                (Truth, "let s=Symbol('local'),m=new WeakMap();m.set(s,9);return m.get(s)===9"),
            ],
        ),
        (
            "built-ins/Promise",
            &[
                (Async, "Promise.resolve(3).then(x=>$DONE(x===3?undefined:'value'))"),
                (Async, "Promise.reject(4).catch(x=>$DONE(x===4?undefined:'reason'))"),
                (Async, "Promise.all([1,Promise.resolve(2)]).then(a=>$DONE(a.join()==='1,2'?undefined:'order'))"),
                (Async, "let s='';queueMicrotask(()=>{s+='a'});Promise.resolve().then(()=>{s+='b'}).finally(()=>$DONE(s==='ab'?undefined:'order'))"),
            ],
        ),
        (
            "built-ins/TypedArray",
            &[
                (Truth, "const a=new Uint8Array(2);a[0]=257;return a[0]===1 && a[1]===0"),
                (Truth, "let a=new Int8Array([255]);return a[0]===-1"),
                (Truth, "let a=new Uint16Array(4);return a.byteLength===8"),
                (Truth, "let a=new Uint8Array([1,2,3]);a.subarray(1)[0]=8;return a[1]===8"),
            ],
        ),
        (
            "built-ins/DataView",
            &[
                (Truth, "const v=new DataView(new ArrayBuffer(8));v.setUint32(0,0x01020304);return v.getUint8(0)===1"),
                (Truth, "const v=new DataView(new ArrayBuffer(8));v.setInt32(0,-8,true);return v.getInt32(0,true)===-8"),
                (Truth, "return new DataView(new ArrayBuffer(8),2,4).byteOffset===2"),
                (Runtime("RangeError"), "new DataView(new ArrayBuffer(2)).getUint32(0)"),
            ],
        ),
        (
            "profile/e6-strict-and-eval",
            &[
                (Parse("e6.with-statement"), "with({}){}"),
                (Parse("e6.computed-dynamic-import"), "import(x)"),
                (Parse("e6.syntax"), "function f(x,x){}"),
                (Runtime("EvalError"), "eval('1')"),
                (Runtime("EvalError"), "new Function('return 1')"),
            ],
        ),
    ];
    let mut report = Report::default();
    for &(directory, cases) in dirs {
        for &(expect, body) in cases {
            report.run(directory, Case { body, expect });
        }
    }
    println!("{report}");
    assert!(
        report.passed() >= 80 && report.failures.is_empty(),
        "{report}"
    );
}

#[test]
fn seeded_harness_refuses_wrong_outcomes() {
    for (expect, body) in [
        (Truth, "return false"),
        (Async, "Promise.resolve(1)"),
        (Async, "$DONE();$DONE()"),
        (Async, "$DONE('error')"),
        (Runtime("TypeError"), "throw new RangeError()"),
        (Parse("e6.with-statement"), "export const x=1"),
    ] {
        assert!(Case { expect, body }.run().is_err(), "{body}");
    }
}
