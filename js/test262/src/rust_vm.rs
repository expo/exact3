//! The Rust VM (`exact-js-vm`) as an engine under test.
//!
//! Strict scripts run with the realm's global object as the receiver.
//! Early errors are attributed to the original source. The wrapper reports
//! the thrown constructor and message separately for the runner's judge.
use crate::{Engine, Failure, JsRealm, Kind, Limits, Phase, Profile, Program, Refused};
use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_compile::{compile_artifact, compile_graph};
use exact_js_intl::EN_AND_GB;
use exact_js_normalize::Unicode18;
use exact_js_regexp::{RegExp, REGEXP_WITH_PROPERTIES};
use exact_js_structured_clone::StructuredClone;
use exact_js_syntax::{analyze_named_global, modules, parse, Diagnostic, Mode, Options};
use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::{verify_with_units, Realm, VerifiedBytecode};
use exact_js_vm_api::{bytecode::BytecodeArtifact, BuiltinUnit, Shape, Thrown};

pub struct RustVm;

/// The mark that opens the string `run` rethrows: `\u{1}Name\u{1}message`.
const MARK: char = '\u{1}';

const TEST_HOST: &str = "
const __t262_transfer = ArrayBuffer.prototype.transferToFixedLength;
const __t262_detached = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'detached').get;
const __t262_apply = Function.prototype.call.bind(Function.prototype.call);
globalThis.$262 = {
  global: globalThis,
  detachArrayBuffer(buffer) {
    if (!__t262_apply(__t262_detached, buffer)) __t262_apply(__t262_transfer, buffer, 0);
  }
};
";

const PRINT: &str = "let __t262_printed = '';
function print(v) { __t262_printed += String(v) + '\\n'; }
export function printed() { return __t262_printed; }
";

const RUN: &str = "export function run() {
  try { __t262_body.call(globalThis); } catch (e) {
    let name = typeof e;
    try {
      if (e !== null && typeof e === 'object') {
        const c = e.constructor;
        if (c !== undefined && c !== null && typeof c.name === 'string' && c.name !== '') { name = c.name; }
        else if (typeof e.name === 'string') { name = e.name; }
      }
    } catch (_) {}
    let message = '';
    try { message = String(e && e.message !== undefined ? e.message : e); } catch (_) {}
    throw '\\u0001' + name + '\\u0001' + message;
  }
}
function __t262_body() {
";
// A script's top-level `this` is the global object (ECMA-262 §9.4.4), so the
// body runs with it as its receiver.

/// The first refusal, naming the word its span starts with; `prefix` is the
/// length of the text before the program's own.
fn unsupported(text: &str, prefix: usize, errors: &[Diagnostic]) -> Refused {
    let Some(d) = errors.first() else {
        return Refused::Unsupported {
            code: "compile".into(),
            detail: String::new(),
            at: None,
        };
    };
    let at = text.get(d.start_offset as usize..).unwrap_or("");
    let word: String = at
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        .take(16)
        .collect();
    let word = if word.is_empty() {
        at.chars().take(3).collect()
    } else {
        word
    };
    let at = (d.start_offset as usize)
        .checked_sub(prefix)
        .filter(|&at| at < text.len() - prefix);
    Refused::Unsupported {
        code: d.code.to_string(),
        detail: format!("{} (at {word})", d.message),
        at,
    }
}

fn bundle(
    program: &Program<'_>,
    wrapped: &str,
    prefix: usize,
) -> Result<BytecodeArtifact, Refused> {
    let options = test_options(program);
    let resolve = |from: &str, specifier: &str| {
        let name = crate::suite::resolve(from, specifier)?;
        let text = (program.fixture)(from, specifier)?;
        Some(modules::Source { name, text })
    };
    let artifact = if program.kind == Kind::Module {
        let (harness, source) = program.text.split_at(program.prelude_len);
        let prelude = format!("{TEST_HOST}{PRINT}export function run() {{}}\n{harness}");
        let linked = modules::link_with_prelude(program.path, source, &prelude, &options, resolve)
            .map_err(|errors| {
                if let Some(error) = errors
                    .iter()
                    .find(|error| matches!(error.code, "s2.resolution" | "s2.import-attributes"))
                {
                    return Refused::Error {
                        phase: Phase::Resolution,
                        name: if error.code == "s2.import-attributes" {
                            "TypeError".into()
                        } else {
                            "SyntaxError".into()
                        },
                        detail: error.message.clone(),
                        at: Some(program.prelude_len + error.start_offset as usize),
                    };
                }
                unsupported(source, 0, &errors)
            })?;
        compile_graph(&linked, &["printed"])
    } else {
        let linked = modules::link(program.path, wrapped, &options, resolve)
            .map_err(|errors| unsupported(wrapped, prefix, &errors))?;
        compile_graph(&linked, &["printed"])
    };
    artifact.map_err(|errors| unsupported(wrapped, prefix, &errors))
}

fn test_options(program: &Program<'_>) -> Options {
    Options {
        declared_locales: program.path.starts_with("test/intl402/"),
        ..Options::default()
    }
}

pub struct Unit {
    code: <Realm as JsRealm>::VerifiedBytecode,
    /// The `BuiltinUnit` bits the program names.
    units: u32,
}

/// The harness and test compiled and verified once, for either interpreter.
pub fn verified_program(program: &Program<'_>) -> Result<(BytecodeArtifact, VerifiedBytecode), Refused> {
    verified_program_with_host(program, TEST_HOST)
}

/// The same, with another engine's host object text in place of this one's.
pub fn verified_program_with_host(
    program: &Program<'_>,
    host: &str,
) -> Result<(BytecodeArtifact, VerifiedBytecode), Refused> {
        let text = match program.kind {
            Kind::Script { strict: false } => {
                return Err(Refused::Unsupported {
                    code: "e6.sloppy-mode".into(),
                    detail: "the VM runs strict code only".into(),
                    at: None,
                });
            }
            Kind::Script { strict: true } => format!("{PRINT}{RUN}"),
            Kind::Module => format!("{PRINT}export function run() {{}}\n"),
        };
        let own = match program.kind {
            Kind::Module => Mode::Module,
            Kind::Script { .. } => Mode::Script,
        };
        // A syntax error is attributed to the program's own text, before the
        // harness and the host object are joined to it.
        if let Err(errors) = analyze_named_global(program.text, own, &Default::default(), "$262") {
            if let Some(d) = errors.iter().find(|d| d.code == "e6.syntax") {
                return Err(Refused::Error {
                    phase: Phase::Parse,
                    name: "SyntaxError".into(),
                    detail: d.message.clone(),
                    at: Some(d.start_offset as usize),
                });
            }
        }
        // The host object is in every test realm, however a test spells its
        // access.
        let host = host;
        let prefix = text.len() + host.len();
        let close = if program.kind == Kind::Module {
            "\n"
        } else {
            "\n}\n"
        };
        let text = format!("{host}{text}{}{close}", program.text);
        let artifact = match parse(&text, Mode::Module, &test_options(program)) {
            Ok(module) => {
                compile_artifact(&module).map_err(|errors| unsupported(&text, prefix, &errors))?
            }
            Err(errors) if errors.iter().any(|error| error.code == "s2.unsupported") => {
                bundle(program, &text, prefix)?
            }
            Err(errors) => {
                return Err({
                    match errors.iter().find(|d| d.code == "e6.syntax") {
                        Some(d) => Refused::Unsupported {
                            code: "wrapper.syntax".into(),
                            detail: format!("only the wrapped text is refused: {}", d.message),
                            at: (d.start_offset as usize).checked_sub(prefix),
                        },
                        None => unsupported(&text, prefix, &errors),
                    }
                })
            }
        };
        // Verified against the units the program names; `instantiate` links
        // each of them.
        let code = verify_with_units(&artifact.encode(), artifact.required_units).map_err(|e| {
            Refused::Unsupported {
                code: "s2.verification".into(),
                detail: format!("{}: {}", e.code, e.message),
                at: None,
            }
        })?;
        Ok((artifact, code))
}

impl Engine for RustVm {
    type Realm = Realm;
    type Unit = Unit;
    fn name(&self) -> &'static str {
        "rust-vm"
    }
    fn profile(&self) -> Profile {
        // Excluded from the profile by design (LLP 1189 E6); the host
        // features the suite's `$262` needs are not provided.
        Profile {
            sloppy: false,
            // A turn is bounded by fuel; nothing in a realm waits.
            can_block: false,
            unsupported: &["Atomics", "cross-realm", "IsHTMLDDA", "host-gc-required"],
        }
    }
    fn compile(&self, program: &Program<'_>) -> Result<Unit, Refused> {
        let (artifact, code) = verified_program(program)?;
        Ok(Unit {
            code,
            units: artifact.required_units,
        })
    }
    fn instantiate(&self, unit: Unit, limits: Limits) -> Result<Realm, Failure> {
        let has = |u: BuiltinUnit| unit.units & u as u32 != 0;
        // The 64-bit views replace the typed-array unit when the program
        // also needs `BigInt` (LLP 1189 §8).
        let mut realm = match (has(BuiltinUnit::TypedArrays), has(BuiltinUnit::BigInt)) {
            (true, true) => Realm::with_builtins(limits, Default::default(), &BigIntTypedArrays),
            (true, false) => Realm::with_builtins(limits, Default::default(), &TypedArrays),
            (false, _) => Realm::new(limits, Default::default()),
        };
        if has(BuiltinUnit::BigInt) {
            realm = realm.with_bigint_provider(&BigInts);
        }
        if has(BuiltinUnit::Normalize) {
            realm = realm.with_normalizer(&Unicode18);
        }
        if has(BuiltinUnit::StructuredClone) {
            realm = realm.with_structured_clone(&StructuredClone);
        }
        if has(BuiltinUnit::Intl) {
            realm = realm.with_intl(&EN_AND_GB);
        }
        if has(BuiltinUnit::RegExp) {
            realm = realm.with_regexp(if has(BuiltinUnit::RegExpProperties) {
                &REGEXP_WITH_PROPERTIES
            } else {
                &RegExp
            });
        }
        realm.load(unit.code)?;
        Ok(realm)
    }
    fn thrown(&self, thrown: &Thrown, realm: Option<&mut Realm>) -> (Option<String>, String) {
        if let Some((name, message)) = thrown
            .text
            .strip_prefix(MARK)
            .and_then(|text| text.split_once(MARK))
        {
            return (Some(name.into()), message.into());
        }
        if let (Some(realm), Some(handle)) = (realm, &thrown.handle) {
            // The class is the intrinsic constructor the value's prototype
            // chain reaches, never a writable name another object can copy.
            if let Ok(Some(name)) = realm.thrown_error_class(handle) {
                let mut field = |name| {
                    realm
                        .read_thrown(handle, Some(name), &Shape::String)
                        .ok()
                        .flatten()
                        .and_then(|v| v.as_str().map(str::to_owned))
                };
                return (Some(name), field("message").unwrap_or_default());
            }
        }
        (None, thrown.text.clone())
    }
}
