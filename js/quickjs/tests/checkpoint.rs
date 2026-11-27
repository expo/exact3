use exact_js_quickjs::Realm;
use exact_js_vm_api::*;

struct Door(Vec<RequestId>);
impl Host for Door {
    fn post(&mut self, id: RequestId, _: u32, _: Vec<HostArg>) {
        self.0.push(id);
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous operation")
    }
}
fn realm(snapshot_holder_bytes: usize) -> Realm {
    let mut r = Realm::new_checkpoint_trial(
        Limits {
            snapshot_holder_bytes,
            ..Default::default()
        },
        Default::default(),
    )
    .unwrap();
    r.load(
        Realm::verify_bytecode(
            b"
        let x=2, buffer=new Uint8Array(1048576);
        export function step(){
            for(let i=0;i<25000;i++) buffer[0]=(buffer[0]+i)%255;
            x+=Math.random()+buffer[0];
            return x;
        }
        export async function wait(){return await hostCall(7)}
    ",
        )
        .unwrap(),
    )
    .unwrap();
    r
}

#[test]
fn restores_arena_bytes_prng_and_interrupt_progress() {
    let mut r = realm(8 << 20);
    let mut h = Door(vec![]);
    let mut step = |r: &mut Realm| {
        let answer = r.start_call("step", &[], &[], &Shape::Number, &mut h);
        (answer, r.fuel_spent(), r.charged_bytes())
    };
    assert!(matches!(step(&mut r).0, CallOutcome::Settled(Ok(_))));
    let image = r.local_checkpoint().unwrap();
    assert!(image.bytes() > 1 << 20);
    let original = [step(&mut r), step(&mut r)];
    let discarded = step(&mut r);
    let stamp = r.generation();
    r.restore_local(&image).unwrap();
    assert_ne!(r.generation(), stamp);
    assert_eq!(original, [step(&mut r), step(&mut r)]);
    assert_eq!(discarded, step(&mut r));
    assert!(h.0.is_empty());
}

#[test]
fn refuses_foreign_images_busy_realms_and_holder_exhaustion() {
    let mut owner = realm(2 << 20);
    let image = owner.local_checkpoint().unwrap();
    assert_eq!(
        owner.local_checkpoint().err().unwrap().code,
        "SnapshotBudget"
    );

    let mut other = realm(8 << 20);
    assert_eq!(
        other.restore_local(&image).unwrap_err().code,
        "CheckpointOwner"
    );

    let mut h = Door(vec![]);
    let CallOutcome::Pending(call) = owner.start_call("wait", &[], &[], &Shape::Number, &mut h)
    else {
        panic!("expected pending export");
    };
    assert_eq!(
        owner.local_checkpoint().err().unwrap().code,
        "CheckpointBoundary"
    );
    assert_eq!(
        owner.restore_local(&image).unwrap_err().code,
        "CheckpointBoundary"
    );
    let stamp = owner.generation();
    let id = h.0[0];
    let reply = Completion::Ok(HostValue::Number(3.));
    let out = owner.deliver(stamp, id, reply.clone(), &mut h);
    assert_eq!(out.settled, [(call, Ok(Value::Number(3.)))]);
    owner.restore_local(&image).unwrap();
    assert!(matches!(owner.deliver(stamp, id, reply, &mut h).failed,
        Some(Failure::Refused(e)) if e.code == "StaleCompletion"));
    drop(image);
    assert!(owner.local_checkpoint().is_ok());
}
