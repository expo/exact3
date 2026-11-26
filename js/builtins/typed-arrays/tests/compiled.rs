use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_typed_arrays::TypedArrays;
use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::*;
use exact_plan::Value;
struct NoHost;
impl Host for NoHost {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host call")
    }
}
#[test]
fn seeded_unlinked_unit_and_overlapping_subarray() {
    let src="export function main(){let a=new Uint16Array(4);a.fill(256);a[0]=700;a.set(a.subarray(0,2),1);return a[1]+new DataView(a.buffer).getUint8(2)}";
    let (_, p) = compile_and_verify::<Realm>(src, Mode::Module, &Default::default()).unwrap();
    let mut bare = Realm::new(Limits::default(), Default::default());
    assert!(
        matches!(bare.load(p.clone()),Err(Failure::Refused(e)) if e.code=="builtin.unlinked" && e.message.contains("TypedArrays"))
    );
    let mut r = Realm::with_builtins(Limits::default(), Default::default(), &TypedArrays);
    r.load(p).unwrap();
    assert_eq!(
        r.start_call("main", &[], &[], &Shape::Number, &mut NoHost),
        CallOutcome::Settled(Ok(Value::Number(888.)))
    );
}

#[test]
fn seeded_uint8_compiled() {
    let (_, p) = compile_and_verify::<Realm>(
        "export function main(){const a=new Uint8Array(3);a[1]=255;return a.length+a[1]}",
        Mode::Module,
        &Default::default(),
    )
    .unwrap();
    let mut r = Realm::with_builtins(Limits::default(), Default::default(), &TypedArrays);
    r.load(p).unwrap();
    assert_eq!(
        r.start_call("main", &[], &[], &Shape::Number, &mut NoHost),
        CallOutcome::Settled(Ok(Value::Number(258.)))
    );
}

#[test]
fn seeded_checksum_reads_sixteen_mib() {
    let (_,p)=compile_and_verify::<Realm>("export function main(){const n=2097152;const a=new Float64Array(n);a.fill(1);a[n-1]=7;let sum=0;for(let i=0;i<n;i++)sum+=a[i];return sum}",Mode::Module,&Default::default()).unwrap();
    let mut r = Realm::with_builtins(
        Limits {
            call_fuel: 300_000_000,
            ..Default::default()
        },
        Default::default(),
        &TypedArrays,
    );
    r.load(p).unwrap();
    assert_eq!(
        r.start_call("main", &[], &[], &Shape::Number, &mut NoHost),
        CallOutcome::Settled(Ok(Value::Number(2097158.)))
    );
}

#[test]
fn seeded_views_and_endianness() {
    let src = r#"export function main(){
      const bytes=new ArrayBuffer(64);const dv=new DataView(bytes,4,48);
      dv.setInt32(0,-4,true);dv.setUint32(4,0x11223344,false);dv.setFloat32(8,1.5,true);dv.setFloat64(12,-12.25,false);dv.setUint8(20,200);
      const ints=new Int32Array(bytes,4,2);const octets=new Uint8Array(bytes);
      const clone=bytes.slice(4,12);const signed=new Int8Array([255]);const shorts=new Int16Array([65535]);const longs=new Uint32Array([-1]);
      const floats=new Float32Array([3.5]);const doubles=new Float64Array(floats);
      const cut=octets.slice(4,8);cut.fill(0);
      return dv.byteLength===48 && dv.byteOffset===4 && dv.buffer===bytes && bytes.byteLength===64 && dv.getInt32(0,true)===-4 && ints[0]===-4 && ints.byteOffset===4 && ints.byteLength===8 && ints.buffer===bytes
        && dv.getUint32(4,false)===0x11223344 && octets[8]===0x11 && dv.getFloat32(8,true)===1.5 && dv.getFloat64(12,false)===-12.25 && dv.getUint8(20)===200
        && new Uint8Array(clone)[0]===252 && cut[0]===0 && signed[0]===-1 && shorts[0]===-1 && longs[0]===4294967295 && doubles[0]===3.5
    }"#;
    let (_, p) = compile_and_verify::<Realm>(src, Mode::Module, &Default::default()).unwrap();
    let mut r = Realm::with_builtins(Default::default(), Default::default(), &TypedArrays);
    r.load(p).unwrap();
    let run = |r: &mut Realm| r.start_call("main", &[], &[], &Shape::Bool, &mut NoHost);
    assert_eq!(run(&mut r), CallOutcome::Settled(Ok(Value::Bool(true))));
    let image = Realm::encode_snapshot(&r.snapshot().unwrap());
    assert!(
        matches!(Realm::from_checkpoint(&image,Default::default()),Err(e) if e.code=="builtin.unlinked")
    );
    let mut replay = r
        .restore_in_session(&image, Default::default(), None)
        .unwrap();
    assert_eq!(run(&mut replay), run(&mut r));
}

#[test]
fn seeded_fill_obeys_turn_fuel() {
    let (_, p) = compile_and_verify::<Realm>(
        "let a=new Uint8Array(10000);export function fill(){for(let i=0;i<5;i++)a.fill(i)}",
        Mode::Module,
        &Default::default(),
    )
    .unwrap();
    let mut r = Realm::with_builtins(
        Limits {
            call_fuel: 15000,
            ..Default::default()
        },
        Default::default(),
        &TypedArrays,
    );
    r.load(p).unwrap();
    assert_eq!(
        r.start_call("fill", &[], &[], &Shape::Unit, &mut NoHost),
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Fuel)))
    );
}
