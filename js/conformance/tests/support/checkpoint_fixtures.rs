use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_conformance::LocalHost;
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, EncodedSnapshot, JsRealm, Limits, Shape};

pub const IMAGES: [(&str, &str, &str); 8] = [
    (
        "before-initializer",
        include_str!("../images/before-initializer.hex"),
        include_str!("../images/before-initializer.expected"),
    ),
    (
        "suspended",
        include_str!("../images/suspended.hex"),
        include_str!("../images/suspended.expected"),
    ),
    (
        "forked-holder",
        include_str!("../images/forked-holder.hex"),
        include_str!("../images/forked-holder.expected"),
    ),
    (
        "schedule-5-midrun",
        include_str!("../images/schedule-5-midrun.hex"),
        include_str!("../images/schedule-5-midrun.expected"),
    ),
    (
        "schedule-6-midrun",
        include_str!("../images/schedule-6-midrun.hex"),
        include_str!("../images/schedule-6-midrun.expected"),
    ),
    (
        "schedule-7-midrun",
        include_str!("../images/schedule-7-midrun.hex"),
        include_str!("../images/schedule-7-midrun.expected"),
    ),
    (
        "schedule-8-midrun",
        include_str!("../images/schedule-8-midrun.hex"),
        include_str!("../images/schedule-8-midrun.expected"),
    ),
    (
        "schedule-10-midrun",
        include_str!("../images/schedule-10-midrun.hex"),
        include_str!("../images/schedule-10-midrun.expected"),
    ),
];

/// The bytes of a fixture written as hexadecimal lines.
pub fn bytes(hex: &str) -> Vec<u8> {
    let digits: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    digits
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

pub fn restore(image: &[u8]) -> Result<Realm, String> {
    let (digest, bytes) = image.split_at(32);
    let encoded = EncodedSnapshot {
        bytes: bytes.to_vec(),
        digest: digest.try_into().unwrap(),
    };
    let host = Realm::with_builtins(Limits::default(), Default::default(), &BigIntTypedArrays)
        .with_bigint_provider(&BigInts);
    host.restore_in_session(&encoded, Limits::default(), None)
        .map_err(|e| format!("{e:?}"))
}

/// The answers of the three turns after restore, then their fuel.
pub fn continue_from(realm: &mut Realm, setup: bool) -> (Vec<String>, Vec<u64>) {
    if setup {
        let outcome = realm.start_call("setup", &[], &[], &Shape::Number, &mut LocalHost);
        assert!(
            matches!(outcome, CallOutcome::Settled(Ok(_))),
            "{outcome:?}"
        );
    }
    let mut answers = Vec::new();
    let mut fuel = Vec::new();
    for _ in 0..3 {
        let before = realm.fuel_spent();
        match realm.start_call("step", &[], &[], &Shape::String, &mut LocalHost) {
            CallOutcome::Settled(Ok(value)) => answers.push(value.text().to_owned()),
            other => panic!("step answered {other:?}"),
        }
        fuel.push(realm.fuel_spent() - before);
    }
    (answers, fuel)
}
