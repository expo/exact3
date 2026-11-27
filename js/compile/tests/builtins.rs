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
fn load(body: &str, limits: Limits) -> Realm {
    let (_, p) = compile_and_verify::<Realm>(body, Mode::TypeScript, &Default::default()).unwrap();
    let mut r = Realm::new(limits, Default::default());
    r.load(p).unwrap();
    r
}
fn test(body: &str) {
    let mut r = load(
        &format!("export function main(){{{body}}}"),
        Default::default(),
    );
    assert_eq!(
        r.start_call("main", &[], &[], &Shape::Bool, &mut NoHost),
        CallOutcome::Settled(Ok(Value::Bool(true))),
        "{body}"
    );
}
#[test]
fn seeded_object_descriptors() {
    test(
        "const p={x:4}; const o=Object.create(p);Object.defineProperty(o,'n',{value:7,enumerable:false});Object.assign(o,{b:3,a:2});let refused=false;try{o.n=8}catch(e){refused=true}return refused && Object.keys(o).join(',')==='b,a' && Object.values(o).join(',')==='3,2' && Object.entries(o)[1][0]==='a' && Object.getPrototypeOf(o)===p && Object.hasOwn(o,'n') && !o.hasOwnProperty('x') && Object.isFrozen(Object.freeze(o)) && Object.is(NaN,NaN) && !Object.is(-0,0)",
    );
}
#[test]
fn seeded_array_operations() {
    test(
        "const a=Array.from('ab😀');const last=a.pop();let first=a.shift();a.unshift('x');a.push('y');const removed=a.splice(1,1,'z');let sum='';a.forEach(x=>{sum+=x});return Array.isArray(a) && last==='😀' && first==='a' && sum==='xzy' && removed[0]==='b' && a.includes('z') && a.indexOf('y')===2 && a.some(x=>x==='z') && a.every(x=>x.length===1) && a.find(x=>x==='x')==='x' && a.findIndex(x=>x==='z')===1 && a.slice(1).concat(['!']).reverse().join('')==='!yz' && [1,[2,[3]]].flat(2).join('')==='123'",
    );
    test(
        "let keys=[{x:1,id:'a'},{x:0,id:'b'},{x:1,id:'c'},{x:0,id:'d'}];let order='';keys.sort((a,b)=>{order+=a.id+b.id;return a.x-b.x});return keys.map(x=>x.id).join('')==='bdac' && order==='abcdbdadac'",
    );
    test(
        "let a=[];a[100000]=3;a[1]=2;return a.length===100001 && a[0]===undefined && a[1]+a[100000]===5 && !(0 in a)",
    );
}
#[test]
fn seeded_callbacks_under_collection() {
    test(
        "const a=[1,2,3,4,5];function pressure(x){let o;for(let i=0;i<300;i++)o={a:'abc'.repeat(50)};return {n:x}};return a.map(pressure).filter(v=>v.n%2).reduce((n,v)=>n+v.n,0)===9",
    );
}
#[test]
fn seeded_string_operations() {
    test(
        r"const s='\uD83D'+'\uDE00';return s.length===2 && s.codePointAt(0)===0x1f600 && s.charCodeAt(1)===0xde00 && s.charAt(0)===String.fromCharCode(0xd83d) && s===String.fromCodePoint(0x1f600) && 'abc'.slice(-2)==='bc' && 'abc'.substring(2,0)==='ab' && 'aaba'.indexOf('ab')===1 && 'aaba'.lastIndexOf('a')===3 && 'abc'.includes('b') && 'abc'.startsWith('b',1) && 'abc'.endsWith('b',2) && ' a '.trim()==='a' && ' a '.trimStart()==='a ' && ' a '.trimEnd()===' a' && 'ß'.toUpperCase()==='SS' && 'A'.toLowerCase()==='a' && 'ab'.split('').join('-')==='a-b' && 'aba'.replace('a','x')==='xba' && 'aba'.replaceAll('a','x')==='xbx' && 'xy'.repeat(2)==='xyxy' && 'x'.padStart(4,'ba')==='babx' && 'x'.padEnd(4,'ab')==='xaba'",
    );
}
#[test]
fn seeded_numbers_and_math() {
    test(
        "return !Number.isNaN('x') && isNaN('x') && !Number.isFinite('1') && isFinite('1') && Number.isInteger(4) && !Number.isSafeInteger(Number.MAX_SAFE_INTEGER+1) && Number.MIN_SAFE_INTEGER===-Number.MAX_SAFE_INTEGER && Number.EPSILON>0 && Number.POSITIVE_INFINITY===Infinity && Number.NEGATIVE_INFINITY===-Infinity && Number.isNaN(Number.NaN) && parseInt('0xff')===255 && Number.parseInt('15px')===15 && parseFloat('2.3x')===2.3 && Number.parseFloat('-1e2q')===-100 && (1.25).toFixed(1)==='1.3' && (1e21).toString()==='1e+21'",
    );
    test(
        "return Math.abs(-1)===1 && Math.floor(1.9)===1 && Math.ceil(1.1)===2 && Object.is(Math.round(-0.5),-0) && Math.trunc(-1.9)===-1 && Math.sqrt(9)===3 && Math.pow(2,4)===16 && Math.sin(0)===0 && Math.cos(0)===1 && Math.tan(0)===0 && Math.atan2(0,1)===0 && Math.log(1)===0 && Math.log2(8)===3 && Math.log10(100)===2 && Math.exp(0)===1 && Math.max(-1,1)===1 && Math.min(-1,1)===-1 && Math.sign(-5)===-1 && Math.clz32(1)===31 && Math.imul(-1,2)===-2 && Math.hypot(3,4)===5 && Math.PI>3 && Math.E>2 && Math.LN2>0 && Math.SQRT2>1",
    );
}
#[test]
fn seeded_random_checkpoint() {
    let mut r = load(
        "export function main(){return Math.random()}",
        Default::default(),
    );
    let draw = |r: &mut Realm| r.start_call("main", &[], &[], &Shape::Number, &mut NoHost);
    let initial = draw(&mut r);
    let snap = r.snapshot().unwrap();
    let mut other =
        Realm::from_checkpoint(&Realm::encode_snapshot(&snap), Default::default()).unwrap();
    let second = draw(&mut r);
    assert_ne!(initial, second);
    assert_eq!(second, draw(&mut other));
    assert_eq!(draw(&mut r), draw(&mut other));
}
#[test]
fn seeded_json() {
    test(
        r#"let obj=JSON.parse('{"x":2,"y":[3]}',(k,v)=>typeof v==='number'?v*2:v);obj.z={toJSON(){return 7}};const s=JSON.stringify(obj,(k,v)=>k==='x'?undefined:v,1);return s==='{\n "y": [\n  6\n ],\n "z": 7\n}' && JSON.stringify('\uD800')==='"\\ud800"'"#,
    );
    test(
        "let o={};o.loop=o;try{JSON.stringify(o)}catch(e){return e instanceof TypeError}return false",
    );
}
#[test]
fn seeded_collections_and_symbols() {
    test(
        "let m=new Map([[3,1],[1,2],[2,3]]);m.set(1,4);m.delete(3);m.set(3,5);let a='';for(const [k,v] of m)a+=k+':'+v+';';let b='';for(let v of m.keys())b+=v;let c=0;m.forEach(v=>{c+=v});let s=new Set([2,1,2]);let order='';for(const v of s)order+=v;s.add(3);s.delete(2);let total=0;s.forEach(v=>{total+=v});let ok=m.has(1)&&m.get(1)===4&&m.size===3&&a==='1:4;2:3;3:5;'&&b==='123'&&c===12&&order==='21'&&s.has(1)&&s.size===2&&total===4;m.clear();s.clear();return ok && m.size===0 && s.size===0",
    );
    test(
        "const a={};const m=new WeakMap();const s=new WeakSet();m.set(a,7);s.add(a);let ok=m.has(a)&&s.has(a)&&m.get(a)===7;m.delete(a);s.delete(a);let x=Symbol('x'), y=Symbol.for('x');return ok && !m.has(a) && !s.has(a) && x!==y && Symbol.keyFor(y)==='x' && Symbol.keyFor(x)===undefined && Symbol.iterator!==Symbol.toStringTag",
    );
}
#[test]
fn seeded_errors_and_microtasks() {
    test(
        "let cause={};for(const e of [new Error('a',{cause}),new TypeError('a',{cause}),new RangeError('a',{cause}), new SyntaxError('a',{cause}),new ReferenceError('a',{cause}),new EvalError('a',{cause}),new AggregateError([],'a',{cause})]){if(!(e instanceof Error) || e.message!=='a' || !e.stack.includes(e.name) || e.cause!==cause)return false}return true",
    );
    test(
        "let order='';queueMicrotask(()=>{order+='a'});return new Promise((resolve,reject)=>resolve(3)).then(x=>Promise.all([x,Promise.resolve(4)])).then(xs=>{order+='b';return xs[0]+xs[1]}).finally(()=>{order+='c'}).then(n=>n===7 && order==='abc')",
    );
    test(
        "return Promise.race([Promise.reject(7),Promise.resolve(3)]).catch(v=>Promise.allSettled([Promise.reject(v),4])).then(xs=>xs[0].reason===7 && xs[0].status==='rejected' && xs[1].value===4)",
    );
}
#[test]
fn seeded_engine_error_uses_realm_intrinsic() {
    test(
        "const intrinsic = TypeError; globalThis.TypeError = function Replacement() {}; try { null.missing; } catch (e) { return e instanceof intrinsic && e.constructor === intrinsic && e.name === 'TypeError' && typeof e.message === 'string'; } return false",
    );
    test(
        "const intrinsic = RangeError; globalThis.RangeError = 0; try { [].length = -1; } catch (e) { return e instanceof intrinsic && e.constructor === intrinsic && e.name === 'RangeError' && typeof e.message === 'string'; } return false",
    );
    test(
        "const intrinsic = SyntaxError; globalThis.SyntaxError = 0; try { JSON.parse('{'); } catch (e) { return e instanceof intrinsic && e.constructor === intrinsic && e.name === 'SyntaxError' && typeof e.message === 'string'; } return false",
    );
    test(
        "const intrinsic = ReferenceError; globalThis.ReferenceError = 0; try { return missing; } catch (e) { return e instanceof intrinsic && e.constructor === intrinsic && e.name === 'ReferenceError' && e.message === 'missing is not defined'; }",
    );
}

#[test]
fn seeded_host_observes_error_name_and_message() {
    let source = r#"
        export function sync() { JSON.parse('{'); }
        export function explicit() { throw new TypeError('  details  '); }
        export function rejected() { return Promise.reject(new RangeError('rejected')); }
        export function reaction() { return Promise.resolve(0).then(() => { throw new TypeError('reaction'); }); }
        export function raw() { throw 'TypeError: text'; }
    "#;
    let mut realm = load(source, Default::default());
    for (export, expected) in [
        ("sync", "SyntaxError: invalid JSON"),
        ("explicit", "TypeError:   details  "),
        ("rejected", "RangeError: rejected"),
        ("reaction", "TypeError: reaction"),
        ("raw", "TypeError: text"),
    ] {
        let result = realm.start_call(export, &[], &[], &Shape::Unit, &mut NoHost);
        let CallOutcome::Settled(Err(Failure::Thrown(thrown))) = result else {
            panic!("{export} should throw: {result:?}");
        };
        assert_eq!(thrown.text, expected, "{export}");
        realm.release_thrown(&thrown.handle.unwrap()).unwrap();
    }
}
#[test]
fn engine_error_intrinsics_survive_fork_and_checkpoint() {
    let source = r#"
        const intrinsic = TypeError;
        export function replace() { globalThis.TypeError = null; }
        export function main() {
            try { null.x; } catch (e) { return e instanceof intrinsic && e.constructor === intrinsic; }
            return false;
        }
    "#;
    let mut realm = load(source, Default::default());
    assert_eq!(
        realm.start_call("replace", &[], &[], &Shape::Unit, &mut NoHost),
        CallOutcome::Settled(Ok(Value::Unit))
    );
    let snapshot = realm.snapshot().unwrap();
    let mut fork = Realm::fork(&snapshot).unwrap();
    let encoded = Realm::encode_snapshot(&snapshot);
    let mut restored = Realm::from_checkpoint(&encoded, Default::default()).unwrap();
    let mut after = None;
    for branch in [&mut realm, &mut fork, &mut restored] {
        assert_eq!(
            branch.start_call("main", &[], &[], &Shape::Bool, &mut NoHost),
            CallOutcome::Settled(Ok(Value::Bool(true)))
        );
        let reading = (
            branch.fuel_spent(),
            branch.charged_bytes(),
            Realm::encode_snapshot(&branch.snapshot().unwrap()).bytes,
        );
        assert_eq!(after.get_or_insert_with(|| reading.clone()), &reading);
    }
}
#[test]
fn seeded_prototype_and_delete_invalidate_slots() {
    test(
        "let root={x:1},mid=Object.create(root),obj=Object.create(mid);function read(){return obj.x}let a=read()+read();mid.x=4;a+=read();delete mid.x;root.x=9;a+=read();const d={a:1,b:2,c:3};delete d.a;return a===15 && d.b+d.c===5",
    );
}
#[test]
fn seeded_holes_length_and_iterator_methods() {
    test(
        "let a=[1,,3];let visits=0;let b=a.map(v=>{visits++;return v});delete a[0];a.length=1;const iter=new Map([[5,6]]).entries();let item=iter.next();return visits===2 && !(1 in b) && !(0 in a) && b.length===3 && new Array(12).length===12 && !item.done && item.value[1]===6 && iter.next().done && Array.from(new Set([1,2]),x=>x*2).join('')==='24'",
    );
}
#[test]
fn seeded_null_and_ordinary_prototypes() {
    test(
        "let p=Object.getPrototypeOf({});const nil=Object.create(null);return Object.prototype===p && Object.getPrototypeOf(p)===null && !('hasOwnProperty' in nil) && nil.hasOwnProperty===undefined && p.hasOwnProperty('hasOwnProperty')",
    );
}
#[test]
fn seeded_repeat_obeys_heap_and_fuel() {
    for (limits, kind) in [
        (
            Limits {
                heap_bytes: 180000,
                ..Default::default()
            },
            LimitKind::Heap,
        ),
        (
            Limits {
                call_fuel: 2000,
                ..Default::default()
            },
            LimitKind::Fuel,
        ),
    ] {
        let mut r = load("export function main(){return 'xy'.repeat(60000)}", limits);
        assert_eq!(
            r.start_call("main", &[], &[], &Shape::String, &mut NoHost),
            CallOutcome::Settled(Err(Failure::Limit(kind)))
        );
        assert!(r.is_retired());
    }
}

#[test]
fn seeded_descriptor_and_symbol_edges() {
    test(
        "let a=[1,,3];return a.hasOwnProperty('length') && !a.hasOwnProperty('map') && Object.keys('😀').join(',')==='0,1' && Object.keys(new Map()).length===0 && !Object.hasOwn(new Set(),'size')",
    );
    test(
        "const s=Symbol('s');const src={};src[s]=42;const dst=Object.assign({},src);return dst[s]===42 && Object.keys(dst).length===0",
    );
    test(
        "const p={};Object.defineProperty(p,'x',{value:NaN});Object.defineProperty(p,'x',{value:NaN});const child=Object.create(p);try{child.x=4;return false}catch(e){return !Object.hasOwn(child,'x')}",
    );
    test(
        "const o={};Object.defineProperty(o,'x',{value:0});try{Object.defineProperty(o,'x',{value:-0});return false}catch(e){return true}",
    );
    test(
        "let m=new WeakMap();let s=Symbol('x');m.set(s,1);try{m.set(Symbol.for('x'),2);return false}catch(e){return m.get(s)===1}",
    );
}
#[test]
fn seeded_thenable_and_nested_conversion() {
    test(
        "queueMicrotask(Number.isFinite);return new Promise(resolve=>queueMicrotask(resolve)).then(x=>x===undefined)",
    );
    test("class Item{get toJSON(){return ()=>7}}return JSON.stringify(new Item())==='7'");
    test(
        "let log='';const t={then(resolve,reject){log+='a';resolve(3);reject(4)}};return Promise.all([t]).then(xs=>xs[0]===3 && log==='a')",
    );
    test(
        "let a=[1,[2,3]];a.push(a);return a.join('-')==='1-2,3-' && String()==='' && isFinite('0xA') && isNaN('inf')",
    );
}
