//! LLP 1208 D5 Bar 6: the `.ibc` bytes `IbexEngine` loads. Every malformed artifact in a
//! deterministic corpus (each prefix, a flipped magic or version bit, a wrong format version,
//! an oversized header field or length prefix, bytes appended after the last section) is
//! refused at load with `RuntimeFault::InvalidBytecode`, before any VM exists; 256 seeded
//! random mutations each end in an answer or a typed fault, without a panic and each within
//! five seconds of wall time; and the valid artifact still answers on the same engine
//! afterwards. A capability manifest and the legacy debug entry stride end where the loader
//! says, so one byte more is refused after either.
//!
//! The corpus is a law over a loader ([`malformed_accepted`]), so a loader that forgives a
//! wrong version, or verifies only the header and sections, is refused by name.
use exact_js_api::{BytecodeFormat, CompiledModule, EngineConfig, JsEngine, RuntimeFault};
use exact_js_ibex::{verify_ibc_bytes, IbexEngine};
use exact_js_ibex_compile::compile_module;
use exact_plan::Value as PlanValue;
use ibex_bc::format::{
    FuncBuild, ModuleBuilder, FUNC_META_SIZE, HEADER_SIZE, IBC_MAGIC, IBC_VERSION,
};
use ibex_bc::{
    verify_module_header, Opcode, FUNC_DEBUG_ENTRY_SIZE, IBC_FLAG_CAP_MANIFEST,
    IBC_FLAG_DEBUG_FUNC_FILE, IBC_FLAG_HAS_DEBUG, LEGACY_FUNC_DEBUG_ENTRY_SIZE,
};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

/// A module with strings, an object and an array literal, a loop, a handler and a line table,
/// so the corpus crosses the bounds of each section it fills.
const SOURCE: &str = r#"export function run(x) {
  const table = { a: 1.5, b: "two" };
  const list = [1, 2, 3];
  let acc = 0;
  for (let i = 0; i < (x & 7); i++) acc += list[i % 3] * 3 + 1;
  try { if (x < 0) throw new Error("negative"); } catch (e) { acc = -1; }
  return acc + table.a + table.b.length;
}
"#;

/// `run(3)`: `4 + 7 + 10 + 1.5 + 3`.
const ANSWER: f64 = 25.5;

/// Random mutations, each a deterministic function of the seed below.
const MUTATIONS: usize = 256;

fn valid() -> Vec<u8> {
    compile_module("fuzz.js", SOURCE)
        .expect("the corpus module compiles")
        .bytes
        .to_vec()
}

fn module(bytes: Vec<u8>) -> CompiledModule {
    CompiledModule {
        name: "fuzz.ibc".into(),
        format: BytecodeFormat::Ibex,
        bytes: bytes.into(),
    }
}

fn config() -> EngineConfig {
    EngineConfig {
        memory_limit_bytes: 4 << 20,
        runaway_timeout_ms: 100,
        ..EngineConfig::default()
    }
}

fn call(engine: &mut IbexEngine, bytes: Vec<u8>) -> Result<f64, RuntimeFault> {
    let out = engine.call_stateless(&module(bytes), "run", &[PlanValue::Number(3.0)], None)?;
    match PlanValue::from_bytes(&out.value_bytes) {
        Ok(PlanValue::Number(n)) => Ok(n),
        other => Err(RuntimeFault::RuntimeError {
            detail: format!("answer {other:?} is not a number"),
        }),
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn with_u32(bytes: &[u8], at: usize, value: u32) -> Vec<u8> {
    let mut out = bytes.to_vec();
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    out
}

/// The header's `u32` fields after magic, version and flags, by name and offset.
const HEADER_FIELDS: [(&str, usize); 15] = [
    ("num_functions", 8),
    ("entry_func", 12),
    ("strings_off", 16),
    ("num_strings", 20),
    ("consts_off", 24),
    ("num_consts", 28),
    ("obj_tmpls_off", 32),
    ("num_obj_tmpls", 36),
    ("arr_tmpls_off", 40),
    ("num_arr_tmpls", 44),
    ("funcs_off", 48),
    ("code_off", 52),
    ("code_len", 56),
    ("exc_off", 60),
    ("num_exc", 64),
];

/// Every malformed artifact the corpus holds, by name.
fn corpus(valid: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut cases = Vec::new();
    for cut in 0..valid.len() {
        cases.push((format!("prefix of {cut} bytes"), valid[..cut].to_vec()));
    }
    for bit in 0..48 {
        let mut flipped = valid.to_vec();
        flipped[bit / 8] ^= 1 << (bit % 8);
        let field = if bit < 32 { "magic" } else { "version" };
        cases.push((format!("{field} bit {bit} flipped"), flipped));
    }
    for version in [0, IBC_VERSION + 1, 0x0100, u16::MAX] {
        let mut wrong = valid.to_vec();
        wrong[4..6].copy_from_slice(&version.to_le_bytes());
        cases.push((format!("version {version}"), wrong));
    }
    let len = valid.len() as u32;
    for (field, at) in HEADER_FIELDS {
        for value in [u32::MAX, 0x8000_0000, len + 1] {
            // An index or count may legitimately be any value up to the section's size.
            if field == "entry_func" && value == len + 1 {
                continue;
            }
            cases.push((format!("{field} = {value}"), with_u32(valid, at, value)));
        }
    }
    // Each string's byte length is a prefix the string table trusts.
    let (strings_off, strings) = (u32_at(valid, 16) as usize, u32_at(valid, 20) as usize);
    for index in 0..strings {
        let at = strings_off + index * 16 + 4;
        cases.push((
            format!("string {index} length u32::MAX"),
            with_u32(valid, at, u32::MAX),
        ));
    }
    // The debug section's entry count follows the function table.
    let debug = u32_at(valid, 48) as usize + u32_at(valid, 8) as usize * 32;
    cases.push((
        "debug entries u32::MAX".into(),
        with_u32(valid, debug + 4, u32::MAX),
    ));
    for extra in [1usize, 7, 64] {
        let mut longer = valid.to_vec();
        longer.extend((0..extra).map(|i| (i * 37 + 11) as u8));
        cases.push((format!("{extra} trailing bytes"), longer));
    }
    cases
}

/// The corpus cases `load` accepts or refuses with a fault other than `InvalidBytecode`, and
/// the valid artifact if it refuses that.
fn malformed_accepted(
    valid: &[u8],
    load: &mut dyn FnMut(&[u8]) -> Result<(), RuntimeFault>,
) -> Vec<String> {
    let mut wrong: Vec<String> = corpus(valid)
        .into_iter()
        .filter_map(|(name, bytes)| match load(&bytes) {
            Err(RuntimeFault::InvalidBytecode { .. }) => None,
            other => Some(format!("{name}: {other:?}")),
        })
        .collect();
    if let Err(fault) = load(valid) {
        wrong.push(format!("the valid artifact: {fault:?}"));
    }
    wrong
}

#[test]
fn every_malformed_artifact_is_refused_at_load_and_the_valid_one_still_runs() {
    let valid = valid();
    assert_eq!(&valid[..4], &IBC_MAGIC);
    assert_eq!(u16::from_le_bytes([valid[4], valid[5]]), IBC_VERSION);
    assert!(valid.len() > HEADER_SIZE);
    // Every section the corpus names is present in the module.
    for field in ["num_strings", "num_exc", "num_functions"] {
        let at = HEADER_FIELDS
            .iter()
            .find(|(name, _)| *name == field)
            .unwrap()
            .1;
        assert!(u32_at(&valid, at) > 0, "{field} is empty");
    }
    let cases = corpus(&valid).len();
    assert!(cases > valid.len() + 100, "{cases} cases");

    let mut engine = IbexEngine::new(config()).unwrap();
    let wrong = malformed_accepted(&valid, &mut |bytes| verify_ibc_bytes(bytes));
    assert!(wrong.is_empty(), "{wrong:#?}");
    let wrong = malformed_accepted(&valid, &mut |bytes| {
        call(&mut engine, bytes.to_vec()).map(drop)
    });
    assert!(wrong.is_empty(), "{wrong:#?}");
    // A refusal at load leaves the engine as it was: the valid artifact answers on it.
    assert_eq!(call(&mut engine, valid.clone()), Ok(ANSWER));
    assert!(!engine.replace_retired_runtime());
}

/// Seed: a loader that forgives a wrong format version (it rewrites the version before
/// verifying) is refused for each wrong version in the corpus, and for nothing else.
#[test]
fn a_loader_that_forgives_a_wrong_version_is_refused() {
    let valid = valid();
    let mut engine = IbexEngine::new(config()).unwrap();
    let wrong = malformed_accepted(&valid, &mut |bytes| {
        let mut forgiven = bytes.to_vec();
        if forgiven.len() >= 6 {
            forgiven[4..6].copy_from_slice(&IBC_VERSION.to_le_bytes());
        }
        call(&mut engine, forgiven).map(drop)
    });
    let named: Vec<&str> = wrong
        .iter()
        .map(|line| line.split(':').next().unwrap())
        .collect();
    assert_eq!(
        named,
        [
            "version bit 32 flipped",
            "version bit 33 flipped",
            "version bit 34 flipped",
            "version bit 35 flipped",
            "version bit 36 flipped",
            "version bit 37 flipped",
            "version bit 38 flipped",
            "version bit 39 flipped",
            "version bit 40 flipped",
            "version bit 41 flipped",
            "version bit 42 flipped",
            "version bit 43 flipped",
            "version bit 44 flipped",
            "version bit 45 flipped",
            "version bit 46 flipped",
            "version bit 47 flipped",
            "version 0",
            "version 2",
            "version 256",
            "version 65535",
        ],
        "{wrong:#?}"
    );
    assert!(
        wrong.iter().all(|line| line.contains("Ok(())")),
        "{wrong:#?}"
    );
}

/// Seed: the header and section verifier alone (`ibex_bc::verify_module_header`) accepts
/// bytes appended after the last section; the law names exactly those cases.
#[test]
fn a_loader_that_ignores_trailing_bytes_is_refused() {
    let valid = valid();
    let wrong = malformed_accepted(&valid, &mut |bytes| {
        ibex_bc::verify_module_header(bytes)
            .map(drop)
            .map_err(|error| RuntimeFault::InvalidBytecode {
                detail: error.to_string(),
            })
    });
    let named: Vec<&str> = wrong
        .iter()
        .map(|line| line.split(':').next().unwrap())
        .collect();
    assert_eq!(
        named,
        ["1 trailing bytes", "7 trailing bytes", "64 trailing bytes"],
        "{wrong:#?}"
    );
    let refused = verify_ibc_bytes(&[valid.as_slice(), &[0]].concat()).unwrap_err();
    assert_eq!(
        refused,
        RuntimeFault::InvalidBytecode {
            detail: format!(
                "invalid ibex3 bytecode: 1 bytes after the last section, which ends at {}",
                valid.len()
            )
        }
    );
}

fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// One random mutation of `valid`: flipped bits anywhere, a byte set in the header, a cut, an
/// inserted run, a section-sized splice, or a byte set past the header.
fn mutate(valid: &[u8], state: &mut u64) -> Vec<u8> {
    let mut bytes = valid.to_vec();
    let mut pick = |n: usize| (xorshift(state) % n.max(1) as u64) as usize;
    match pick(6) {
        0 => {
            for _ in 0..1 + pick(6) {
                let at = pick(bytes.len());
                bytes[at] ^= 1 << pick(8);
            }
        }
        1 => {
            let at = pick(HEADER_SIZE);
            bytes[at] = pick(256) as u8;
        }
        2 => bytes.truncate(pick(bytes.len())),
        3 => {
            let at = pick(bytes.len());
            let run: Vec<u8> = (0..1 + pick(16)).map(|_| pick(256) as u8).collect();
            bytes.splice(at..at, run);
        }
        4 => {
            let (from, to) = (pick(bytes.len()), pick(bytes.len()));
            let len = pick(64).min(bytes.len() - from.max(to));
            bytes.copy_within(from..from + len, to);
        }
        _ => {
            let at = HEADER_SIZE + pick(bytes.len() - HEADER_SIZE);
            bytes[at] = pick(256) as u8;
        }
    }
    bytes
}

/// How the seeded mutations ended: refused at load, faulted in the VM, or answered.
#[derive(Debug, PartialEq)]
struct Outcomes {
    refused_at_load: usize,
    faulted: usize,
    answered: usize,
}

/// Run the 256 seeded mutations through `load`, each on a fresh engine. Refused when one
/// panics, when the engine's fault differs from the load check's refusal, or when a call
/// outlives five seconds of wall time. The five seconds bound load, verification and the
/// run on a loaded build machine; the engine's 100 ms deadline (`config`) bounds only the
/// guest's run and is not what this asserts.
fn mutations(
    valid: &[u8],
    load: &mut dyn FnMut(&mut IbexEngine, Vec<u8>) -> Result<f64, RuntimeFault>,
) -> Result<Outcomes, Vec<String>> {
    let mut state = 0x1208_5eed_0bc0_2026u64;
    let mut outcomes = Outcomes {
        refused_at_load: 0,
        faulted: 0,
        answered: 0,
    };
    let mut wrong = Vec::new();
    for index in 0..MUTATIONS {
        let bytes = mutate(valid, &mut state);
        let at_load = verify_ibc_bytes(&bytes).err();
        let mut engine = IbexEngine::new(config()).unwrap();
        let started = Instant::now();
        let outcome = catch_unwind(AssertUnwindSafe(|| load(&mut engine, bytes)));
        let took = started.elapsed();
        if took > Duration::from_secs(5) {
            wrong.push(format!("mutation {index}: took {took:?}"));
        }
        match (outcome, at_load) {
            (Err(_), _) => wrong.push(format!("mutation {index}: panicked")),
            (Ok(outcome), Some(refusal)) if outcome != Err(refusal.clone()) => {
                wrong.push(format!("mutation {index}: {outcome:?}, not {refusal:?}"))
            }
            (Ok(_), Some(_)) => outcomes.refused_at_load += 1,
            (Ok(Err(_)), None) => outcomes.faulted += 1,
            (Ok(Ok(_)), None) => outcomes.answered += 1,
        }
    }
    if wrong.is_empty() {
        Ok(outcomes)
    } else {
        Err(wrong)
    }
}

/// 256 seeded mutations each end without a panic, in an answer or a typed fault, within five
/// seconds; at least a quarter are refused at load and at least an eighth reach the
/// VM, so the corpus exercises both sides. The valid artifact still answers afterwards.
#[test]
fn seeded_random_mutations_end_in_an_answer_or_a_typed_fault() {
    let valid = valid();
    let started = Instant::now();
    let outcomes = mutations(&valid, &mut call).expect("every mutation ends cleanly");
    eprintln!("{outcomes:?} in {:?}", started.elapsed());
    assert_eq!(
        outcomes.refused_at_load + outcomes.faulted + outcomes.answered,
        MUTATIONS
    );
    assert!(outcomes.refused_at_load >= MUTATIONS / 4, "{outcomes:?}");
    assert!(
        outcomes.faulted + outcomes.answered >= MUTATIONS / 8,
        "{outcomes:?}"
    );
    assert!(outcomes.answered >= 8, "{outcomes:?}");
    assert_eq!(
        call(&mut IbexEngine::new(config()).unwrap(), valid),
        Ok(ANSWER)
    );
}

/// Seed: a loader that reads past a short artifact's header before verifying it panics on
/// the truncated mutations, and the run is refused naming them.
#[test]
fn a_loader_that_panics_on_a_short_artifact_is_refused() {
    let valid = valid();
    let refused = mutations(&valid, &mut |engine, bytes| {
        let _ = bytes[HEADER_SIZE];
        call(engine, bytes)
    })
    .expect_err("a panicking loader is refused");
    assert!(!refused.is_empty());
    assert!(
        refused.iter().all(|line| line.ends_with(": panicked")),
        "{refused:#?}"
    );
}

fn with_trailing_byte(bytes: &[u8]) -> Vec<u8> {
    let mut longer = bytes.to_vec();
    longer.push(0x5a);
    longer
}

fn flags(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[6], bytes[7]])
}

/// An artifact whose debug section is followed by a capability manifest of two packages.
fn with_capabilities() -> Vec<u8> {
    let mut builder = ModuleBuilder::new();
    let name = builder.intern_string("main");
    builder.add_function(FuncBuild {
        name_str: name,
        num_regs: 1,
        num_params: 0,
        num_ics: 0,
        num_upvalues: 0,
        flags: 0,
        code: vec![Opcode::RetUndef as u8],
        handlers: vec![],
    });
    builder.set_source_file("app.ts");
    builder.add_capability("pkg-a@1.0.0", "exact:http");
    builder.add_capability("pkg-b@2.0.0", "exact:crypto");
    builder.set_entry(0);
    builder.finish()
}

/// A nonempty capability manifest is the last section: the artifact loads, and one byte
/// after it, or one byte cut from it, is refused.
#[test]
fn a_capability_manifest_ends_the_artifact() {
    let bytes = with_capabilities();
    let wanted = IBC_FLAG_HAS_DEBUG | IBC_FLAG_CAP_MANIFEST;
    assert_eq!(flags(&bytes) & wanted, wanted);
    let manifest = verify_module_header(&bytes)
        .unwrap()
        .cap_manifest()
        .expect("the manifest decodes");
    assert_eq!(manifest.capabilities.len(), 2);
    assert_eq!(verify_ibc_bytes(&bytes), Ok(()));
    for (name, wrong) in [
        ("one trailing byte", with_trailing_byte(&bytes)),
        ("one byte cut", bytes[..bytes.len() - 1].to_vec()),
    ] {
        assert!(
            matches!(
                verify_ibc_bytes(&wrong),
                Err(RuntimeFault::InvalidBytecode { .. })
            ),
            "{name}: {:?}",
            verify_ibc_bytes(&wrong)
        );
    }
}

/// The corpus module rewritten to the legacy debug section: each function's entry without
/// its own-file word, and the flag that names that word cleared.
fn with_legacy_debug_stride(valid: &[u8]) -> Vec<u8> {
    assert_eq!(
        flags(valid) & IBC_FLAG_DEBUG_FUNC_FILE,
        IBC_FLAG_DEBUG_FUNC_FILE
    );
    let functions = u32_at(valid, 8) as usize;
    let entries = u32_at(valid, 48) as usize + functions * FUNC_META_SIZE + 8;
    let mut legacy = valid[..entries].to_vec();
    for function in 0..functions {
        let at = entries + function * FUNC_DEBUG_ENTRY_SIZE;
        legacy.extend_from_slice(&valid[at..at + LEGACY_FUNC_DEBUG_ENTRY_SIZE]);
    }
    legacy.extend_from_slice(&valid[entries + functions * FUNC_DEBUG_ENTRY_SIZE..]);
    let legacy_flags = flags(valid) & !IBC_FLAG_DEBUG_FUNC_FILE;
    legacy[6..8].copy_from_slice(&legacy_flags.to_le_bytes());
    legacy
}

/// A debug section in the legacy 8-byte stride ends where its entries do: the artifact loads
/// and answers, and one byte after it is refused at load and by the engine.
#[test]
fn a_legacy_debug_stride_ends_the_artifact() {
    let valid = valid();
    let legacy = with_legacy_debug_stride(&valid);
    assert_eq!(LEGACY_FUNC_DEBUG_ENTRY_SIZE, 8);
    assert_eq!(
        valid.len() - legacy.len(),
        u32_at(&valid, 8) as usize * (FUNC_DEBUG_ENTRY_SIZE - LEGACY_FUNC_DEBUG_ENTRY_SIZE)
    );
    assert_eq!(verify_ibc_bytes(&legacy), Ok(()));
    let mut engine = IbexEngine::new(config()).unwrap();
    assert_eq!(call(&mut engine, legacy.clone()), Ok(ANSWER));
    let longer = with_trailing_byte(&legacy);
    let refusal = verify_ibc_bytes(&longer).expect_err("one trailing byte is refused");
    assert!(
        matches!(refusal, RuntimeFault::InvalidBytecode { .. }),
        "{refusal:?}"
    );
    assert_eq!(call(&mut engine, longer), Err(refusal));
}
