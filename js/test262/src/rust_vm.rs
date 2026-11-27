//! The Rust VM (`exact-js-vm`) as an engine under test.
//!
//! The VM loads strict modules only (LLP 1189 D3). A strict script becomes
//! the body of a module function, called by the `run` export, so its global
//! declarations are function-scoped and `this` is undefined; a module test is
//! loaded as written. Early errors are first sought in the program text alone,
//! parsed as what it is (a script as a script, a module as a module), and a
//! syntax error is reported only from that parse, at its offset in the text;
//! an error that only the wrapped text has is the wrapper's and is refused. The VM reports a thrown object as `[object Object]`, so
//! `run` catches what a script throws and rethrows a string that names the
//! constructor; a module test's own top-level throw stays unnamed.
use crate::{Engine, Failure, JsRealm, Kind, Limits, Phase, Profile, Program, Refused};
use exact_js_compile::compile;
use exact_js_syntax::{analyze, parse, Diagnostic, Mode};
use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::Realm;
use exact_js_vm_api::BuiltinUnit;

pub struct RustVm;

/// The mark that opens the string `run` rethrows: `\u{1}Name\u{1}message`.
const MARK: char = '\u{1}';

const PRINT: &str = "let __t262_printed = '';
function print(v) { __t262_printed += String(v) + '\\n'; }
export function printed() { return __t262_printed; }
";

const RUN: &str = "export function run() {
  try { __t262_body(); } catch (e) {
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

pub struct Unit {
    code: <Realm as JsRealm>::VerifiedBytecode,
    typed_arrays: bool,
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
            unsupported: &[
                "SharedArrayBuffer",
                "Atomics",
                "cross-realm",
                "IsHTMLDDA",
                "host-gc-required",
            ],
        }
    }
    fn compile(&self, program: &Program<'_>) -> Result<Unit, Refused> {
        let text = match program.kind {
            Kind::Script { strict: false } => {
                return Err(Refused::Unsupported {
                    code: "e6.sloppy-mode".into(),
                    detail: "the VM runs strict code only".into(),
                    at: None,
                })
            }
            Kind::Script { strict: true } => format!("{PRINT}{RUN}"),
            Kind::Module => format!("{PRINT}export function run() {{}}\n"),
        };
        let own = match program.kind {
            Kind::Module => Mode::Module,
            Kind::Script { .. } => Mode::Script,
        };
        if let Err(errors) = analyze(program.text, own, &Default::default()) {
            if let Some(d) = errors.iter().find(|d| d.code == "e6.syntax") {
                return Err(Refused::Error {
                    phase: Phase::Parse,
                    name: "SyntaxError".into(),
                    detail: d.message.clone(),
                    at: Some(d.start_offset as usize),
                });
            }
        }
        let prefix = text.len();
        let close = if program.kind == Kind::Module {
            "\n"
        } else {
            "\n}\n"
        };
        let text = format!("{text}{}{close}", program.text);
        let module =
            parse(&text, Mode::Module, &Default::default()).map_err(|errors| {
                match errors.iter().find(|d| d.code == "e6.syntax") {
                    Some(d) => Refused::Unsupported {
                        code: "wrapper.syntax".into(),
                        detail: format!("only the wrapped text is refused: {}", d.message),
                        at: (d.start_offset as usize).checked_sub(prefix),
                    },
                    None => unsupported(&text, prefix, &errors),
                }
            })?;
        let (artifact, code) =
            compile::<Realm>(&module).map_err(|errors| unsupported(&text, prefix, &errors))?;
        let typed_arrays = artifact.required_units & BuiltinUnit::TypedArrays as u32 != 0;
        Ok(Unit { code, typed_arrays })
    }
    fn instantiate(&self, unit: Unit, limits: Limits) -> Result<Realm, Failure> {
        let mut realm = if unit.typed_arrays {
            Realm::with_builtins(limits, Default::default(), &TypedArrays)
        } else {
            Realm::new(limits, Default::default())
        };
        realm.load(unit.code)?;
        Ok(realm)
    }
    fn thrown(&self, text: &str) -> (Option<String>, String) {
        match text.strip_prefix(MARK).and_then(|t| t.split_once(MARK)) {
            Some((name, message)) => (Some(name.to_string()), message.to_string()),
            None => (None, text.to_string()),
        }
    }
}
