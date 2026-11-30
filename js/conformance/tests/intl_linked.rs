//! Linked or not: programs that reach `Intl` or a locale-sensitive method directly, through a
//! computed name, `Reflect`, a borrowed method, a proxy or a re-exported binding run in a build
//! with the unit and one without. The outputs are equal, or the build without refuses by name
//! when the realm loads. With declared locales, a program answers the same whether or not some
//! other line of it names `Intl`.
use exact_js_compile::compile_artifact;
use exact_js_conformance::LocalHost;
use exact_js_syntax::{parse, Mode, Options};
use exact_js_vm::{verify_with_units, Realm};
use exact_js_vm_api::{BuiltinUnit, CallOutcome, Failure, JsRealm, Limits, SessionInputs, Shape};

const ACCESSES: &[&str] = &[
    "typeof Intl",
    "new Intl.NumberFormat('en').format(1234.5)",
    "typeof globalThis['In' + 'tl']",
    "typeof globalThis[key]",
    "typeof Reflect.get(globalThis, 'Intl')",
    "typeof new Proxy(globalThis, {}).Intl",
    "typeof exported",
    "(1234.5).toLocaleString('en')",
    "(12345n).toLocaleString('en')",
    "[1234.5, 'x'].toLocaleString('en')",
    "new Date(0).toLocaleString('en', {timeZone: 'UTC'})",
    "new Date(0).toLocaleDateString('en', {timeZone: 'UTC'})",
    "new Date(0).toLocaleTimeString('en', {timeZone: 'UTC'})",
    "'a'.localeCompare('b', 'en')",
    "'I'.toLocaleLowerCase('en')",
    "'i'.toLocaleUpperCase('en')",
    "Number.prototype.toLocaleString.call(1234.5, 'en')",
    "String.prototype['toLocale' + 'UpperCase'].call('i', 'en')",
    "Reflect.apply(Date.prototype.toLocaleDateString, new Date(0), ['en', {timeZone: 'UTC'}])",
    "new Proxy(Date.prototype, {}).toLocaleTimeString.call(new Date(0), 'en', {timeZone: 'UTC'})",
    "(() => { const { localeCompare } = String.prototype; return localeCompare.call('a', 'b'); })()",
];

fn source(access: &str, extra: bool) -> String {
    let export = if access.contains("exported") {
        "const exported = globalThis.Intl;\nexport { exported as alias };\n"
    } else {
        ""
    };
    format!(
        "{export}export function main(key) {{ {} try {{ return String({access}); }} catch (e) {{ return e.name; }} }}",
        if extra { "void Intl;" } else { "" }
    )
}

enum Outcome {
    Answer(String),
    Refused(String),
}

fn run(source: &str, declared: bool, linked: bool) -> (Outcome, u32) {
    let module = parse(
        source,
        Mode::Module,
        &Options {
            declared_locales: declared,
            ..Options::default()
        },
    )
    .unwrap();
    let artifact = compile_artifact(&module).unwrap();
    let units = artifact.required_units;
    // A computed global read reaches every unit. The realm links each of them but Intl,
    // so the build without it refuses that program by the unit's name.
    let program = match verify_with_units(&artifact.encode(), units) {
        Ok(program) => program,
        Err(refusal) => {
            return (
                Outcome::Refused(format!("{} {}", refusal.code, refusal.message)),
                units,
            )
        }
    };
    let mut realm = Realm::with_builtins(
        Limits::default(),
        SessionInputs::default(),
        &exact_js_bigint::BigIntTypedArrays,
    )
    .with_bigint_provider(&exact_js_bigint::BigInts)
    .with_regexp(&exact_js_regexp::REGEXP_WITH_PROPERTIES)
    .with_normalizer(&exact_js_normalize::Unicode18)
    .with_structured_clone(&exact_js_structured_clone::StructuredClone);
    if linked {
        realm = realm.with_intl(&exact_js_intl::EN);
    }
    if let Err(Failure::Refused(refusal)) = realm.load(program) {
        return (
            Outcome::Refused(format!("{} {}", refusal.code, refusal.message)),
            units,
        );
    }
    let outcome = match realm.start_call(
        "main",
        &[exact_js_vm_api::Value::str("Intl")],
        &[Shape::String],
        &Shape::String,
        &mut LocalHost,
    ) {
        CallOutcome::Settled(Ok(value)) => Outcome::Answer(value.as_str().unwrap().to_owned()),
        other => Outcome::Refused(format!("{other:?}")),
    };
    (outcome, units)
}

#[test]
fn a_program_answers_alike_with_and_without_the_unit_or_is_refused_by_name() {
    let mut findings = Vec::new();
    let mut counts = [0usize; 3];
    for access in ACCESSES {
        for declared in [false, true] {
            let program = source(access, false);
            let (with, units) = run(&program, declared, true);
            let (without, _) = run(&program, declared, false);
            let selected = units & BuiltinUnit::Intl as u32 != 0;
            match (&with, &without) {
                (Outcome::Answer(a), Outcome::Answer(b)) if a == b => counts[0] += 1,
                (Outcome::Answer(_), Outcome::Refused(why))
                    if selected && why == "builtin.unlinked Intl" =>
                {
                    counts[1] += 1
                }
                _ => findings.push(format!(
                    "{access} (declared {declared}): with {} / without {}",
                    describe(&with),
                    describe(&without)
                )),
            }
            // With declared locales, naming Intl elsewhere changes nothing.
            if declared {
                let (named, _) = run(&source(access, true), declared, true);
                match (&with, &named) {
                    (Outcome::Answer(a), Outcome::Answer(b)) if a == b => counts[2] += 1,
                    (Outcome::Refused(a), Outcome::Refused(b)) if a == b => counts[2] += 1,
                    _ => findings.push(format!(
                        "{access}: alone {} / with Intl named {}",
                        describe(&with),
                        describe(&named)
                    )),
                }
            }
        }
    }
    println!(
        "programs {}\tequal {}\trefused by name {}\tsame when Intl is named {}",
        ACCESSES.len() * 2,
        counts[0],
        counts[1],
        counts[2]
    );
    assert!(findings.is_empty(), "{}", findings.join("\n"));
}

fn describe(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Answer(a) => format!("answer {a:?}"),
        Outcome::Refused(r) => format!("refused {r}"),
    }
}
