//! The per-kind microbenchmarks: one million of one call or one allocation in
//! a loop, the same body for every engine, with a checked answer. Each callee
//! is read from an array at module level, so no engine's optimiser can see
//! which function a call reaches, and each result is stored in a module
//! binding, so none is unused.

/// Iterations of each loop.
pub(crate) const N: u64 = 1_000_000;

/// (name, module prelude, loop body, answer). The loop is
/// `for (let i = 0; i < N; i++) { body }` in `main`, which answers `s`.
pub(crate) const MICRO: &[(&str, &str, &str, u64)] = &[
    ("loop", "", "sink=i;s++", N),
    (
        "call-closure0",
        "const f=opaque(function(){return 1});",
        "sink=f();s++",
        N,
    ),
    (
        "call-closure1",
        "const f=opaque(function(a){return a});",
        "sink=f(1);s++",
        N,
    ),
    (
        "call-closure3",
        "const f=opaque(function(a,b,c){return c});",
        "sink=f(0,0,1);s++",
        N,
    ),
    (
        "call-closure8",
        "const f=opaque(function(a,b,c,d,e,g,h,j){return j});",
        "sink=f(0,0,0,0,0,0,0,1);s++",
        N,
    ),
    (
        "call-method",
        "class C{m(){return 1}} const o=opaque(new C());",
        "sink=o.m();s++",
        N,
    ),
    (
        "call-bound",
        "const f=opaque(function(a){return a}.bind(null,1));",
        "sink=f();s++",
        N,
    ),
    (
        "call-native",
        "const f=opaque(Math.abs);",
        "sink=f(-1);s++",
        N,
    ),
    (
        "call-getter",
        "const o=opaque({get g(){return 1}});",
        "sink=o.g;s++",
        N,
    ),
    (
        "call-new",
        "class C{constructor(){}} const K=opaque(C);",
        "sink=new K();s++",
        N,
    ),
    (
        "call-generator-next",
        "const it=opaque(function*(){for(;;)yield 1})();",
        "sink=it.next().value;s++",
        N,
    ),
    (
        "call-apply",
        "const f=opaque(function(a,b,c){return c}); const args=[0,0,1];",
        "sink=f.apply(null,args);s++",
        N,
    ),
    (
        "call-spread",
        "const f=opaque(function(a,b,c){return c}); const args=[0,0,1];",
        "sink=f(...args);s++",
        N,
    ),
    (
        "store-computed-key",
        "const ring=opaque([0,0,0,0,0,0,0,0]);",
        "ring[i&7]=i;sink=i;s++",
        N,
    ),
    ("alloc-object0", "", "sink={};s++", N),
    ("alloc-object1", "", "sink={a:i};s++", N),
    ("alloc-object4", "", "sink={a:i,b:1,c:2,d:3};s++", N),
    (
        "alloc-object16",
        "",
        "sink={a:i,b:1,c:2,d:3,e:4,f:5,g:6,h:7,j:8,k:9,l:10,m:11,n:12,o:13,p:14,q:15};s++",
        N,
    ),
    ("alloc-array0", "", "sink=[];s++", N),
    ("alloc-array4", "", "sink=[i,1,2,3];s++", N),
    ("alloc-array64", "", ARRAY64, N),
    ("alloc-closure", "", "sink=()=>i;s++", N),
    (
        "alloc-concat",
        "const parts=opaque(['ab','cd','ef','gh']);",
        "sink=parts[i&3]+parts[(i+1)&3];s++",
        N,
    ),
    (
        "alloc-bound",
        "const f=opaque(function(a){return a});",
        "sink=f.bind(null,i);s++",
        N,
    ),
    (
        "alloc-iterator-result",
        "const xs=opaque(new Array(1000).fill(1)); let it=xs.values();",
        "let r=it.next();if(r.done){it=xs.values();r=it.next()}sink=r;s++",
        N,
    ),
    (
        "alloc-generator",
        "const g=opaque(function*(){yield 1});",
        "sink=g();s++",
        N,
    ),
    (
        "alloc-promise",
        "const P=opaque(Promise);",
        "sink=P.resolve(i);s++",
        N,
    ),
];

const ARRAY64: &str = "sink=[i,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,49,50,51,52,53,54,55,56,57,58,59,60,61,62,63];s++";

/// The body of one microbenchmark.
pub(crate) fn body(prelude: &str, step: &str) -> String {
    format!(
        "let sink;
const opaqueCells=[];
function opaque(x){{opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}}
{prelude}
function main(){{let s=0;for(let i=0;i<{N};i++){{{step}}}return s}}
"
    )
}

/// The checked answer of a job named `m-<name>`.
pub(crate) fn answer(job: &str) -> Option<u64> {
    let name = job.strip_prefix("m-")?;
    MICRO.iter().find(|m| m.0 == name).map(|m| m.3)
}
