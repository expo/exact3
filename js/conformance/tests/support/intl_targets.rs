//! The internationalisation reference matrix on each target: one line per batch of cases with
//! a digest of the answers, the fuel spent, the bytes charged and the image digest, at an
//! ordinary heap limit and at one tight enough to collect within the batch. Native and wasm32
//! lines must be equal.
use exact_js_conformance::LocalHost;
use exact_js_syntax::{Mode, Options};
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape};
use sha2::{Digest, Sha256};

const REFERENCE: &str = include_str!("../intl-reference.json");

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn lines(schedule: super::Schedule) -> String {
    let cases: Vec<(String, String, String, String)> = serde_json::from_str(REFERENCE).unwrap();
    let mut out = String::new();
    for (heap, label) in [(64usize << 20, "ordinary"), (3 << 20, "tight")] {
        let limits = Limits {
            heap_bytes: heap,
            call_fuel: 1 << 34,
            task_fuel: 1 << 34,
            snapshot_holder_bytes: 64 << 20,
        };
        for (index, batch) in cases.chunks(64).enumerate() {
            let mut source = String::from("export function main(){return JSON.stringify([");
            for (_, case, ..) in batch {
                source.push_str("(function(){try{return JSON.stringify((");
                source.push_str(case);
                source.push_str(")) ?? 'undefined';}catch(e){return 'throw '+(e&&e.name)+': '+(e&&e.message)}})(),");
            }
            source.push_str("])}");
            let options = Options {
                declared_locales: true,
                ..Options::default()
            };
            let module = exact_js_syntax::parse(&source, Mode::Module, &options).unwrap();
            let artifact = schedule.artifact(&module).unwrap();
            let code = exact_js_vm::verify_with_units(&artifact.encode(), artifact.required_units)
                .unwrap();
            let mut realm = Realm::with_builtins(
                limits,
                Default::default(),
                &exact_js_bigint::BigIntTypedArrays,
            )
            .with_bigint_provider(&exact_js_bigint::BigInts)
            .with_regexp(&exact_js_regexp::REGEXP_WITH_PROPERTIES)
            .with_normalizer(&exact_js_normalize::Unicode18)
            .with_intl(&exact_js_intl::EN_AND_GB);
            realm.load(code).unwrap();
            let answer = match realm.start_call("main", &[], &[], &Shape::String, &mut LocalHost) {
                CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
                CallOutcome::Settled(Err(failure)) => format!("{failure:?}"),
                other => format!("{other:?}"),
            };
            let image = realm
                .snapshot()
                .map(|s| hex(&Realm::encode_snapshot(&s).digest))
                .unwrap_or_else(|r| r.code);
            out.push_str(&format!(
                "intl/{label}/{index}\t{}\t{}\t{}\t{image}\n",
                hex(&Sha256::digest(answer.as_bytes())),
                realm.fuel_spent(),
                realm.charged_bytes()
            ));
        }
    }
    out
}
