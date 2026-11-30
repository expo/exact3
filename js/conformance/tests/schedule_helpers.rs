//! Every compiler helper as a program of fuel schedule 10 reaches it (LLP
//! 1189): bytecode of that schedule loads each helper with `CoreGlobal` and
//! calls it with every tuple of up to three arguments from a small range,
//! in a fork of one initialized realm. Each call's outcome, fuel and charge
//! must be the ones `images/schedule-10-helpers.tsv` holds, which the
//! engine whose newest schedule was 10 recorded (`record`): a helper gains
//! no behaviour and no price a later schedule gave it.
use exact_js_builtins_core::{method, resolve};
use exact_js_compile::compile_artifact_with_helpers;
use exact_js_conformance::LocalHost;
use exact_js_syntax::{parse, Mode};
use exact_js_vm::Realm;
use exact_js_vm_api::bytecode::{BytecodeArtifact, Constant, Function, Op};
use exact_js_vm_api::{JsRealm, Shape};
use sha2::{Digest, Sha256};

const FIXTURE: &str = "tests/images/schedule-10-helpers.tsv";

/// The argument values: nothing, an object, an array, two numbers and an
/// iterator record; the third argument takes the first, second and fifth.
const RANGE: usize = 6;
const THIRD: [usize; 3] = [0, 1, 4];

fn helpers() -> Vec<&'static str> {
    let group = resolve("global", b"\0delegateNext").unwrap() >> 8;
    (0..=255u16)
        .filter_map(|k| method((group << 8) | k))
        .map(|(_, name)| name)
        .filter(|name| name.starts_with('\0'))
        .collect()
}

fn tuples() -> Vec<Vec<usize>> {
    let mut out = vec![vec![]];
    for a in 0..RANGE {
        out.push(vec![a]);
        for b in 0..RANGE {
            out.push(vec![a, b]);
            for c in THIRD {
                out.push(vec![a, b, c]);
            }
        }
    }
    out
}

fn constant(artifact: &mut BytecodeArtifact, text: &[u8]) -> u32 {
    artifact.constants.push(Constant::String(text.to_vec()));
    artifact.constants.len() as u32 - 1
}

/// A program of schedule 10 with an export `p<i>` for each tuple, which
/// calls `helper` with it and answers `called`.
fn program(helper: &str, tuples: &[Vec<usize>]) -> Vec<u8> {
    let module = parse(
        "export function main() { return 'made'; }",
        Mode::Module,
        &Default::default(),
    )
    .unwrap();
    let mut artifact = compile_artifact_with_helpers(&module).unwrap();
    let name = constant(&mut artifact, helper.as_bytes());
    let record = constant(&mut artifact, b"\0iteratorRecord");
    let called = constant(&mut artifact, b"called");
    artifact.shapes.push(vec![]);
    let empty = artifact.shapes.len() as u32 - 1;
    for (i, tuple) in tuples.iter().enumerate() {
        let mut f = Function::new(&format!("p{i}"), 10);
        for (at, value) in tuple.iter().enumerate() {
            let reg = 1 + at as u32;
            match value {
                0 => f.emit(Op::LoadUndef, &[reg]),
                1 => f.emit(Op::NewObject, &[reg, empty]),
                2 => f.emit(Op::NewArray, &[reg]),
                3 => f.emit(Op::LoadInt, &[reg, 1]),
                4 => f.emit(Op::LoadInt, &[reg, 7]),
                _ => {
                    f.emit(Op::NewArray, &[9]);
                    f.emit(Op::CoreGlobal, &[8, record]);
                    f.emit(Op::Call, &[reg, 8, 9, 1])
                }
            };
        }
        f.emit(Op::CoreGlobal, &[0, name]);
        f.emit(Op::Call, &[5, 0, 1, tuple.len() as u32]);
        f.emit(Op::LoadConst, &[6, called]);
        f.emit(Op::Return, &[6]);
        artifact.functions.push(f);
    }
    let mut bytes = artifact.encode_for_authoring();
    bytes[8..12].copy_from_slice(&10u32.to_le_bytes());
    bytes
}

/// Each tuple's outcome, fuel and charge for `helper`.
fn readings(helper: &str) -> Vec<String> {
    let tuples = tuples();
    let code = Realm::verify_bytecode(&program(helper, &tuples)).unwrap();
    let mut base = Realm::new(Default::default(), Default::default());
    base.load(code).unwrap();
    let made = base.start_call("main", &[], &[], &Shape::String, &mut LocalHost);
    let snapshot = base.snapshot().unwrap_or_else(|e| panic!("{made:?} {e:?}"));
    tuples
        .iter()
        .enumerate()
        .map(|(i, tuple)| {
            let mut realm = Realm::fork(&snapshot).unwrap();
            let fuel = realm.fuel_spent();
            let outcome =
                realm.start_call(&format!("p{i}"), &[], &[], &Shape::String, &mut LocalHost);
            format!(
                "{tuple:?}\t{outcome:?}\t{}\t{}",
                realm.fuel_spent() - fuel,
                realm.charged_bytes()
            )
        })
        .collect()
}

fn line(helper: &str, readings: &[String]) -> String {
    let digest = Sha256::digest(readings.join("\n").as_bytes());
    let digest: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}\t{}\t{digest}", &helper[1..], readings.len())
}

#[test]
fn a_schedule_10_program_reaches_each_helper_as_schedule_10_left_it() {
    let recorded = std::fs::read_to_string(FIXTURE).unwrap();
    let helpers = helpers();
    assert_eq!(recorded.lines().count(), helpers.len());
    let mut findings = Vec::new();
    for (helper, recorded) in helpers.iter().zip(recorded.lines()) {
        let readings = readings(helper);
        if line(helper, &readings) != recorded {
            findings.push(format!("{}:\n{}", &helper[1..], readings.join("\n")));
        }
    }
    if let Some(path) = std::env::var_os("EXACT_JS_HELPER_READINGS") {
        std::fs::write(path, findings.join("\n")).unwrap();
    }
    let names: Vec<&str> = findings
        .iter()
        .map(|f| f.split(':').next().unwrap())
        .collect();
    assert!(
        findings.is_empty(),
        "{} helpers differ from the recording: {names:?} (EXACT_JS_HELPER_READINGS=<file> writes their readings)",
        findings.len()
    );
}

#[test]
#[ignore = "writes the recording from the tree it is built in, whose newest schedule must be 10"]
fn record() {
    let lines: Vec<String> = helpers()
        .iter()
        .map(|helper| line(helper, &readings(helper)))
        .collect();
    std::fs::write(FIXTURE, lines.join("\n") + "\n").unwrap();
    if let Some(path) = std::env::var_os("EXACT_JS_HELPER_READINGS") {
        let all: Vec<String> = helpers()
            .iter()
            .map(|helper| format!("{}:\n{}", &helper[1..], readings(helper).join("\n")))
            .collect();
        std::fs::write(path, all.join("\n")).unwrap();
    }
}
