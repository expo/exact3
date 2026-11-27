use super::*;
use std::{fs, time::Instant};

struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host call")
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected host call")
    }
}

const ITERATIONS: usize = 8192;
const WARM_FUEL: u64 = 393_277;

#[derive(Clone, Copy)]
pub(crate) struct J1 {
    function: u32,
    shape: shape::ShapeId,
    slots: [usize; 3],
}

fn ray(r: &Realm) -> Option<V> {
    let array = *r.state.globals.get(6)?;
    let value = r.element(array, 0).ok()??;
    r.word(value, K::Instance, 0).ok()
}

impl Realm {
    pub(super) fn j1_trial(&mut self, function: u32, args: &[V]) -> Option<V> {
        let trial = self.j1_trial?;
        if function != trial.function || !args.is_empty() || self.remaining < WARM_FUEL {
            return None;
        }
        let object = ray(self)?;
        if self.object_shape(object).ok()? != trial.shape {
            return None;
        }
        // This J1 body runs no callback and mutates no object. A guard at
        // entry can cover the entire loop, including its invariant reads.
        // Read only the inline words so a failed guard cannot materialize a view.
        let mut words = self.state.heap.words(object).ok()?;
        let [a, b, c] = trial.slots;
        let x = words.nth(a)?.as_number()?;
        let y = words.nth(b - a - 1)?.as_number()?;
        let z = words.nth(c - b - 1)?.as_number()?;
        drop(words);
        let dot = x * 2. + y * 3. + z * 4.;
        let mut sum = 0.;
        for _ in 0..ITERATIONS {
            sum += dot;
        }
        self.spend(WARM_FUEL - 1).unwrap();
        self.j1_trial_hits += 1;
        Some(V::number(sum))
    }
}

fn call(r: &mut Realm) -> Value {
    match r.start_call("main", &[], &[], &Shape::Number, &mut Local) {
        CallOutcome::Settled(Ok(v)) => v,
        result => panic!("{result:?}"),
    }
}

fn load() -> Realm {
    let wire = fs::read(std::env::var("AOT_J1_BYTECODE").unwrap()).unwrap();
    // The trial stands in for emission of a native companion to this exact image.
    let digest = sha2::Sha256::digest(&wire);
    assert_eq!(format!("{digest:x}"), env!("AOT_J1_SHA256"));
    let mut r = Realm::new(Limits::default(), Default::default());
    r.load(verify_bytecode(&wire).unwrap()).unwrap();
    r
}

fn profile(r: &Realm) -> J1 {
    let p = r.program().unwrap();
    let function = p.exports["main"];
    let object = ray(r).unwrap();
    let shape = r.object_shape(object).unwrap();
    let slots = [b"x", b"y", b"z"].map(|key| r.state.shapes.slot(shape, key).unwrap() / 2);
    assert_eq!(slots, [1, 2, 3]);
    J1 {
        function,
        shape,
        slots,
    }
}

#[test]
fn seeded_tag_and_shape_refuse_the_fast_path() {
    let mut r = load();
    let original = Value::Number(163840.);
    assert_eq!(call(&mut r), original);
    let trial = profile(&r);
    let obj = ray(&r).unwrap();
    let x_slot = trial.slots[0] * 2;
    let x = r.text(b"5").unwrap();
    r.put_slot(obj, x_slot, x).unwrap();
    let generic = call(&mut r);
    assert_eq!(generic, Value::Number(229376.));
    r.j1_trial = Some(trial);
    assert_eq!(call(&mut r), generic);
    assert_eq!(r.j1_trial_hits, 0, "numeric-tag guard");
    r.put_slot(obj, x_slot, V::int(1)).unwrap();
    let key = r.text(b"extra").unwrap();
    r.store_property(obj, key, V::int(8)).unwrap();
    assert_eq!(call(&mut r), original);
    assert_eq!(r.j1_trial_hits, 0, "shape guard");
}

#[test]
fn warm() {
    let generic = std::env::var("AOT_J1_VARIANT").unwrap() == "generic";
    let mut r = load();
    let expected = Value::Number(163840.);
    assert_eq!(call(&mut r), expected);
    if !generic {
        r.j1_trial = Some(profile(&r));
    }
    for _ in 1..10 {
        assert_eq!(call(&mut r), expected);
    }
    let before = r.fuel_spent();
    let avg = fs::read_to_string("/proc/loadavg").unwrap();
    let load = avg.split_whitespace().next().unwrap();
    let start = Instant::now();
    assert_eq!(call(&mut r), expected);
    let ms = start.elapsed().as_secs_f64() * 1000.;
    let rss = fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find(|line| line.starts_with("VmHWM:"))
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_owned();
    assert_eq!(r.fuel_spent() - before, WARM_FUEL);
    assert_eq!(r.j1_trial_hits, if generic { 0 } else { 10 });
    println!("j1,{ms:.9},{load},{rss},{WARM_FUEL}");
}
use sha2::Digest;
