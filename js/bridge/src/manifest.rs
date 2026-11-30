//! Admission and initialization of an already-built module.
use exact_js_vm::{verify_with_units, Providers, Realm, VerifiedBytecode};
use exact_js_vm_api::{
    platform::{self, DeclaredHostEntry},
    *,
};

#[derive(Clone, Copy, Default)]
pub struct Manifest<'a> {
    /// The closed set of units admitted by the app. Core is always available.
    pub units: u32,
    pub providers: Providers,
    pub entries: &'a [DeclaredHostEntry<'a>],
}

pub struct Started {
    pub realm: Realm,
    /// A module awaiting a host reply settles this call through normal delivery.
    pub initializing: Option<CallId>,
}

/// A manifest or initialization error at the runtime door.
#[derive(Debug)]
pub struct ModuleDiagnostic {
    pub code: &'static str,
    pub message: String,
}

fn diagnostic(code: &'static str, message: impl Into<String>) -> ModuleDiagnostic {
    ModuleDiagnostic {
        code,
        message: message.into(),
    }
}
fn refused(r: Refusal) -> Vec<ModuleDiagnostic> {
    vec![diagnostic(
        "s2.verification",
        format!("{}: {}", r.code, r.message),
    )]
}

impl Manifest<'_> {
    pub fn grants(&self) -> u32 {
        platform::with_dependencies(self.units) | BuiltinUnit::Core as u32
    }

    pub fn providers_for(&self, required: u32) -> Result<Providers, Vec<ModuleDiagnostic>> {
        use BuiltinUnit::*;
        let mut errors = Vec::new();
        let has = |unit: BuiltinUnit| required & unit as u32 != 0;
        let p = self.providers;
        let mut check = |unit: BuiltinUnit, linked: bool, fix: &str| {
            if has(unit) && !linked {
                errors.push(diagnostic(
                    "s2.provider",
                    format!("{unit:?} requires {fix}"),
                ));
            }
        };
        check(
            RegExp,
            p.regexp.is_some(),
            "Providers.regexp = Some(&exact_js_regexp::RegExp)",
        );
        check(
            RegExpProperties,
            p.regexp.is_some_and(|r| r.has_unicode_properties()),
            "Providers.regexp = Some(&exact_js_regexp::REGEXP_WITH_PROPERTIES)",
        );
        check(
            TypedArrays,
            p.typed.is_some(),
            "Providers.typed = Some(&exact_js_typed_arrays::TypedArrays)",
        );
        check(
            BigInt,
            p.bigint.is_some(),
            "Providers.bigint = Some(&exact_js_bigint::BigInts)",
        );
        check(
            Normalize,
            p.normalizer.is_some(),
            "Providers.normalizer = Some(&exact_js_normalize::Unicode18)",
        );
        check(
            Intl,
            p.intl.is_some(),
            "Providers.intl = Some(&exact_js_intl::EN) or a matching locale slice",
        );
        check(
            StructuredClone,
            p.cloner.is_some(),
            "Providers.cloner = Some(&exact_js_structured_clone::StructuredClone)",
        );
        let missing = required & !self.grants();
        for unit in [
            RegExp,
            RegExpProperties,
            TypedArrays,
            BigInt,
            Proxy,
            WeakRef,
            Normalize,
            Intl,
            StructuredClone,
        ] {
            if missing & unit as u32 != 0 {
                errors.push(diagnostic(
                    "s2.grant",
                    format!("Grant BuiltinUnit::{unit:?} in Manifest.units"),
                ));
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        Ok(p.for_units(required))
    }

    /// Check the declared shapes and the operations of a verified module.
    pub fn check_entries(&self, code: &VerifiedBytecode) -> Result<(), Refusal> {
        let grants = self.grants();
        let platform: Vec<_> = platform::MODULES
            .into_iter()
            .filter(|(unit, _)| grants & *unit as u32 != 0)
            .flat_map(|(unit, _)| platform::entries(unit).iter().copied())
            .collect();
        code.admit_host_entries(self.entries, &platform)
    }

    pub fn load(
        &self,
        bytes: &[u8],
        limits: Limits,
        inputs: SessionInputs,
        host: &mut dyn Host,
    ) -> Result<Started, Vec<ModuleDiagnostic>> {
        let code = verify_with_units(bytes, self.grants()).map_err(refused)?;
        self.check_entries(&code).map_err(refused)?;
        let providers = self.providers_for(code.required_units())?;
        let mut realm = Realm::with_providers(limits, inputs, providers);
        realm
            .load(code)
            .map_err(|e| vec![diagnostic("s2.load", realm.failure_message(&e))])?;
        let initializing = match realm.start_call("__init__", &[], &[], &Shape::Unit, host) {
            CallOutcome::Settled(Ok(_)) => None,
            CallOutcome::Pending(id) => Some(id),
            CallOutcome::Settled(Err(e)) => {
                return Err(vec![diagnostic(
                    "s2.initialization",
                    format!("__init__: {}", realm.failure_message(&e)),
                )])
            }
        };
        Ok(Started {
            realm,
            initializing,
        })
    }

    pub fn restore_checkpoint(
        &self,
        image: &EncodedSnapshot,
        limits: Limits,
    ) -> Result<Realm, Refusal> {
        let mut r = Realm::from_checkpoint_with_providers(image, limits, self.providers)?;
        if r.required_units() & !self.grants() != 0 {
            return Err(Refusal::new(
                "MissingGrant",
                "restore with the manifest that grants the checkpoint's units",
            ));
        }
        if let Some(code) = r.verified_bytecode() {
            self.check_entries(code)?;
        }
        r.retain_program_providers();
        Ok(r)
    }
}
