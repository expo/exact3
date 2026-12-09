//! Build-time TSX/ESM compiler targeting verified `ibex3` `.ibc` bytecode.
//! Gated behind `host-compilers` so mobile runtime binaries link zero Oxc/compiler code (P9).

#[cfg(feature = "host-compilers")]
use ibex_compile::{
    compile_module_with_exports, compile_with_resolver, CompileLimits, CompileOptions, JsxRuntime,
    ModuleFormat, ModuleResolver, ResolveError, ResolveRequest, ResolvedModule,
};

#[cfg(feature = "host-compilers")]
pub const EXACT_REACT_SRC: &str = include_str!("../js/exact-react.js");
#[cfg(feature = "host-compilers")]
pub const EXACT_JSX_RUNTIME_SRC: &str = include_str!("../js/jsx-runtime.js");
#[cfg(feature = "host-compilers")]
pub const DEMO_APP_TSX: &str = include_str!("../js/demo.tsx");
#[cfg(feature = "host-compilers")]
pub const BENCH_LIST_TSX: &str = include_str!("../js/bench_list.tsx");

/// Loads a generated ESM bundle from `js-pkg/dist/<filename>` relative to this crate.
#[cfg(feature = "host-compilers")]
pub fn load_dist_bundle(filename: &str) -> Result<String, String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("js-pkg/dist")
        .join(filename);
    std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "failed to read {} ({e}); run `bun install --cwd trials/react-ibex/js-pkg && bun run --cwd trials/react-ibex/js-pkg build` first",
            path.display()
        )
    })
}

/// Compiled React app artifact ready for `ibex_vm::Vm::run_module`.
#[derive(Clone, Debug)]
pub struct CompiledReactApp {
    pub entry: String,
    pub ibc_bytes: Vec<u8>,
}

impl CompiledReactApp {
    pub fn from_precompiled(entry: impl Into<String>, bytes: &[u8]) -> Self {
        Self {
            entry: entry.into(),
            ibc_bytes: bytes.to_vec(),
        }
    }
}

/// Compiles a pre-bundled ESM file (e.g. real upstream `react` + `react-reconciler`
/// Mutation Mode bundle) directly into verified `ibex3` `.ibc` bytecode.
#[cfg(feature = "host-compilers")]
pub fn compile_esm_bundle(entry_name: &str, esm_source: &str) -> Result<CompiledReactApp, String> {
    let opts = CompileOptions {
        is_typescript: false,
        filename: entry_name.to_string(),
        return_module_namespace: true,
        limits: CompileLimits {
            max_source_bytes: 32 * 1024 * 1024,
            max_functions: 1 << 18,
            ..CompileLimits::default()
        },
        ..CompileOptions::default()
    };
    let ibc_bytes = compile_module_with_exports(esm_source, &opts)
        .map_err(|e| format!("ibex-compile failed for {entry_name}: {e}"))?;
    Ok(CompiledReactApp {
        entry: entry_name.to_string(),
        ibc_bytes,
    })
}

/// Compiles a TypeScript/JSX entry module together with the built-in `exact-react`
/// and `exact-react/jsx-runtime` modules into one verified `.ibc` bytecode bundle.
#[cfg(feature = "host-compilers")]
pub fn compile_tsx_app(entry_name: &str, tsx_source: &str) -> Result<CompiledReactApp, String> {
    compile_tsx_graph(entry_name, &[(entry_name, tsx_source)])
}

/// Compiles a multi-module TypeScript/JSX graph together with `exact-react` runtime modules.
#[cfg(feature = "host-compilers")]
pub fn compile_tsx_graph(
    entry_name: &str,
    user_modules: &[(&str, &str)],
) -> Result<CompiledReactApp, String> {
    struct ReactResolver<'a> {
        user_modules: &'a [(&'a str, &'a str)],
    }

    impl ModuleResolver for ReactResolver<'_> {
        fn resolve(&mut self, req: ResolveRequest<'_>) -> Result<ResolvedModule, ResolveError> {
            match req.specifier {
                "exact-react" => Ok(ResolvedModule {
                    id: "exact-react.js".to_string(),
                    source: EXACT_REACT_SRC.to_string(),
                    format: ModuleFormat::Esm,
                    package_id: "exact-react".to_string(),
                    side_effects: true,
                    inject_globals: Vec::new(),
                }),
                "exact-react/jsx-runtime" => Ok(ResolvedModule {
                    id: "exact-react/jsx-runtime.js".to_string(),
                    source: EXACT_JSX_RUNTIME_SRC.to_string(),
                    format: ModuleFormat::Esm,
                    package_id: "exact-react".to_string(),
                    side_effects: false,
                    inject_globals: Vec::new(),
                }),
                other => {
                    let (id, source) = self
                        .user_modules
                        .iter()
                        .find(|(name, _)| *name == other)
                        .ok_or_else(|| {
                            ResolveError::new(format!("unresolved module specifier {other:?}"))
                        })?;
                    Ok(ResolvedModule {
                        id: (*id).to_string(),
                        source: (*source).to_string(),
                        format: ModuleFormat::Esm,
                        package_id: "app".to_string(),
                        side_effects: true,
                        inject_globals: Vec::new(),
                    })
                }
            }
        }
    }

    let opts = CompileOptions {
        is_typescript: true,
        filename: entry_name.to_string(),
        return_module_namespace: true,
        jsx_runtime: JsxRuntime::Automatic {
            import_source: "exact-react".to_string(),
        },
        limits: CompileLimits {
            max_source_bytes: 32 * 1024 * 1024,
            max_functions: 1 << 18,
            ..CompileLimits::default()
        },
        ..CompileOptions::default()
    };

    let mut resolver = ReactResolver { user_modules };
    let ibc_bytes = compile_with_resolver(entry_name, &mut resolver, &opts)
        .map_err(|e| format!("ibex-compile failed for {entry_name}: {e}"))?;

    Ok(CompiledReactApp {
        entry: entry_name.to_string(),
        ibc_bytes,
    })
}
