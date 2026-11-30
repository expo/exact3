//! The run loop compares two strings and names a type as the general path
//! does. Each call here runs twice at every fuel budget within a window of
//! its cost and one past it: once as loaded, and once with every string
//! comparison and `typeof` left to the general path. The two answer or fail
//! alike, spend the same fuel, and leave the same image.
use super::*;
use crate::Realm;
use exact_js_syntax::{Mode, Options};
use exact_js_vm_api::{
    CallOutcome, EncodedSnapshot, Host, HostArg, HostValue, JsRealm, Limits, RequestId, Shape,
    Value,
};

struct Quiet;
impl Host for Quiet {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        unreachable!()
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        unreachable!()
    }
}

/// Equal and unequal strings of one length and of two, one string with
/// itself, the empty string, a string longer than one batch, and each
/// type's name, the first time in a turn and after.
const SOURCE: &str = r#"
const mixed = [1, "2", null, undefined, {}, true, 2.5, "x", 0, -1, Symbol("s")];
const long = "y".repeat(5000);
const words = ["a", "b", "abc", "abd", "", "a", "a longer string than the others", long];
function strings(k) {
    let s = 0;
    const word = words[k % 8];
    for (let i = 0; i < 8; i++) {
        if (words[i] === word) s += 1;
        if (words[i] + "" === word + "") s += 2;
        if (typeof mixed[(i + k) % 11] === "string") s += 4;
        if (typeof mixed[i] !== "number") s += 8;
        if (typeof words === "object") s += 16;
        if (typeof strings === "function") s += 32;
        if (typeof mixed[i + 3] === typeof mixed[k % 11]) s += 64;
    }
    return s;
}
export function run(k) {
    return String(strings(k));
}
"#;

fn call(r: &mut Realm, argument: u32) -> CallOutcome {
    r.start_call(
        "run",
        &[Value::Number(f64::from(argument))],
        &[Shape::Number],
        &Shape::String,
        &mut Quiet,
    )
}

/// Runs `run(argument)` from `image` at every budget within `window` of its
/// cost, with the loop's string steps and without, and answers the first
/// difference between the two.
fn difference(
    image: &EncodedSnapshot,
    argument: u32,
    window: u64,
    mutate: impl Fn(&mut Realm),
) -> Option<String> {
    let restored = |fuel: u64, off: bool| {
        let limits = Limits {
            call_fuel: fuel,
            ..Default::default()
        };
        let mut r = Realm::from_launch_snapshot(image, limits, Default::default()).unwrap();
        r.string_steps_off = off;
        if !off {
            mutate(&mut r);
        }
        r
    };
    let mut whole = restored(Limits::default().call_fuel, true);
    let before = whole.fuel_spent();
    let expected = call(&mut whole, argument);
    let spent = whole.fuel_spent() - before;
    for budget in spent.saturating_sub(window)..=spent + 1 {
        let (mut stepped, mut general) = (restored(budget, false), restored(budget, true));
        let (got, want) = (call(&mut stepped, argument), call(&mut general, argument));
        let at = format!("run({argument}) at fuel {budget} of {spent}");
        if got != want {
            return Some(format!("{at}: {got:?}, not {want:?}"));
        }
        if budget >= spent && got != expected {
            return Some(format!("{at}: {got:?}, not the whole call's {expected:?}"));
        }
        if stepped.fuel_spent() != general.fuel_spent()
            || stepped.is_retired() != general.is_retired()
        {
            return Some(format!(
                "{at}: spent {}, not {}",
                stepped.fuel_spent(),
                general.fuel_spent()
            ));
        }
        if budget >= spent
            && Realm::encode_snapshot(&stepped.snapshot().unwrap()).bytes
                != Realm::encode_snapshot(&general.snapshot().unwrap()).bytes
        {
            return Some(format!("{at}: the images differ"));
        }
    }
    None
}

fn compiled() -> EncodedSnapshot {
    let m = exact_js_syntax::parse(SOURCE, Mode::Module, &Options::default()).unwrap();
    let wire = exact_js_compile::compile_artifact(&m).unwrap().encode();
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(Realm::verify_bytecode(&wire).unwrap()).unwrap();
    Realm::encode_snapshot(&r.snapshot().unwrap())
}

/// A call's string comparisons and type names spend under 2,500 units; the
/// rest of its cost is spent before them, alike in both runs.
const STRINGS: u64 = 3000;

#[test]
fn a_string_step_is_the_general_path_at_every_fuel_cut() {
    let image = compiled();
    for argument in 0..8 {
        assert_eq!(difference(&image, argument, STRINGS, |_| {}), None);
    }
    // And from no fuel at all.
    assert_eq!(difference(&image, 3, u64::MAX, |_| {}), None);
}

/// The check refuses a string step that takes no fuel, one that inverts an
/// equality and one that names no type.
#[test]
fn seeded_an_unpaid_and_a_wrong_string_step_are_refused() {
    let image = compiled();
    for seed in 1..=3 {
        let seeded = move |r: &mut Realm| r.string_seed = seed;
        assert!(difference(&image, 3, STRINGS, seeded).is_some(), "{seed}");
    }
}

/// ToInt32 takes a 32-bit integer as itself and every other number through
/// the truncation. Seeded: without its guard the short conversion
/// saturates, and these values refuse it.
#[test]
fn an_integer_converts_as_every_number_does() {
    use dispatch::{int32, wrapped};
    let values = [
        0.,
        -0.,
        1.,
        -1.,
        2147483647.,
        -2147483648.,
        2147483648.,
        -2147483649.,
        4294967295.,
        4294967296.,
        4294967301.,
        1.5,
        -1.5,
        0.9,
        1e21,
        -1e21,
        9007199254740991.,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    for v in values {
        assert_eq!(int32(v), wrapped(v), "{v}");
    }
    assert_eq!(int32(4294967301.), 5);
    assert_eq!(int32(2147483648.), i32::MIN);
    assert!(values.iter().any(|&v| v as i32 != wrapped(v)));
}
