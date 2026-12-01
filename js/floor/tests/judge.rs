//! The judge's readings: the drawn programs of the VM's own differential,
//! live, forked and restored, and every kernel the floor runs, each at
//! every fuel budget and around each side's least heap limit. Each test
//! prints its tally; the floor's answers must agree wherever both run.
#[allow(dead_code)]
#[path = "../../vm/src/loop_cases.rs"]
mod cases;
#[allow(dead_code)]
mod support;
use exact_js_floor::value::to_f64;
use support::*;

fn print(what: &str, t: &Tally) {
    eprintln!(
        "{what}: calls {} answers {} fuel {} left-out {} | cuts {}/{} | thresholds {} | heap {}/{} | first {:?}",
        t.calls,
        t.answers,
        t.fuel,
        t.left_out,
        t.cuts_agree,
        t.cuts,
        t.thresholds,
        t.heap_agree,
        t.heap_points,
        t.first
    );
}

/// Every answer the floor gives is `js/vm`'s: a difference other than a
/// fuel refusal or a heap refusal is a fault.
fn agrees(t: &Tally) -> bool {
    t.answers == t.calls && t.heap_agree == t.heap_points
}

#[test]
fn drawn_programs_live_forked_and_restored() {
    let p = Program::new(&format!(
        "{}\nexport function probe(i,n,r){{return main(i,n,{{x:5}},r)}}",
        cases::SOURCE
    ));
    let mut rng = cases::Rng(1);
    let mut total = Tally::default();
    let mut drawn = 0;
    while drawn < 24 {
        let case = cases::generate(&mut rng);
        if case.assembled {
            continue;
        }
        drawn += 1;
        let boundary = match case.boundary.0 {
            cases::Boundary::Fork => Boundary::Fork,
            cases::Boundary::Restore => Boundary::Restore,
            _ => Boundary::None,
        };
        let calls = case
            .calls
            .iter()
            .map(|&(s, n)| ("probe", vec![s as i32, n as i32, i32::from(case.record)]))
            .collect();
        let t = judge(
            &p,
            &Case {
                calls,
                boundary: (boundary, case.boundary.1),
            },
            None,
            64,
        );
        if t.answers != t.calls || t.heap_agree != t.heap_points {
            print(&format!("{:?}", case.calls), &t);
        }
        total.add(&t);
    }
    print("drawn", &total);
    assert!(total.calls > 0);
    assert!(agrees(&total), "{total:?}");
}

#[test]
fn every_kernel_the_floor_runs() {
    let mut total = Tally::default();
    for k in kernels::KERNELS {
        let p = Program::new(&kernels::source(k, 6));
        let case = Case {
            calls: vec![("main", vec![]), ("main", vec![])],
            boundary: (Boundary::Fork, 0),
        };
        let t = judge(&p, &case, None, 400);
        print(k.0, &t);
        total.add(&t);
    }
    print("kernels", &total);
}

#[test]
fn a_restored_realm_continues_alike() {
    let p = Program::new(
        "let n=0;const kept=[];export function main(k){n+=k;kept.push({v:n});return n+kept.length}",
    );
    let calls = vec![("main", vec![2]), ("main", vec![3]), ("main", vec![4])];
    for boundary in [Boundary::None, Boundary::Fork, Boundary::Restore] {
        let t = judge(
            &p,
            &Case {
                calls: calls.clone(),
                boundary: (boundary, 0),
            },
            None,
            200,
        );
        print(&format!("{boundary:?}"), &t);
        assert!(agrees(&t), "{t:?}");
        assert_eq!(t.calls, 3);
    }
}

/// A read site that has seen several shapes reads a fresh function's
/// `length`: the function's own properties are made before the site
/// records the shape it answers for, so a later bare function never
/// matches an entry made for one with properties.
#[test]
fn a_site_of_many_shapes_reads_fresh_functions() {
    let p = Program::new(
        "function read(x){return x.length}\
         export function main(){let s=read([1])+read('ab')+read({length:3})+read({a:1,length:4});\
         for(let i=0;i<50;i++){const f=function(a,b){};s+=read(f)}return s}",
    );
    let case = Case {
        calls: vec![("main", vec![]), ("main", vec![])],
        boundary: (Boundary::Fork, 0),
    };
    let t = judge(&p, &case, None, 100);
    print("fresh functions", &t);
    assert!(agrees(&t), "{t:?}");
}

/// At every call boundary of each kernel and of a program that keeps state,
/// a realm read from its image is the realm a fork makes, word for word,
/// and its next calls answer, spend and hold what a fresh run's do.
#[test]
fn a_restore_is_a_fork_and_a_fresh_run_at_every_boundary() {
    use exact_js_floor::heap::Vm;
    let mut programs: Vec<Program> = kernels::KERNELS
        .iter()
        .map(|k| Program::new(&kernels::source(k, 6)))
        .collect();
    programs.push(Program::new(
        "let n=0;const kept=new Map();export function main(){n+=1;kept.set(n,{v:[n,String(n)]});\
         let s=0;for(const [k,v] of kept)s+=k+v.v[0];return s+Symbol.for('k').toString().length}",
    ));
    let mut boundaries = 0;
    for p in &programs {
        // SAFETY: each realm is local to this test.
        unsafe {
            let fresh = |calls: usize| {
                let mut r = p.floor();
                let mut out = vec![];
                for _ in 0..calls {
                    r.fuel = 1 << 40;
                    let v = r.run_export("main", &[]).map(|v| to_f64(v).to_bits());
                    out.push((v.map_err(|e| e.0), (1i64 << 40) - r.fuel));
                }
                out
            };
            let want = fresh(4);
            for at in 0..3 {
                let mut r = p.floor();
                for _ in 0..=at {
                    r.fuel = 1 << 40;
                    let _ = r.run_export("main", &[]);
                }
                let image = r.write_image();
                let mut restored =
                    Vm::read_image(&image, r.arena_words, &p.artifact, config().options());
                let mut forked = r.fork(&p.artifact, config().options());
                config().install(&mut restored);
                config().install(&mut forked);
                assert_eq!(
                    restored.image(),
                    forked.image(),
                    "the restored realm is the fork"
                );
                for (k, realm) in [&mut restored, &mut forked].into_iter().enumerate() {
                    for want in &want[at + 1..] {
                        realm.fuel = 1 << 40;
                        let v = realm.run_export("main", &[]).map(|v| to_f64(v).to_bits());
                        let got = (v.map_err(|e| e.0), (1i64 << 40) - realm.fuel);
                        assert_eq!(&got, want, "{} after boundary {at}", ["restore", "fork"][k]);
                    }
                }
                boundaries += 1;
            }
        }
    }
    eprintln!("boundaries {boundaries}: restored = forked = fresh in answer and fuel");
}

/// The classes of Test262 files where the floor once answered otherwise
/// than `js/vm`, drawn as programs: each answer is a number the two must
/// agree on at every budget, so a class that returns fails here first.
#[test]
fn the_classes_that_differed_drawn() {
    const PROGRAMS: &[&str] = &[
        // A generator not yet started: `return` and `throw` end it without
        // running its body.
        "export function main(i){let n=0;function* g(){n+=1;yield 1}const it=g();let r=0;\
         if(i%2){r=it.return(i).value}else{try{it.throw(i)}catch(e){r=e}}\
         return n*1000+r+(it.next().done?1:0)}",
        // Array methods over array-likes, with arguments converted.
        "export function main(i){const o={length:i%5+2,0:3,1:i,2:NaN};let s=0;\
         Array.prototype.forEach.call(o,function(x,k){s+=k*this.m},{m:2});\
         s+=Array.prototype.indexOf.call(o,i,String(-(i%3)))*10;\
         s+=[1,NaN,3].includes(NaN)?100:0;s+=[1,,3].includes(undefined)?1000:0;\
         s+=[1,,3].indexOf(undefined)+[5,6,7,6].lastIndexOf(6,'2');\
         return s+[1,2,3,4].slice('1',String(i%4)).length+[1,2,3].splice(true,'1')[0]}",
        // `Math` with primitives converted and its signed zeros.
        "export function main(i){return Math.abs(String(-i))+Math.max('3',i)+Math.round(-0.4-i%2)\
         +(Object.is(Math.max(-0,0),0)?10:0)+(Object.is(Math.min(0,-0),-0)?100:0)\
         +(Object.is(Math.round(-0.2),-0)?1000:0)+Math.round(0.49999999999999994)}",
        // A wrapper reads its prototype's methods; the primitive prototypes
        // are wrappers themselves.
        "export function main(i){const s=new String('lego'+i);\
         return s.charAt(i%4).charCodeAt(0)+s.slice(1,3).length+Number.prototype.toString().length\
         +(Boolean.prototype.valueOf()?1:0)+String(String.prototype).length}",
        // A built-in's tag.
        "export function main(i){return Object.prototype.toString.call(i%2?Math:JSON).length\
         +Object.prototype.toString.call([]).length}",
        // Collections answer only their own kind's methods; weak keys are
        // records.
        "export function main(i){const m=new Map([[i,1]]),s=new Set([i]),w=new WeakMap();let n=0;\
         try{Map.prototype.get.call(s,i)}catch(e){n+=1}try{Set.prototype.add.call(m,i)}catch(e){n+=10}\
         try{w.set(i,1)}catch(e){n+=100}const k={};w.set(k,i);return n+w.get(k)+m.get(i)+s.size}",
        // A built-in record's own members, made when first read, and kept
        // deleted once deleted.
        "export function main(i){let n=Date.prototype.hasOwnProperty('getTime')?1:0;\
         n+=Math.hasOwnProperty('abs')?2:0;n+=Date.prototype.hasOwnProperty('hasOwnProperty')?0:4;\
         n+=Object.getOwnPropertyDescriptor(Date.prototype,'hasOwnProperty')===undefined?8:0;\
         if(i>3){delete Math.sign;n+=typeof Math.sign==='undefined'?16:0;\
         n+=Math.hasOwnProperty('sign')?0:32}return n+({10:i}).hasOwnProperty(10)}",
        // A subclass of a built-in takes its prototype.
        "export function main(i){class M extends Map{f(){return this.size}}const m=new M([[i,i]]);\
         class A extends Array{}const a=new A();a.push(i);\
         return (m instanceof M?1:0)+m.f()+(a instanceof A?10:0)+a.length+(Array.isArray(a)?100:0)}",
        // ToPrimitive: a program's Symbol.toPrimitive and its hints, and
        // loose equality of a record with a primitive.
        "export function main(i){const o={[Symbol.toPrimitive](h){return h==='number'?i:h.length}};\
         let n=+o+(o+1)+`${o}`.length;n+=new String(String(i))==String(i)?100:0;\
         n+=[i]==i?1000:0;n+=new Number(i)==i?10000:0;return n}",
        // Iterator helpers, lazy and eager, over a generator and a wrapped
        // iterator; an object literal's `__proto__`.
        "function* g(n){for(let k=0;k<n;k++)yield k}\
         export function main(i){const base={b:i};const o={__proto__:base,c:1};\
         let n=g(i+6).map(x=>x*2).filter(x=>x%3).drop(1).take(4).reduce((a,b)=>a+b,0);\
         n+=g(i).flatMap(x=>[x,x]).toArray().length+(g(5).some(x=>x>i)?100:0);\
         n+=Iterator.from({next(){return{done:true}}}).toArray().length+o.b+o.c;\
         const h=g(3).map(x=>x);h.next();h.return();return n+(h.next().done?1000:0)}",
        // Lone surrogates in strings, code-unit order, records compared.
        "export function main(i){const s=String.fromCharCode(0xD800+i)+'x';\
         const t=String.fromCharCode(0xD83D)+String.fromCharCode(0xDE00);\
         return s.length*10+s.charCodeAt(0)-0xD800+[...s].length*100000+t.codePointAt(0)%1000\
         +JSON.stringify(String.fromCharCode(0xDC00+i)).length*100+('\\u{10000}'>'\\uFFFF'?1000:0)\
         +(new String('a')<'b'?10000:0)}",
        // A typed array's iteration.
        "export function main(i){const u=new Uint8Array([i,i+1,i+2]);let s=0;for(const x of u)s+=x;\
         return s+[...u.keys()].length+[...u.entries()][1][1]}",
        // Numeric operators convert records by ToNumeric, the left operand
        // fully first.
        "export function main(i){let log='';const a={valueOf(){log+='a';return i}};\
         const b={valueOf(){log+='b';return 2}};let n=a*b+(a-b)+(a%b)+(b**a>0?1:0);\
         let c={valueOf(){return i}};c++;n+=c-a;n+=-a+~b;return n*100+log.length}",
        // Destructuring closes an iterator it leaves unfinished, not one
        // whose step threw; a `return` that answers no record is a TypeError.
        "export function main(i){let closed=0,n=0;const it={[Symbol.iterator](){return{\
         next(){if(i%2)throw 1;return{done:false,value:i}},return(){closed++;return{}}}}};\
         try{const [x]=it;n+=x}catch(e){n+=100}const it2={[Symbol.iterator](){return{\
         next(){return{done:false,value:1}},return(){return 1}}}};\
         try{const [y]=it2}catch(e){n+=e instanceof TypeError?1000:0}return n+closed*10}",
        // A class constructor called throws; a private method is named by
        // its private name; a generator function's generators take its
        // prototype.
        "export function main(i){class C{#m(){return i}get(){return this.#m.name}}\
         let n=new C().get().length;try{C()}catch(e){n+=e instanceof TypeError?10:0}\
         function* g(){yield i}n+=Object.getPrototypeOf(g())===g.prototype?100:0;\
         return n+g().next().value*1000}",
        // Tags of dates and wrappers; prototypes of primitives;
        // Reflect's targets; a BigInt to JSON; error classes called.
        "export function main(i){const t=x=>Object.prototype.toString.call(x).length;\
         let n=t(new Date(0))+t(new Boolean(i%2))+t(new Number(i))+t(true);\
         n+=Object.getPrototypeOf(i)===Number.prototype?100:0;\
         try{Reflect.ownKeys(i)}catch(e){n+=e instanceof TypeError?1000:0}\
         try{JSON.stringify(BigInt(i))}catch(e){n+=e instanceof TypeError?10000:0}\
         n+=AggregateError.prototype.name.length*100000;\
         n+=Object.getPrototypeOf(AggregateError.prototype)===Error.prototype?1:0;\
         n+=typeof Object.prototype.valueOf.call(i)==='object'?2:0;\
         const e=Error('m'+i);return n+e.message.length*1000000+(e instanceof Error?4:0)}",
        // A view checks its buffer after converting its arguments.
        "export function main(i){const b=new ArrayBuffer(8);const v=new DataView(b);let n=0;\
         try{v.getInt8(8+i%2)}catch(e){n+=e instanceof RangeError?1:0}\
         v.setInt16(0,i);n+=v.getInt16(0)*10;\
         const at={valueOf(){b.transfer();return 0}};\
         try{v.getInt8(at)}catch(e){n+=e instanceof TypeError?1000:0}return n}",
        // The global object reads `Object.prototype`'s members.
        "export function main(i){return (typeof globalThis.hasOwnProperty==='function'?1:0)\
         +(globalThis.propertyIsEnumerable('Math')?0:10)+(globalThis.hasOwnProperty('Math')?100:0)+i}",
        // A class's static method may not replace its `prototype`.
        "export function main(i){let n=0;const k='proto'+'type';try{class C{static [k](){}}}\
         catch(e){n+=e instanceof TypeError?1:0}try{class D{static get [k](){return 1}}}\
         catch(e){n+=e instanceof TypeError?10:0}class E{static m(){return i}}return n+E.m()*100}",
        // A function's `prototype` replaced at a site that has stored it
        // before: the instances made after it take the new one.
        "export function main(i){function P(v){this.v=v}let n=new P(i).v;P.prototype={w(){return 6}};\
         n+=new P(i).w();function F(){}const x=new F();F.prototype={};const y=new F();\
         return n+(y instanceof F?10:0)+(x instanceof F?100:0)}",
    ];
    for (k, source) in PROGRAMS.iter().enumerate() {
        let p = Program::new(source);
        let case = Case {
            calls: (0..4).map(|i| ("main", vec![i * 3 + 1])).collect(),
            boundary: (Boundary::None, 0),
        };
        let t = judge(&p, &case, None, 40);
        print(&format!("class {k}"), &t);
        assert!(agrees(&t), "class {k}: {t:?}");
    }
}
