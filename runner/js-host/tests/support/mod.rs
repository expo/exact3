//! What the product host's checks share: a data module compiled as an app's
//! is, the one engine they run it on, and the runner faked at its own seams.
//! A request goes out and its outcome comes back under its ticket, as the
//! runner's fetch tests fake the transport; a socket is scripted; and a
//! timer's continuation is kept back until the fake clock reaches its time,
//! as the runner keeps it.
#![allow(dead_code)]
use exact_js_bridge::Manifest;
use exact_js_syntax::modules::Source;
use exact_js_vm_api::{
    platform, BuiltinUnit, CallOutcome, JsRealm, Limits, SessionInputs, Shape, Value,
};
use exact_runner::{Message, Outcome, Response};
use exact_runner_js_host::{Bounds, ModuleHost, ModuleTurns};

/// The engine the checks run on, named here alone.
pub type Engine = exact_js_vm::Realm;

fn providers() -> exact_js_vm::Providers {
    exact_js_vm::Providers {
        typed: Some(&exact_js_typed_arrays::TypedArrays),
        bigint: Some(&exact_js_bigint::BigInts),
        regexp: Some(&exact_js_regexp::RegExp),
        ..Default::default()
    }
}

/// The units an app's module may reach here.
const UNITS: u32 = platform::AUTHOR_UNITS
    | BuiltinUnit::Core as u32
    | BuiltinUnit::TypedArrays as u32
    | BuiltinUnit::BigInt as u32
    | BuiltinUnit::RegExp as u32;

/// `source`, an app's TypeScript data module, compiled with the platform
/// units it reaches.
pub fn compile(source: &str) -> Vec<u8> {
    let manifest = Manifest {
        units: UNITS,
        providers: providers(),
        ..Default::default()
    };
    let entry = Source {
        name: "app.ts".into(),
        text: source.into(),
    };
    exact_js_authoring::bundle(&manifest, &entry, |_, _| None).unwrap_or_else(|e| panic!("{e:?}"))
}

/// The module in `bytes`, loaded and evaluated at time 0, with a host for
/// an app that holds `grants`.
pub fn start(bytes: &[u8], grants: &str, bounds: Bounds, limits: Limits) -> ModuleTurns<Engine> {
    let mut realm = Engine::with_providers(limits, SessionInputs::default(), providers());
    realm
        .load(exact_js_vm::verify_with_units(bytes, UNITS).unwrap())
        .unwrap();
    let mut turns = ModuleTurns::new(realm, ModuleHost::new(grants, bounds, 1).unwrap());
    match turns.start_call(0, "__init__", &[], &[], &Shape::Unit) {
        CallOutcome::Settled(Ok(_)) => turns,
        other => panic!("the module did not evaluate: {other:?}"),
    }
}

/// A response with `body`.
pub fn response(status: u16, headers: &[(&str, &str)], body: &str) -> Outcome {
    Outcome::Response(Response {
        status,
        headers: (headers.iter())
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect(),
        body: body.as_bytes().to_vec(),
    })
}

/// A socket stream's message: `open`, or a text frame.
pub fn message(event: &str, data: &str) -> Outcome {
    Outcome::Message(Message {
        event: event.into(),
        data: data.into(),
        ..Message::default()
    })
}

/// The answer a settled call or turn gives as text, or why it failed.
pub fn text(answer: &Result<Value, exact_js_vm_api::Failure>) -> String {
    match answer {
        Ok(value) => value
            .as_str()
            .map_or_else(|| format!("{value:?}"), str::to_owned),
        Err(failure) => format!("failed: {failure:?}"),
    }
}
