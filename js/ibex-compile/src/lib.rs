//! Build/dev-time TypeScript/ES module compiler targeting verified `ibex3` `.ibc` bytecode
//! (`LLP 1208` D4; kept out of production mobile runtime binaries per P9).
#![forbid(unsafe_code)]

use exact_js_api::{BytecodeFormat, CompiledModule, RuntimeFault};
use exact_js_prelude::check_forbidden_globals;
use ibex_compile::{compile_module_with_exports, CompileOptions};
use std::ops::Range;

fn invalid_bytecode(detail: impl Into<String>) -> RuntimeFault {
    RuntimeFault::InvalidBytecode {
        detail: detail.into(),
    }
}

/// Compile a TypeScript or JavaScript ES module source string into verified `ibex3` `.ibc`
/// bytecode whose entry function returns its exports namespace object directly.
pub fn compile_module(module_name: &str, source: &str) -> Result<CompiledModule, RuntimeFault> {
    check_forbidden_globals(source)?;
    let is_ts = module_name.ends_with(".ts")
        || module_name.ends_with(".tsx")
        || module_name.ends_with(".mts");
    let opts = CompileOptions {
        is_typescript: is_ts,
        filename: module_name.to_string(),
        return_module_namespace: true,
        ..CompileOptions::default()
    };
    let bytes = compile_module_with_exports(source, &opts)
        .map_err(|e| invalid_bytecode(format!("ibex-compile failed for {module_name}: {e}")))?;
    Ok(CompiledModule {
        name: module_name.to_string(),
        format: BytecodeFormat::Ibex,
        bytes,
    })
}

/// A formatted Rolldown/esbuild bundle that has passed native admission, with its export metadata.
///
/// Matches the admission contract used by `exact-engine-js-carrier`.
pub struct BundleInput<'a> {
    source: &'a str,
    range: Range<usize>,
}

impl<'a> BundleInput<'a> {
    pub fn admit(
        source: &'a str,
        range: Range<usize>,
        bindings: &'a [(String, String)],
    ) -> Result<Self, RuntimeFault> {
        check_forbidden_globals(source)?;
        if !source
            .get(range.clone())
            .is_some_and(|clause| clause.starts_with("export {") && clause.ends_with("};"))
        {
            return Err(invalid_export_range());
        }
        for (_, local) in bindings {
            check_forbidden_globals(local)?;
        }
        Ok(Self { source, range })
    }
}

/// Compile an admitted ES bundle into verified `ibex3` `.ibc` bytecode whose entry returns
/// the frozen ES module exports namespace object directly (`return_module_namespace = true`).
pub fn compile_bundle(
    module_name: &str,
    input: &BundleInput<'_>,
    range: Option<Range<usize>>,
) -> Result<CompiledModule, RuntimeFault> {
    let expected_range = range.ok_or_else(missing_export_range)?;
    if expected_range != input.range {
        return Err(invalid_export_range());
    }
    let opts = CompileOptions {
        is_typescript: false,
        filename: module_name.to_string(),
        return_module_namespace: true,
        ..CompileOptions::default()
    };
    let bytes = compile_module_with_exports(input.source, &opts)
        .map_err(|e| invalid_bytecode(format!("ibex-compile failed for {module_name}: {e}")))?;
    Ok(CompiledModule {
        name: module_name.to_string(),
        format: BytecodeFormat::Ibex,
        bytes,
    })
}

fn invalid_export_range() -> RuntimeFault {
    invalid_bytecode("export range must name the parsed export clause; rebuild app.ts")
}

fn missing_export_range() -> RuntimeFault {
    invalid_bytecode("missing export range; compile the verified TypeScript bundle")
}
