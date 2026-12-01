#![forbid(unsafe_code)]
use exact_js_compile::compile_graph_with_provenance;
use exact_js_syntax::{
    modules::{link, Source},
    Options,
};
use exact_js_vm::{verify_with_units, Realm};
use exact_js_vm_api::*;
#[derive(Default)]
struct Timer(Vec<(RequestId, Vec<HostArg>)>);
impl Host for Timer {
    fn post(&mut self, id: RequestId, op: u32, args: Vec<HostArg>) {
        assert_eq!(op, platform::Operation::TimerSchedule as u32);
        self.0.push((id, args));
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected sync call")
    }
}
#[test]
fn seeded_clock_advances_a_pending_retry_and_replays_from_its_checkpoint() {
    let timers = exact_js_platform::selected(BuiltinUnit::Timers as u32)
        .next()
        .unwrap();
    let graph = link("app.ts", "import 'exact:timers'; export async function retry(){const start=Date.now();await new Promise(done=>setTimeout(done,500));return Date.now()-start}", &Options{platform_units: BuiltinUnit::Timers as u32,..Default::default()},|_,_|Some(Source{name:timers.module.into(),text:timers.source.into()})).unwrap();
    let (code, _) = compile_graph_with_provenance(&graph, timers.entries).unwrap();
    let mut realm = Realm::new(
        Default::default(),
        SessionInputs {
            clock_ms: 1000,
            ..Default::default()
        },
    );
    realm
        .load(verify_with_units(&code.encode(), code.required_units).unwrap())
        .unwrap();
    let mut timer = Timer::default();
    let CallOutcome::Pending(call) =
        realm.start_call("retry", &[], &[], &Shape::Number, &mut timer)
    else {
        panic!("timer did not post")
    };
    assert_eq!(timer.0.len(), 1);
    let request = timer.0[0].0;
    let image = Realm::encode_snapshot(&realm.snapshot().unwrap());
    let mut replay = Realm::from_checkpoint(&image, Limits::default()).unwrap();
    let before = (
        realm.charged_bytes(),
        realm.fuel_spent(),
        realm.generation(),
    );
    let recorded = realm.set_clock_ms(1500).unwrap();
    replay.apply_session_input(recorded).unwrap();
    assert!(realm.set_clock_ms(1499).is_err());
    assert_eq!(
        before,
        (
            realm.charged_bytes(),
            realm.fuel_spent(),
            realm.generation()
        )
    );
    for r in [&mut realm, &mut replay] {
        let out = r.deliver(
            r.generation(),
            request,
            Completion::Ok(HostValue::Bool(true)),
            &mut timer,
        );
        assert_eq!(out.settled, [(call, Ok(Value::Number(500.)))]);
    }
    assert_eq!(realm.fuel_spent(), replay.fuel_spent());
    assert_eq!(
        Realm::encode_snapshot(&realm.snapshot().unwrap()).bytes,
        Realm::encode_snapshot(&replay.snapshot().unwrap()).bytes
    );
}

/// Each turn's readings of `Date.now()` and `performance.now()`, taken
/// through the interface alone: a call at 1000 that reads twice around some
/// work, then awaits a timer delivered at 1250 and reads again. `replay`
/// reopens the image taken before the call and is given the recorded inputs
/// (all of them, or, seeded, all but the last).
fn turn_readings<R: JsRealm>(
    open: impl Fn() -> R,
    replay: Option<bool>,
) -> (Value, Result<SessionInput, Refusal>, Value) {
    let manifest = exact_js_bridge::Manifest {
        units: BuiltinUnit::Performance as u32 | BuiltinUnit::Timers as u32,
        ..Default::default()
    };
    let entry = exact_js_syntax::modules::Source {
        name: "app.ts".into(),
        text: "export async function times(){const a=Date.now(),p=performance.now();let n=0;for(let i=0;i<5000;i++)n+=i;const b=Date.now(),q=performance.now();await new Promise(done=>setTimeout(done,0));return [a,b,Date.now(),p,q,performance.now(),n>0?1:0]} export function now(){return Date.now()}".into(),
    };
    let bytes = exact_js_authoring::bundle(&manifest, &entry, |_, _| None).unwrap();
    let mut realm = open();
    realm.load(R::verify_bytecode(&bytes).unwrap()).unwrap();
    let mut timer = Timer::default();
    let mut record = vec![realm.set_clock_ms(1000).unwrap()];
    assert!(matches!(
        realm.start_call("__init__", &[], &[], &Shape::Unit, &mut timer),
        CallOutcome::Settled(Ok(_))
    ));
    let image = R::encode_snapshot(&realm.snapshot().unwrap());
    let numbers = Shape::List(Box::new(Shape::Number));
    let CallOutcome::Pending(call) = realm.start_call("times", &[], &[], &numbers, &mut timer)
    else {
        panic!("the timer did not post")
    };
    let request = timer.0[0].0;
    record.push(realm.set_clock_ms(1250).unwrap());
    let fire = |realm: &mut R, timer: &mut Timer| {
        let out = realm.deliver(
            realm.generation(),
            request,
            Completion::Ok(HostValue::Bool(true)),
            timer,
        );
        let [(id, Ok(value))] = <[_; 1]>::try_from(out.settled).unwrap() else {
            panic!("the call did not settle")
        };
        assert_eq!(id, call);
        value
    };
    let live = fire(&mut realm, &mut timer);
    let backward = realm.set_clock_ms(1249);
    let after = match realm.start_call("now", &[], &[], &Shape::Number, &mut timer) {
        CallOutcome::Settled(Ok(value)) => value,
        other => panic!("{other:?}"),
    };
    let Some(all) = replay else {
        return (live, backward, after);
    };
    let mut again = realm
        .restore_in_session(&image, Limits::default(), None)
        .unwrap();
    let given = if all { &record[1..] } else { &record[1..1] };
    let CallOutcome::Pending(_) = again.start_call("times", &[], &[], &numbers, &mut timer) else {
        panic!("the replayed timer did not post")
    };
    for input in given {
        again.apply_session_input(*input).unwrap();
    }
    (fire(&mut again, &mut timer), backward, after)
}

#[test]
fn seeded_a_turn_reads_the_time_it_was_given_and_a_replay_reads_it_again() {
    let open = || Realm::new(Limits::default(), SessionInputs::default());
    let (live, backward, after) = turn_readings(open, None);
    // Within the first turn neither clock moves; the second reads 1250.
    let read = [1000., 1000., 1250., 0., 0., 250., 1.].map(Value::Number);
    assert_eq!(live, Value::list(read.to_vec()));
    // A time behind the realm's is refused and changes nothing.
    assert_eq!(backward.unwrap_err().code, "SessionInput");
    assert_eq!(after, Value::Number(1250.));
    // A replay given the recorded inputs reads what the live session read.
    assert_eq!(turn_readings(open, Some(true)).0, live);
    // Seeded: a replay that skips the recorded input reads another time.
    assert_ne!(turn_readings(open, Some(false)).0, live);
}
