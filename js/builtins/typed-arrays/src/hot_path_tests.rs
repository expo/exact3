use super::*;
use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_vm_api::{
    bytecode::{BytecodeArtifact, Function, Op},
    BufferHandle, BuiltinUnit, CallOutcome, Host, HostArg, HostValue, JsRealm, LimitKind, Limits,
    RequestId, Shape, Value,
};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Door(Option<BufferHandle>);
impl Host for Door {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected post");
    }

    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        Ok(HostValue::Buffer(self.0.expect("buffer")))
    }
}

#[test]
fn a_warmed_view_reads_writes_and_detaches_in_its_own_realm() {
    use Op::*;
    let mut init = Function::new("init", 2);
    init.emit(CallBuiltin, &[0, 0, 0, 0]);
    init.emit(NewUint8Array, &[1, 0]);
    init.emit(StoreGlobal, &[0, 1]);
    init.emit(LoadUndef, &[0]);
    init.emit(Return, &[0]);
    let mut read = Function::new("read", 3);
    read.emit(LoadGlobal, &[1, 0]);
    read.emit(TypedArrayGet, &[2, 1, 0]);
    read.emit(Return, &[2]);
    let mut write = Function::new("write", 2);
    write.emit(LoadGlobal, &[1, 0]);
    write.emit(TypedArraySet, &[1, 0, 0]);
    write.emit(Return, &[0]);
    let mut artifact = BytecodeArtifact::new(vec![init, read, write]);
    artifact.globals = 1;
    artifact.required_units |= BuiltinUnit::TypedArrays as u32;
    let mut realm = Realm::with_builtins(Limits::default(), Default::default(), &TypedArrays);
    realm
        .load(Realm::verify_bytecode(&artifact.encode()).unwrap())
        .unwrap();
    let handle = realm.share_buffer(vec![42; 8].into()).unwrap();
    let mut door = Door(Some(handle));
    let init = realm.start_call("init", &[], &[], &Shape::Unit, &mut door);
    assert_eq!(init, CallOutcome::Settled(Ok(Value::Unit)));

    let call = |realm: &mut Realm, name: &str, shape: &Shape| {
        realm.start_call(
            name,
            &[Value::Number(0.)],
            &[Shape::Number],
            shape,
            &mut Door(None),
        )
    };
    let numeric = |value| CallOutcome::Settled(Ok(Value::Number(value)));
    assert_eq!(call(&mut realm, "read", &Shape::Number), numeric(42.));
    let mut fork = Realm::fork(&realm.snapshot().unwrap()).unwrap();
    assert_eq!(call(&mut realm, "write", &Shape::Number), numeric(0.));
    assert_eq!(call(&mut realm, "read", &Shape::Number), numeric(0.));
    realm.detach(handle).unwrap();
    assert_eq!(
        call(&mut realm, "read", &Shape::Unit),
        CallOutcome::Settled(Ok(Value::Unit))
    );
    assert_eq!(call(&mut fork, "read", &Shape::Number), numeric(42.));
}

#[derive(Default)]
struct CountReads {
    slices: bool,
    reads: AtomicUsize,
    borrows: AtomicUsize,
}
impl TypedArrayProvider for CountReads {
    fn constructor_name(&self, id: u16) -> Option<&'static [u8]> {
        TypedArrays.constructor_name(id)
    }
    fn prototype_members(&self, id: u16) -> &'static [TypedMember] {
        TypedArrays.prototype_members(id)
    }
    fn get_f64(&self, r: &mut Realm, view: V, index: V, host: &mut dyn Host) -> R<V> {
        TypedArrays.get_f64(r, view, index, host)
    }
    fn is_constructor(&self, id: u16) -> bool {
        TypedArrays.is_constructor(id)
    }

    fn global(&self, name: &[u8]) -> Option<u16> {
        TypedArrays.global(name)
    }

    fn property(&self, r: &Realm, view: V, name: &[u8]) -> R<Option<V>> {
        TypedArrays.property(r, view, name)
    }

    fn call(&self, r: &mut Realm, id: u16, view: V, args: &[V], host: &mut dyn Host) -> R<V> {
        TypedArrays.call(r, id, view, args, host)
    }

    fn read(&self, r: &Realm, view: V, index: usize) -> R<Option<V>> {
        self.reads.fetch_add(1, Relaxed);
        TypedArrays.read(r, view, index)
    }

    fn uint8_elements<'a>(&self, r: &'a Realm, view: V) -> Option<&'a [u8]> {
        if !self.slices {
            return None;
        }
        let slice = TypedArrays.uint8_elements(r, view)?;
        self.borrows.fetch_add(1, Relaxed);
        Some(slice)
    }

    fn write(&self, r: &mut Realm, view: V, index: usize, value: V, host: &mut dyn Host) -> R<()> {
        TypedArrays.write(r, view, index, value, host)
    }

    fn valid(&self, view: BufferView, bytes: usize, detached: bool) -> bool {
        TypedArrays.valid(view, bytes, detached)
    }
}

#[test]
fn byte_reduction_matches_scalar_results_fuel_and_snapshots() {
    let src = r#"export function main(size, limit, start, seed) {
        const n = limit;
        const storage = new Uint8Array(size + 3);
        const a = storage.subarray(3, size + 3);
        a.fill(seed % 251);
        a[size - 1] = (seed + size) % 251;
        let sum = seed / 7;
        for (let i = start; i < n; i++) sum += a[i];
        if (sum !== sum) return -1;
        return sum;
    }"#;
    let (_, code) = compile_and_verify::<Realm>(src, Mode::Module, &Default::default()).unwrap();
    let fused = Box::leak(Box::new(CountReads {
        slices: true,
        ..Default::default()
    }));
    let scalar = Box::leak(Box::new(CountReads::default()));
    let run = |provider: &'static CountReads, inputs: [u32; 4], fuel| {
        provider.reads.store(0, Relaxed);
        provider.borrows.store(0, Relaxed);
        let limits = Limits {
            call_fuel: fuel,
            ..Default::default()
        };
        let mut realm = Realm::with_builtins(limits, Default::default(), provider);
        realm.load(code.clone()).unwrap();
        let start = std::time::Instant::now();
        let args = inputs.map(|value| Value::Number(f64::from(value)));
        let outcome = realm.start_call(
            "main",
            &args,
            &[const { Shape::Number }; 4],
            &Shape::Number,
            &mut Door(None),
        );
        let time = start.elapsed();
        let snapshot = realm
            .snapshot()
            .map(|image| Realm::encode_snapshot(&image).bytes);
        (
            (outcome, realm.fuel_spent(), realm.charged_bytes(), snapshot),
            time,
        )
    };
    for size in [16, 128] {
        let (fast, fast_time) = run(fused, [size, size, 0, 41], 50_000);
        let (slow, slow_time) = run(scalar, [size, size, 0, 41], 50_000);
        assert_eq!(fast, slow);
        assert_eq!(fused.borrows.load(Relaxed), 1);
        assert_eq!(fused.reads.load(Relaxed), 0);
        assert_eq!(scalar.reads.load(Relaxed), size as usize);
        println!(
            "{size} elements, one borrowed slice in {fast_time:?}, {size} indexed reads in {slow_time:?}"
        );
    }
    let mut seed = 11u32;
    let mut completed = 0;
    let mut exhausted = 0;
    for iteration in 0..64 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let size = 1 + (seed >> 24);
        let args = [size, size + (seed % 3), (seed >> 16) % size, seed % 2048];
        let fuel = if iteration % 2 == 0 {
            50_000
        } else {
            300 + u64::from(seed % 4096)
        };
        let (fast, _) = run(fused, args, fuel);
        let (slow, _) = run(scalar, args, fuel);
        assert_eq!(fast, slow, "inputs {args:?}, fuel {fuel}");
        match fast.0 {
            CallOutcome::Settled(Ok(_)) => completed += 1,
            CallOutcome::Settled(Err(Failure::Limit(LimitKind::Fuel))) => exhausted += 1,
            other => panic!("{other:?}"),
        }
    }
    assert!(
        completed >= 32 && exhausted >= 8,
        "{completed} completed, {exhausted} exhausted"
    );
    println!("{completed} completed, {exhausted} exhausted");
}
