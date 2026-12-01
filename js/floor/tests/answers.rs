//! Every program answers as `js/vm` answers it, under every configuration,
//! from its own initialiser and from a heap carried over from `js/vm`; a
//! block's fuel stops a run at the instruction a unit an instruction stops
//! it at; a heap limit stops it at one allocation under every form; a
//! collection at any point it may start changes no answer; and a fork is
//! the realm it was copied from.
use exact_js_floor::heap::{Status, Vm};
use exact_js_floor::value::*;
use exact_js_floor::Config;
use exact_js_syntax::Mode;
use exact_js_vm::Realm;
use exact_js_vm_api::bytecode::BytecodeArtifact;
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

const PRELUDE: &str = "const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
";
/// (name, module prelude, the body of `main`); `N` is the iteration count.
const KERNELS: &[(&str, &str, &str)] = &[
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

fn source(k: &(&str, &str, &str), n: usize) -> String {
    format!(
        "{PRELUDE}{}\nfunction main(){{{}}}\nexport {{ main }};\n",
        k.1,
        k.2.replace('N', &n.to_string())
    )
}
fn artifact(src: &str) -> BytecodeArtifact {
    let m = exact_js_syntax::parse(src, Mode::Module, &Default::default()).unwrap();
    exact_js_compile::compile_artifact(&m).unwrap()
}
/// The answer `js/vm` gives, the call made twice as a warm reading makes it.
fn reference(src: &str) -> f64 {
    let (_, p) =
        exact_js_compile::compile_and_verify::<Realm>(src, Mode::Module, &Default::default())
            .unwrap();
    let limits = Limits {
        heap_bytes: 64 << 20,
        call_fuel: 2_000_000_000,
        ..Default::default()
    };
    let mut r = Realm::new(limits, Default::default());
    r.load(p).unwrap();
    let mut answer = f64::NAN;
    for _ in 0..2 {
        match r.start_call("main", &[], &[], &Shape::Number, &mut Local) {
            CallOutcome::Settled(Ok(Value::Number(n))) => answer = n,
            e => panic!("{e:?}"),
        }
    }
    answer
}
unsafe fn realm(a: &BytecodeArtifact, config: Config) -> Box<Vm> {
    let mut vm = Vm::new(64 << 17);
    config.install(&mut vm);
    vm.load(a, config.options());
    vm.fuel = 2_000_000_000;
    vm
}
unsafe fn twice(vm: &mut Vm) -> f64 {
    let mut answer = f64::NAN;
    for _ in 0..2 {
        answer = to_f64(
            vm.run_export("main", &[])
                .unwrap_or_else(|e| panic!("{e:?}")),
        );
    }
    answer
}
fn configs() -> Vec<Config> {
    let mut out = vec![];
    for threaded in [false, true] {
        for fuel in 0..4 {
            for (mem, roots) in [(false, 0), (true, 0), (false, 1), (true, 1), (true, 2)] {
                out.push(Config {
                    fuel,
                    mem,
                    roots,
                    count: false,
                    threaded,
                });
            }
        }
    }
    out
}

/// Three forms under each dispatch agree on each kernel run briefly: a
/// run short enough for an interpreter that checks each access to memory.
#[test]
fn every_form_agrees_on_a_brief_run() {
    for k in KERNELS {
        let a = artifact(&source(k, 4));
        let mut first = None;
        for threaded in [false, true] {
            for (fuel, mem, roots) in [(0, false, 0), (2, true, 2), (1, true, 1)] {
                let config = Config {
                    fuel,
                    mem,
                    roots,
                    count: false,
                    threaded,
                };
                // SAFETY: each realm is used on this thread alone.
                let got = unsafe { twice(&mut realm(&a, config)) };
                assert_eq!(*first.get_or_insert(got), got, "{} under {config:?}", k.0);
            }
        }
    }
}

#[test]
fn every_kernel_answers_as_the_vm_does() {
    for k in KERNELS {
        let src = source(k, 3000);
        let expected = reference(&src);
        let a = artifact(&src);
        for config in configs() {
            // SAFETY: each realm is used on this thread alone.
            let got = unsafe { twice(&mut realm(&a, config)) };
            assert_eq!(got, expected, "{} under {config:?}", k.0);
        }
    }
}

#[test]
fn a_collection_at_any_start_changes_no_answer() {
    for k in KERNELS {
        let src = source(k, 3000);
        let expected = reference(&src);
        let a = artifact(&src);
        for roots in [1, 2] {
            for threaded in [false, true] {
                let config = Config {
                    fuel: 0,
                    mem: true,
                    roots,
                    count: false,
                    threaded,
                };
                // SAFETY: each realm is used on this thread alone.
                unsafe {
                    let mut vm = realm(&a, config);
                    vm.stress_words = 24;
                    exact_js_floor::gc::set_limit(&mut vm);
                    assert_eq!(twice(&mut vm), expected, "{} under {config:?}", k.0);
                    if matches!(k.0, "object" | "array" | "new" | "cell" | "grow") {
                        assert!(vm.collections > 100, "{}: {}", k.0, vm.collections);
                    }
                }
            }
        }
    }
}

#[test]
fn block_fuel_stops_where_a_unit_an_instruction_stops() {
    for k in KERNELS {
        let src = source(k, 12);
        let a = artifact(&src);
        let each = Config {
            fuel: 1,
            ..Default::default()
        };
        let block = Config {
            fuel: 2,
            ..Default::default()
        };
        // SAFETY: each realm is used on this thread alone.
        unsafe {
            // The whole call's fuel, the same under both rules.
            let mut spent = [0i64; 2];
            for (i, config) in [each, block].into_iter().enumerate() {
                let mut vm = realm(&a, config);
                vm.run_export("main", &[]).unwrap();
                vm.fuel = 1 << 40;
                vm.run_export("main", &[]).unwrap();
                spent[i] = (1 << 40) - vm.fuel;
            }
            assert_eq!(spent[0], spent[1], "{}", k.0);
            // One realm under each rule takes every limit in turn, so each
            // run begins from what the cuts before it left.
            let mut realms = [realm(&a, each), realm(&a, block)];
            for vm in &mut realms {
                vm.run_export("main", &[]).unwrap();
            }
            for limit in (0..spent[0]).step_by(1 + spent[0] as usize / 300) {
                let mut sites = vec![];
                for vm in &mut realms {
                    vm.fuel = limit;
                    let out = vm.run_export("main", &[]);
                    assert_eq!(out.unwrap_err().0, Status::Fuel, "{} at {limit}", k.0);
                    sites.push(vm.stop_site());
                }
                assert_eq!(sites[0], sites[1], "{} at {limit}", k.0);
            }
        }
    }
}

#[test]
fn a_fork_is_the_realm_it_was_copied_from() {
    for k in KERNELS {
        let src = source(k, 500);
        let a = artifact(&src);
        let config = Config {
            fuel: 2,
            mem: true,
            roots: 2,
            count: false,
            threaded: true,
        };
        // SAFETY: each realm is used on this thread alone.
        unsafe {
            let mut vm = realm(&a, config);
            let first = to_f64(vm.run_export("main", &[]).unwrap());
            let mut fork = vm.fork(&a, config.options());
            config.install(&mut fork);
            assert_eq!(fork.image(), vm.image(), "{}", k.0);
            for realm in [&mut vm, &mut fork] {
                realm.fuel = 1 << 40;
            }
            let (x, y) = (
                to_f64(vm.run_export("main", &[]).unwrap()),
                to_f64(fork.run_export("main", &[]).unwrap()),
            );
            assert_eq!((x, y), (first, first), "{}", k.0);
            assert_eq!(vm.fuel, fork.fuel, "{}", k.0);
            assert_eq!(fork.image(), vm.image(), "{}", k.0);
        }
    }
}

/// Programs whose state `js/vm` builds: its built-ins stay behind, and the
/// calls run on the carried heap.
const CARRIED: &[(&str, &str)] = &[
    (
        "const sum=function(){let s=0;for(let i=0;i<arguments.length;i++)s+=arguments[i];return s};
         const o=Object.freeze({a:1,get b(){return this.a+1}});const xs=[1,2,3].map(x=>x*2);",
        "let s=0;for(let i=0;i<N;i++){s+=sum(...xs,i)+sum.apply(null,[o.b,i&1])+sum.call(null,o.a)}return s",
    ),
    (
        "function* g(n){for(let i=0;i<n;i++)yield i*2;return 7}
         const table={};for(const k of ['x','y','z'])table[k]=k.length;",
        "let s=0;for(let i=0;i<N;i++){const it=g(3);let r=it.next();while(!r.done){s+=r.value;r=it.next()}s+=r.value+table.y}return s",
    ),
    (
        "class A{constructor(v){this.v=v}get twice(){return this.v*2}}
         const as=[new A(1),new A(2)];const kinds=[{k:1},{k:2,j:0},{j:0,k:3},{i:0,j:0,k:4}];",
        "let s=0;for(let i=0;i<N;i++){s+=as[i&1].twice+kinds[i&3].k+(kinds[i&3].i===undefined?1:0);kinds[i&3].k=(i&3)+1}return s",
    ),
    (
        "class Wrap{#value;constructor(v){this.#value=v}get(){return this.#value}}
         class Base{a=1;b;constructor(x){this.b=x}}
         class Mid extends Base{c=3;constructor(x){super(x);this.d=4}}
         class Leaf extends Mid{}
         function* inner(i){const x=yield new Wrap(i);return x+1}
         function* outer(i){const y=yield* inner(i);return y*2}
         const nan=0/0;const m=new Map();m.set('k',1);m.set(nan,2);m.set(nan,3);
         const w=new WeakMap();const key={};w.set(key,5);",
        "let r=0;for(let i=0;i<N;i++){const it=outer(i);const a=it.next();const b=it.next(a.value.get());
         const e=new Leaf(i);const stack=[];stack.push(e);stack.push(a.value);
         r=(r+b.value+e.a+e.b+e.c+e.d+(m.has('k')?1:0)+m.get(nan)+m.size+w.get(key)+stack.pop().get()+stack.length)|0}return r",
    ),
    (
        "const used=[JSON,Math,Object];const o={toString(){return 'T'}};
         const text=(i)=>JSON.stringify({a:i,b:[i,'x\\n',null],c:{}},null,2)+(1e21+i)+','+1e-7+','+(i+0.5)+o;
         const keys=()=>Object.keys({b:1,2:0,a:2,1:3});",
        "let r=0;for(let i=0;i<N;i++){const a=[1,2,3,4,5,6];const sp=a.splice(1,2,9,8,7);const s=text(i);
         r=(r+sp.length+a.slice(-2)[0]+a.shift()+a.unshift(4,3)+a.indexOf(9)+a.concat([1],2).length+(a.includes(8)?1:0)
         +s.length+s.charCodeAt(i%s.length)+Math.floor(i/3)+Math.max(i,5)+keys().length+(keys()[0]==='1'?7:0))|0}return r",
    ),
];

#[test]
fn a_carried_heap_answers_as_the_vm_does() {
    let programs = KERNELS
        .iter()
        .map(|k| source(k, 300))
        .chain(CARRIED.iter().map(|k| source(&("", k.0, k.1), 300)));
    for src in programs {
        let (_, p) =
            exact_js_compile::compile_and_verify::<Realm>(&src, Mode::Module, &Default::default())
                .unwrap();
        let limits = Limits {
            heap_bytes: 64 << 20,
            call_fuel: 2_000_000_000,
            ..Default::default()
        };
        let mut r = Realm::new(limits, Default::default());
        r.load(p).unwrap();
        match r.start_call("__init__", &[], &[], &Shape::Unit, &mut Local) {
            CallOutcome::Settled(Ok(Value::Unit)) => {}
            e => panic!("{e:?}"),
        }
        let heap = r.carry();
        let mut expected = f64::NAN;
        for _ in 0..2 {
            match r.start_call("main", &[], &[], &Shape::Number, &mut Local) {
                CallOutcome::Settled(Ok(Value::Number(n))) => expected = n,
                e => panic!("{e:?}"),
            }
        }
        let a = artifact(&src);
        for threaded in [false, true] {
            for (fuel, mem, roots) in [(0, false, 0), (2, true, 2), (1, true, 1)] {
                let config = Config {
                    fuel,
                    mem,
                    roots,
                    count: false,
                    threaded,
                };
                // SAFETY: each realm is used on this thread alone.
                unsafe {
                    let mut vm = realm(&a, config);
                    vm.adopt(&heap);
                    if roots != 0 {
                        // A collection every few words allocated.
                        vm.stress_words = 24;
                        exact_js_floor::gc::set_limit(&mut vm);
                    }
                    assert_eq!(twice(&mut vm), expected, "{src} under {config:?}");
                    // A fork of a carried realm answers as it does.
                    let mut fork = vm.fork(&a, config.options());
                    config.install(&mut fork);
                    fork.fuel = 2_000_000_000;
                    assert_eq!(twice(&mut fork), expected, "a fork of {src}");
                }
            }
        }
    }
}

#[test]
fn a_heap_limit_stops_at_one_allocation_under_every_form() {
    let k = KERNELS.iter().find(|k| k.0 == "grow").unwrap();
    let a = artifact(&source(k, 5000));
    for roots in [1, 2] {
        let mut stops = vec![];
        for threaded in [false, true] {
            for fuel in 0..4 {
                let config = Config {
                    fuel,
                    mem: true,
                    roots,
                    count: false,
                    threaded,
                };
                // SAFETY: each realm is used on this thread alone.
                unsafe {
                    let mut vm = realm(&a, config);
                    vm.budget_words = 6000;
                    exact_js_floor::gc::set_limit(&mut vm);
                    let out = vm.run_export("main", &[]);
                    assert_eq!(out.unwrap_err().0, Status::Heap, "{config:?}");
                    stops.push((vm.stop_site(), vm.collections, vm.live_words));
                }
            }
        }
        assert!(stops.iter().all(|s| *s == stops[0]), "{stops:?}");
    }
}
