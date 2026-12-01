//! The price of `String.prototype.normalize` in a realm (LLP 1189 §6.1): a
//! program of fuel schedule 10 spends and charges what it did before the
//! unit's tables were a trie, a program of the current schedule pays the
//! quick check first, the seam answers the receiver when the unit reports a
//! string already in its form, and a program that normalizes stops alike at
//! fuel cuts however its realm was made.
#![forbid(unsafe_code)]
use exact_js_compile::compile_artifact;
use exact_js_conformance::LocalHost;
use exact_js_normalize::Unicode18;
use exact_js_syntax::{parse, Mode};
use exact_js_vm::{
    verify_with_units, BuiltinResult, NormalizeForm, NormalizeMeter, NormalizeProvider, Realm,
    VerifiedBytecode,
};
use exact_js_vm_api::{
    bytecode::FUEL_VERSION, CallOutcome, Failure, JsRealm, LimitKind, Limits, Shape, Value,
};

/// A module whose `setup` builds `S` from `count` copies of `unit`.
fn source(unit: &str, count: usize, main: &str) -> String {
    format!(
        "let S; export function setup() {{ S = '{unit}'.repeat({count}); }}
                     export function main() {{ {main} }}"
    )
}

/// The program this compiler writes for `source`, of the current schedule.
fn compiled(source: &str) -> VerifiedBytecode {
    let module = parse(source, Mode::Module, &Default::default()).unwrap();
    let artifact = compile_artifact(&module).unwrap();
    verify_with_units(&artifact.encode(), artifact.required_units).unwrap()
}

/// What `main` answers, the fuel it spends and the bytes then charged, in a
/// realm that has run `setup`.
fn reading(provider: &'static dyn NormalizeProvider, code: VerifiedBytecode) -> (f64, u64, usize) {
    let limits = Limits {
        call_fuel: 1 << 40,
        ..Limits::default()
    };
    let mut realm = Realm::new(limits, Default::default()).with_normalizer(provider);
    realm.load(code).unwrap();
    realm.start_call("setup", &[], &[], &Shape::Unit, &mut LocalHost);
    let fuel = realm.fuel_spent();
    let CallOutcome::Settled(Ok(Value::Number(answer))) =
        realm.start_call("main", &[], &[], &Shape::Number, &mut LocalHost)
    else {
        panic!("main did not answer a number")
    };
    (answer, realm.fuel_spent() - fuel, realm.charged_bytes())
}

/// A digest of the form, so a wrong answer shows beside a wrong price.
fn digest(form: &str) -> String {
    format!(
        "const n = S.normalize('{form}'); let h = n.length; for (let i = 0; i < n.length; i += 97) h = (h * 31 + n.charCodeAt(i)) | 0; return h;"
    )
}

/// Readings taken with the bisected tables this unit had, of the programs
/// the compiler of fuel schedule 10 wrote for `source` and `digest`: the
/// answer's digest, the fuel and the charge. The seed is the price of a
/// later schedule, which is lower.
const READINGS: &[(&str, usize, &str, f64, u64, usize)] = &[
    ("k", 7, "NFD", 324.0, 256, 231_805),
    ("\\u00e9", 7, "NFKC", 450.0, 355, 231_817),
    ("e\\u0301", 3000, "NFC", -2_045_350_575.0, 183_860, 177_353),
    (
        "\\u1e69\\u0323\\u0307",
        3000,
        "NFD",
        268_652_483.0,
        2_869_252,
        211_293,
    ),
    (
        "\\ud55c\\uae00",
        3000,
        "NFKD",
        -1_972_420_304.0,
        3_526_748,
        235_293,
    ),
    (
        "\\ufdfa\\u2126",
        3000,
        "NFKC",
        -699_821_306.0,
        34_183_338,
        288_729,
    ),
    (
        "a\\u0315\\u0300\\u05ae\\u0300b",
        3000,
        "NFKC",
        -584_529_167.0,
        3_007_582,
        237_333,
    ),
    ("\\ud800x", 7, "NFD", 55_730.0, 353, 231_817),
];

/// Each reading's program as the compiler of fuel schedule 10 encoded it:
/// the unit, the count, the form and the bytes.
const SCHEDULE_10: &str = include_str!("images/schedule-10-normalize.tsv");

#[test]
fn seeded_a_program_of_schedule_10_spends_what_it_spent() {
    recorded_prices(
        SCHEDULE_10,
        10,
        &READINGS.iter().map(|r| (r.4, r.5)).collect::<Vec<_>>(),
    );
}

#[test]
fn a_program_of_schedule_11_keeps_its_recorded_price() {
    recorded_prices(
        include_str!("images/schedule-11-normalize.tsv"),
        11,
        SCHEDULE_11_PRICES,
    );
}

fn recorded_prices(programs: &str, schedule: u32, prices: &[(u64, usize)]) {
    let programs: Vec<&str> = programs.lines().collect();
    assert_eq!(programs.len(), READINGS.len());
    for ((line, &(unit, count, form, answer, ..)), &(fuel, charge)) in
        programs.iter().zip(READINGS).zip(prices)
    {
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(fields[..3], [unit, count.to_string().as_str(), form]);
        let bytes: Vec<u8> = (0..fields[3].len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&fields[3][i..i + 2], 16).unwrap())
            .collect();
        assert_eq!(
            bytes[8..12],
            schedule.to_le_bytes(),
            "the program's schedule"
        );
        let units = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
        let code = verify_with_units(&bytes, units).unwrap();
        assert_eq!(
            reading(&Unicode18, code),
            (answer, fuel, charge),
            "{form} of {count} of {unit}"
        );
    }
}

/// The fuel and the charge of the same strings compiled by schedule 11, under the schedule that checks a string first, in the
/// order of `READINGS`. The seed is the price without the check.
const SCHEDULE_11_PRICES: &[(u64, usize)] = &[
    (184, 180_477),
    (185, 180_485),
    (148_861, 196_173),
    (2_795_272, 209_541),
    (3_449_768, 233_541),
    (33_968_358, 286_977),
    (2_900_621, 235_809),
    (200, 180_485),
];

/// The same answers and heap charges under schedule 12. The digest loop
/// hoists its numeric operands and branches from its test.
const CHECKED: &[(u64, usize)] = &[
    (181, 180_477),
    (182, 180_485),
    (148_648, 196_173),
    (2_794_191, 209_541),
    (3_448_470, 233_541),
    (33_964_246, 286_977),
    (2_899_540, 235_809),
    (197, 180_485),
];

#[test]
fn seeded_a_program_of_this_schedule_pays_for_the_check_first() {
    assert_eq!(
        FUEL_VERSION, 12,
        "take the readings again under the new schedule"
    );
    assert_eq!(CHECKED.len(), READINGS.len());
    for (&(unit, count, form, answer, ..), &(fuel, charge)) in READINGS.iter().zip(CHECKED) {
        assert_eq!(
            reading(&Unicode18, compiled(&source(unit, count, &digest(form)))),
            (answer, fuel, charge),
            "{form} of {count} of {unit}"
        );
    }
}

/// Reports every string in its form already, and refuses a schedule other
/// than the program's.
struct InForm;

impl NormalizeProvider for InForm {
    fn normalize(
        &self,
        _: &[u16],
        _: NormalizeForm,
        meter: &mut NormalizeMeter<'_>,
    ) -> BuiltinResult<Option<Vec<u16>>> {
        assert_eq!(meter.schedule(), FUEL_VERSION);
        Ok(None)
    }
}

#[test]
fn seeded_a_string_reported_in_its_form_is_answered_as_the_receiver() {
    let same = "return S.normalize('NFC') === S ? 1 : 0;";
    let code = compiled(&source("e\\u0301", 20_000, same));
    let (answer, _, held) = reading(&InForm, code.clone());
    assert_eq!(answer, 1.0);
    // The seed: the unit's own answer under this schedule is a new string,
    // which is charged.
    let (answer, _, charge) = reading(&Unicode18, code);
    assert_eq!(answer, 0.0);
    assert!(charge >= held + 40_000, "{charge} over {held}");
}

/// `S` is in its form and its code units 4,095 and 4,096 are one pair, so
/// the check's second payment is made at the pair's second half; the check
/// refuses `T`, which the algorithm then forms.
const STRADDLING: &str = "let S, T;
export function build() { S = 'a'.repeat(4095) + '\\ud83d\\ude00b'; T = 'e\\u0301'.repeat(3); return 'built'; }
export function both() {
  build();
  const n = S.normalize('NFC'), m = T.normalize('NFC');
  return [n === S, n.length, m === T, m.length, m.charCodeAt(0)].join();
}";

/// What `export` answers, as text with a limit named by its kind, the fuel
/// it spends and the bytes then charged.
fn spent(realm: &mut Realm, export: &str) -> (String, u64, usize) {
    let before = realm.fuel_spent();
    let answer = match realm.start_call(export, &[], &[], &Shape::String, &mut LocalHost) {
        CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
        CallOutcome::Settled(Err(Failure::Limit(kind))) => format!("limit {kind:?}"),
        other => format!("{other:?}"),
    };
    (answer, realm.fuel_spent() - before, realm.charged_bytes())
}

/// Refuses at its entry, so a call's fuel is what the seam spends before
/// the unit's first payment.
struct Refusing;

impl NormalizeProvider for Refusing {
    fn normalize(
        &self,
        _: &[u16],
        _: NormalizeForm,
        _: &mut NormalizeMeter<'_>,
    ) -> BuiltinResult<Option<Vec<u16>>> {
        Err(Failure::Limit(LimitKind::Heap))
    }
}

/// At a fuel budget between the cost of building the strings and one past
/// the cost of building and normalizing them, the program either stops at
/// the fuel limit, retiring the realm, or gives the full answer at the full
/// price: alike in a realm loaded under that budget, in one restored from
/// its image and in a fork of it. The budgets are every sixty-first, every
/// one about the check's two payments for `S`, the second of which begins
/// at the pair's second half, and every one about the full price.
#[test]
fn a_program_that_normalizes_stops_alike_at_fuel_cuts() {
    let code = compiled(STRADDLING);
    let made = |provider: &'static dyn NormalizeProvider, call_fuel: u64| {
        let limits = Limits {
            call_fuel,
            ..Limits::default()
        };
        let mut realm = Realm::new(limits, Default::default()).with_normalizer(provider);
        realm.load(code.clone()).map(|()| (realm, limits))
    };
    let under = |call_fuel: u64| made(&Unicode18, call_fuel).unwrap();
    let built = spent(&mut under(1 << 24).0, "build").1;
    let whole = spent(&mut under(1 << 24).0, "both");
    assert_eq!(whole.0, "true,4098,false,3,233");
    // The check pays for 4,096 code units, then for two, at four units a
    // unit of fuel: the budget `second` meets the first payment alone.
    let second = spent(&mut made(&Refusing, 1 << 24).unwrap().0, "both").1 + 1024;
    assert!(built < second - 1024 && second + 1 < whole.1);
    let about = |at: u64| at - 16..=at + 16;
    let budgets = (built..=whole.1 + 1)
        .filter(|budget| (budget - built) % 61 == 0 || about(second).contains(budget))
        .filter(|budget| !about(whole.1).contains(budget))
        .chain(about(whole.1));
    for budget in budgets {
        let (mut realm, limits) = under(budget);
        let image = Realm::encode_snapshot(&realm.snapshot().unwrap());
        let providers = under(budget).0.providers();
        let mut again = Realm::from_checkpoint_with_providers(&image, limits, providers).unwrap();
        let mut fork = Realm::fork(&realm.snapshot().unwrap()).unwrap();
        let got = spent(&mut realm, "both");
        assert_eq!(spent(&mut again, "both"), got, "restored at {budget}");
        assert_eq!(spent(&mut fork, "both"), got, "fork at {budget}");
        if budget < whole.1 {
            assert_eq!(got.0, "limit Fuel", "at {budget}");
            assert!(realm.is_retired() && again.is_retired() && fork.is_retired());
            assert_eq!(got.1, budget);
        } else {
            assert_eq!(got, whole, "at {budget}");
        }
    }
}
