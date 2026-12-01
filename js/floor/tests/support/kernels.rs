//! The kernels: one operation in a loop, each with a checked answer.
pub const PRELUDE: &str = "const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
";
/// (name, module prelude, the body of `main`); `N` is the iteration count.
pub const KERNELS: &[(&str, &str, &str)] = &[
    ("loop", "", "let s=0;for(let i=0;i<N;i++){s+=i&1}return s"),
    ("add", "", "let s=0;for(let i=0;i<N;i++){s+=i}return s"),
    ("arith", "", "let s=0;for(let i=1;i<N;i++){s+=(i*3-i/2)%7+(i<<2)-(i>>1)+(i^5)+(i|3)}return s"),
    ("call0", "const f=opaque(function(){return 1});", "let s=0;for(let i=0;i<N;i++){s+=f()}return s"),
    ("call1", "const f=opaque(function(a){return a});", "let s=0;for(let i=0;i<N;i++){s+=f(i&1)}return s"),
    ("call3", "const f=opaque(function(a,b,c){return c});", "let s=0;for(let i=0;i<N;i++){s+=f(0,0,i&1)}return s"),
    (
        "call8",
        "const f=opaque(function(a,b,c,d,e,g,h,j){return j});",
        "let s=0;for(let i=0;i<N;i++){s+=f(0,0,0,0,0,0,0,i&1)}return s",
    ),
    ("fewer", "const f=opaque(function(a,b,c){return c===undefined?1:2});", "let s=0;for(let i=0;i<N;i++){s+=f(i)}return s"),
    ("method", "class C{m(){return 1}} const o=opaque(new C());", "let s=0;for(let i=0;i<N;i++){s+=o.m()}return s"),
    ("new", "class C{constructor(v){this.v=v}} const K=opaque(C);", "let s=0;for(let i=0;i<N;i++){s+=new K(i&1).v}return s"),
    ("typeof", "const o=opaque({});", "let s=0;const q=o;for(let i=0;i<N;i++){if(typeof q==='object')s+=1}return s"),
    ("read", "const o=opaque({a:1});", "let s=0;const q=o;for(let i=0;i<N;i++){s+=q.a}return s"),
    (
        "read3",
        "const os=opaque([{a:1,b:0},{a:1,b:0},{a:1,b:0}]);",
        "let s=0;for(let i=0;i<N;i++){s+=os[i%3].a}return s",
    ),
    (
        "write",
        "const os=opaque([{a:0,b:0},{a:0,b:0},{a:0,b:0}]);",
        "let s=0;for(let i=0;i<N;i++){const o=os[i%3];o.a=i&1;s+=o.a}return s",
    ),
    ("element", "const ring=opaque([0,0,0,0,0,0,0,0]);", "let s=0;for(let i=0;i<N;i++){ring[i&7]=i&1;s+=ring[i&7]}return s"),
    ("closure", "function mk(k){return function(){return k}} const f=opaque(mk(1));", "let s=0;for(let i=0;i<N;i++){s+=f()}return s"),
    ("object", "let last=null;", "let s=0;for(let i=0;i<N;i++){const o={a:i&1,b:1,c:2,d:3};if(o!==last)s+=o.a+o.d-3;last=o}return s"),
    ("array", "let last=null;", "let s=0;for(let i=0;i<N;i++){const a=[i&1,2,3,4];if(a!==last)s+=a[0]+a.length-4;last=a}return s"),
    ("cell", "", "let s=0;for(let i=0;i<N;i++){let k=i&1;const g=function(){return k};s+=g()}return s"),
    ("grow", "", "const a=[];for(let i=0;i<N;i++){a.push({v:i})}let s=0;for(let i=0;i<N;i++){s+=a[i].v}return s"),
    (
        "loose",
        "const o=opaque({a:1});let q=null;",
        "let s=0;for(let i=0;i<N;i++){if(o==null)s+=1;if(q==null)s+=2;if(o!=null)s+=4;if(i==3)s+=8;s+=(-i)>>>28;s+=-(i&3)}return s",
    ),
    (
        "poly",
        "const os=opaque([{a:1},{a:1,b:2},{b:2,a:1},{c:3,a:1,d:4},{c:1}]);",
        "let s=0;for(let i=0;i<N;i++){const o=os[i%5];const v=o.a;if(v!==undefined){o.a=v+0;s+=o.a}else{s+=o.c}if(o.d===undefined)s+=1}return s",
    ),
    (
        "gen",
        "function* g(n){let s=0;for(let i=0;i<n;i++){const x=yield i;s+=x}return s}",
        "const it=g(N);let t=0;let r=it.next();while(!r.done){t+=r.value;r=it.next(2)}return t+r.value",
    ),
    ("text", "", "let s='';for(let i=0;i<50;i++){s=s+'ab'}return s.length+(s==='abab'?1:0)"),
    ("catch", "function t(i){if(i&1)throw i;return 1}", "let s=0;for(let i=0;i<N;i++){try{s+=t(i)}catch(e){s+=e}}return s"),
    // An instruction that raises in the middle of a block.
    ("raise", "const none=opaque(null);", "let s=0;for(let i=0;i<N;i++){try{s+=1;s+=none.x;s+=100}catch(e){s+=2}}return s"),
];

pub fn source(k: &(&str, &str, &str), n: usize) -> String {
    format!(
        "{PRELUDE}{}\nfunction main(){{{}}}\nexport {{ main }};\n",
        k.1,
        k.2.replace('N', &n.to_string())
    )
}
