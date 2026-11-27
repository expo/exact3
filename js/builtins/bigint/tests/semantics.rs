#![forbid(unsafe_code)]
//! BigInt results and the provider's debits, through compiled programs.
//!
//! Each case is an expression whose `String` value (or the name of what it
//! throws) and whose provider debits are stated beside it. The same check
//! runs over providers seeded with one wrong result or one changed debit,
//! and must refuse each of them.

use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_compile::compile_artifact;
use exact_js_syntax::{parse, Mode};
use exact_js_vm::{verify_with_units, BigIntMeter, BigIntOp, BigIntProvider, BuiltinResult, Realm};
use exact_js_vm_api::{CallOutcome, Host, HostArg, JsRealm, Limits, RequestId, Shape, Value};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

struct NoHost;
impl Host for NoHost {
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<exact_js_vm_api::HostValue, String> {
        Err("synchronous operation unavailable".into())
    }
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        unreachable!()
    }
}

/// Expression, its `String` value or the name of the error it throws, and
/// the units the provider debits while computing it.
const CASES: &[(&str, &str, u64)] = &[
    // Division truncates toward zero; a remainder takes the dividend's sign.
    ("7n / 2n", "3", 8),
    ("-7n / 2n", "-3", 9),
    ("7n / -2n", "-3", 9),
    ("-7n / -2n", "3", 8),
    ("7n % 2n", "1", 8),
    ("-7n % 2n", "-1", 9),
    ("7n % -2n", "1", 8),
    ("-7n % -2n", "-1", 9),
    ("(2n ** 100n + 1n) / -(2n ** 64n)", "-68719476736", 638),
    ("-(2n ** 100n + 5n) % (2n ** 64n)", "-5", 607),
    ("1n / 0n", "RangeError", 1),
    ("0n % 3n", "0", 2),
    // Shifts by huge and negative counts.
    ("1n << 100n", "1267650600228229401496703205376", 138),
    ("(2n ** 100n) >> 99n", "2", 58),
    ("1n << -1n", "0", 2),
    ("5n >> -2n", "20", 11),
    ("-5n >> 1n", "-3", 9),
    ("-1n >> 1000n", "-1", 7),
    ("1n >> (2n ** 64n)", "0", 36),
    ("-1n >> (2n ** 64n)", "-1", 41),
    ("0n << (2n ** 64n)", "0", 35),
    ("1n << (2n ** 64n)", "RangeError", 36),
    ("1n << (1n << 40n)", "RangeError", 8),
    ("2n ** (2n ** 64n)", "RangeError", 36),
    ("2n ** -1n", "RangeError", 2),
    // asIntN and asUintN.
    ("BigInt.asIntN(8, 255n)", "-1", 9),
    ("BigInt.asIntN(8, 128n)", "-128", 15),
    ("BigInt.asIntN(8, 127n)", "127", 11),
    ("BigInt.asUintN(8, -1n)", "255", 14),
    ("BigInt.asIntN(0, 5n)", "0", 1),
    ("BigInt.asUintN(64, -1n)", "18446744073709551615", 79),
    ("BigInt.asIntN(64, 2n ** 63n)", "-9223372036854775808", 115),
    ("BigInt.asIntN(65, 2n ** 64n)", "-18446744073709551616", 119),
    ("BigInt.asUintN(-1, 1n)", "RangeError", 0),
    ("BigInt.asIntN(2 ** 53, 1n)", "RangeError", 0),
    ("BigInt.asUintN(2 ** 53 - 1, 5n)", "5", 5),
    ("BigInt.asUintN(2 ** 53 - 1, -1n)", "RangeError", 1),
    ("BigInt.asIntN(8, true)", "1", 5),
    // Formatting and parsing in a radix.
    ("(255n).toString(16)", "ff", 7),
    ("(-255n).toString(2)", "-11111111", 26),
    ("(2n ** 64n).toString(36)", "3w5e11264sgsg", 82),
    ("(3n ** 40n).toString(7)", "30523646105135412104214", 108),
    ("(0n).toString(7)", "0", 0),
    ("(10n).toString(37)", "RangeError", 0),
    ("(10n).toString(1)", "RangeError", 0),
    ("BigInt(' 0x1f ')", "31", 16),
    ("BigInt('0b101')", "5", 14),
    ("BigInt('-12345678901234567890')", "-12345678901234567890", 142),
    ("BigInt('')", "0", 0),
    ("BigInt('1n')", "SyntaxError", 3),
    ("BigInt('-0x1')", "SyntaxError", 5),
    // Mixed comparison: a String is read by StringToBigInt, so text that
    // is not an integer is unordered, and a Number by its exact value.
    ("1n < 2", "true", 0),
    ("2n > 1.5", "true", 0),
    ("1n < '2'", "true", 2),
    ("1n < '2.5'", "false", 4),
    ("1n > '2.5'", "false", 4),
    ("1n >= 'x'", "false", 1),
    ("1n == '1'", "true", 2),
    ("1n == '1.5'", "false", 4),
    ("9007199254740993n > '9007199254740993'", "false", 53),
    ("9007199254740993n > 9007199254740992", "true", 3),
    ("1n < NaN", "false", 0),
    ("1n < Infinity", "true", 0),
    ("-1n > -Infinity", "true", 0),
    ("0n == -0", "true", 0),
    ("2n ** 64n > 1e19", "true", 35),
    // Number conversion rounds to nearest, ties to even.
    ("Number(2n ** 64n)", "18446744073709552000", 39),
    ("Number(2n ** 53n + 1n)", "9007199254740992", 43),
    ("Number(2n ** 53n + 3n)", "9007199254740996", 43),
    ("Number(-(2n ** 1024n))", "-Infinity", 597),
    ("BigInt(1e21)", "1000000000000000000000", 86),
    ("BigInt(0.5)", "RangeError", 0),
    ("BigInt(-0)", "0", 0),
    ("BigInt(true)", "1", 4),
    // ++, -- and ~ keep a BigInt in its type.
    ("(() => { let i = 0n; for (let k = 0; k < 3; k++) i++; return i; })()", "3", 14),
    ("(() => { let x = 1n; return x++; })()", "1", 8),
    ("(() => { let x = 1n; x++; return typeof x; })()", "bigint", 4),
    ("(() => { let x = 5n; return --x; })()", "4", 8),
    ("(() => { let x = 0n; x--; return x; })()", "-1", 7),
    ("(() => { let x = { valueOf() { return 3n; } }; return ++x; })()", "4", 8),
    ("(() => { let x = '5'; x++; return x; })()", "6", 0),
    ("~5n", "-6", 17),
    ("~-1n", "0", 12),
    ("~0n", "-1", 16),
    ("~(2n ** 64n)", "-18446744073709551617", 131),
    ("~'3'", "-4", 0),
    ("~1.5", "-2", 0),
    ("1n + 1", "TypeError", 0),
    ("(() => { let s = Symbol(); return ++s; })()", "TypeError", 0),
    // A literal reaches the intrinsic whatever the global holds.
    ("0x10n", "16", 7),
    ("0b101n", "5", 4),
    ("0o17n", "15", 7),
    ("1_000n", "1000", 13),
    ("18446744073709551616n", "18446744073709551616", 74),
    (
        "(() => { const saved = globalThis.BigInt; globalThis.BigInt = function () { return 0; }; const v = 5n; globalThis.BigInt = saved; return typeof v; })()",
        "bigint",
        0,
    ),
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Seed {
    None,
    /// A quotient or remainder with its sign flipped.
    DivisionSign,
    /// A right shift by a negative count that shifts right.
    ShiftDirection,
    /// `asIntN` read as `asUintN`.
    Truncation,
    /// Radix digits in upper case.
    RadixCase,
    /// A Number converted with truncation instead of rounding.
    NumberRounding,
    /// One more unit debited per operand decoded by `binary`.
    Debit,
}

struct Probe {
    seed: Seed,
    debits: AtomicU64,
    /// The largest result, in limbs, the realm allowed `binary`.
    maximum: AtomicUsize,
}

impl Probe {
    fn meter<'a, 'b>(
        &'a self,
        meter: &'a mut BigIntMeter<'b>,
    ) -> impl FnMut(u64) -> BuiltinResult<()> + use<'a, 'b> {
        move |n| {
            self.debits.fetch_add(n, Relaxed);
            meter(n)
        }
    }
}

fn negate(mut bytes: Vec<u8>) -> Vec<u8> {
    if bytes.len() > 4 {
        bytes[0] ^= 1;
    }
    bytes
}

impl BigIntProvider for Probe {
    fn parse(&self, text: &[u8], meter: &mut BigIntMeter<'_>) -> BuiltinResult<Option<Vec<u8>>> {
        BigInts.parse(text, &mut self.meter(meter))
    }
    fn format(
        &self,
        value: &[u8],
        radix: u32,
        meter: &mut BigIntMeter<'_>,
    ) -> BuiltinResult<Vec<u8>> {
        let text = BigInts.format(value, radix, &mut self.meter(meter))?;
        Ok(if self.seed == Seed::RadixCase {
            text.to_ascii_uppercase()
        } else {
            text
        })
    }
    fn from_number(&self, number: f64, meter: &mut BigIntMeter<'_>) -> BuiltinResult<Vec<u8>> {
        BigInts.from_number(number, &mut self.meter(meter))
    }
    fn to_number(&self, value: &[u8], meter: &mut BigIntMeter<'_>) -> BuiltinResult<f64> {
        let number = BigInts.to_number(value, &mut self.meter(meter))?;
        if self.seed == Seed::NumberRounding && (8..=20).contains(&value.len()) {
            let magnitude = value[4..].chunks(4).rev().fold(0u128, |m, w| {
                m << 32 | u128::from(u32::from_le_bytes(w.try_into().unwrap()))
            });
            let drop = (128 - magnitude.leading_zeros()).saturating_sub(53);
            let truncated = (magnitude >> drop << drop) as f64;
            return Ok(if value[0] == 1 { -truncated } else { truncated });
        }
        Ok(number)
    }
    fn binary(
        &self,
        op: BigIntOp,
        left: &[u8],
        right: &[u8],
        maximum: usize,
        meter: &mut BigIntMeter<'_>,
    ) -> BuiltinResult<Vec<u8>> {
        self.maximum.fetch_max(maximum, Relaxed);
        let mut meter = self.meter(meter);
        if self.seed == Seed::Debit {
            meter(2)?;
        }
        let shift_right = matches!(op, BigIntOp::LeftShift) && right.first() == Some(&1);
        if self.seed == Seed::ShiftDirection && shift_right {
            return BigInts.binary(
                BigIntOp::LeftShift,
                left,
                &negate(right.to_vec()),
                maximum,
                &mut meter,
            );
        }
        let result = BigInts.binary(op, left, right, maximum, &mut meter)?;
        Ok(match op {
            BigIntOp::Divide | BigIntOp::Remainder if self.seed == Seed::DivisionSign => {
                negate(result)
            }
            _ => result,
        })
    }
    fn truncate(
        &self,
        bits: u64,
        signed: bool,
        value: &[u8],
        maximum: usize,
        meter: &mut BigIntMeter<'_>,
    ) -> BuiltinResult<Vec<u8>> {
        let signed = signed && self.seed != Seed::Truncation;
        BigInts.truncate(bits, signed, value, maximum, &mut self.meter(meter))
    }
}

fn program() -> (u32, exact_js_vm::VerifiedBytecode) {
    let mut source = String::new();
    for (i, (expression, _, _)) in CASES.iter().enumerate() {
        source += &format!(
            "export function c{i}() {{ try {{ return String({expression}); }} catch (e) {{ return e.constructor.name; }} }}\n"
        );
    }
    let module = parse(&source, Mode::Module, &Default::default()).unwrap();
    let artifact = compile_artifact(&module).unwrap();
    let code = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    (artifact.required_units, code)
}

fn realm(provider: &'static Probe, limits: Limits) -> Realm {
    Realm::with_builtins(limits, Default::default(), &BigIntTypedArrays)
        .with_bigint_provider(provider)
}

/// Every case whose value or provider debits differ from the table.
fn failures(seed: Seed) -> Vec<String> {
    let (_, code) = program();
    let mut failures = Vec::new();
    for (i, &(expression, expected, debits)) in CASES.iter().enumerate() {
        let probe: &'static Probe = Box::leak(Box::new(Probe {
            seed,
            debits: AtomicU64::new(0),
            maximum: AtomicUsize::new(0),
        }));
        let mut r = realm(probe, Limits::default());
        r.load(code.clone()).unwrap();
        let outcome = r.start_call(&format!("c{i}"), &[], &[], &Shape::String, &mut NoHost);
        let spent = probe.debits.load(Relaxed);
        if outcome != CallOutcome::Settled(Ok(Value::str(expected))) || spent != debits {
            failures.push(format!(
                "{expression}: {outcome:?} with {spent} debits, not {expected} with {debits}"
            ));
        }
    }
    failures
}

#[test]
fn seeded_results_and_debits_match_the_table() {
    let failures = failures(Seed::None);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    for seed in [
        Seed::DivisionSign,
        Seed::ShiftDirection,
        Seed::Truncation,
        Seed::RadixCase,
        Seed::NumberRounding,
        Seed::Debit,
    ] {
        let refused = self::failures(seed);
        assert!(!refused.is_empty(), "{seed:?} was not refused");
        eprintln!(
            "{seed:?}: {} cases refused, first {}",
            refused.len(),
            refused[0]
        );
    }
}

/// The provider's result may take only what the realm has left after the
/// operand copies it makes, never the whole cap.
fn scratch_within_heap(maximum: usize, operands: usize, heap: usize, charged: usize) -> bool {
    maximum * 4 + operands + charged <= heap
}

#[test]
fn seeded_scratch_is_reserved_within_what_the_realm_has_left() {
    let source = "export function grow() { const x = 1n << 320000n; return String(x * 3n > x); }
        export function next() { return String(2n ** 3n); }";
    let module = parse(source, Mode::Module, &Default::default()).unwrap();
    let artifact = compile_artifact(&module).unwrap();
    let code = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    let heap = 512 * 1024;
    let probe: &'static Probe = Box::leak(Box::new(Probe {
        seed: Seed::None,
        debits: AtomicU64::new(0),
        maximum: AtomicUsize::new(0),
    }));
    let limits = Limits {
        heap_bytes: heap,
        ..Default::default()
    };
    let mut r = realm(probe, limits);
    r.load(code).unwrap();
    let charged = r.charged_bytes();
    let call = |r: &mut Realm, name| r.start_call(name, &[], &[], &Shape::String, &mut NoHost);
    assert_eq!(
        call(&mut r, "grow"),
        CallOutcome::Settled(Ok(Value::str("true")))
    );
    let maximum = probe.maximum.load(Relaxed);
    // The largest grant came for `x * 3n`, after `x` existed.
    let operand = 40_004;
    assert!(
        scratch_within_heap(maximum, operand + 8, heap, charged + operand),
        "{maximum}"
    );
    // Seed: the whole cap, as the realm granted before, is refused.
    assert!(!scratch_within_heap(
        heap / 4,
        operand + 8,
        heap,
        charged + operand
    ));
    // A result larger than the realm can hold throws, and the realm lives.
    let big = "export function f() { try { return String(1n << 8000000n); } catch (e) { return e.constructor.name; } }";
    let module = parse(big, Mode::Module, &Default::default()).unwrap();
    let artifact = compile_artifact(&module).unwrap();
    let code = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    let mut r = realm(probe, limits);
    r.load(code).unwrap();
    assert_eq!(
        call(&mut r, "f"),
        CallOutcome::Settled(Ok(Value::str("RangeError")))
    );
    assert_eq!(
        call(&mut r, "f"),
        CallOutcome::Settled(Ok(Value::str("RangeError")))
    );
}

#[test]
fn seeded_nan_start_is_zero_in_the_64_bit_views() {
    let source = "export function f() {
        const a = new BigInt64Array([1n, 2n, 3n]);
        const b = new BigUint64Array(3);
        b.fill(7n, NaN);
        return [a.slice(NaN).length, a.subarray('x').length, a.slice(NaN, NaN).length, b[0]].join();
    }";
    let module = parse(source, Mode::Module, &Default::default()).unwrap();
    let artifact = compile_artifact(&module).unwrap();
    let code = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    let probe: &'static Probe = Box::leak(Box::new(Probe {
        seed: Seed::None,
        debits: AtomicU64::new(0),
        maximum: AtomicUsize::new(0),
    }));
    let mut r = realm(probe, Limits::default());
    r.load(code).unwrap();
    let outcome = r.start_call("f", &[], &[], &Shape::String, &mut NoHost);
    // Seed: NaN read as the end gives "0,0,0,0".
    assert_ne!(outcome, CallOutcome::Settled(Ok(Value::str("0,0,0,0"))));
    assert_eq!(outcome, CallOutcome::Settled(Ok(Value::str("3,3,0,7"))));
}
