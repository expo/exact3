#![forbid(unsafe_code)]
//! Build-time ES module admission and owned, scope-resolved compiler input.
pub mod hir;
mod lower;
pub mod modules;
pub mod nesting;
mod profile;
pub use hir::Span;
pub const DYNAMIC_FUNCTIONS: [&str; 5] = [
    "eval",
    "Function",
    "AsyncFunction",
    "GeneratorFunction",
    "AsyncGeneratorFunction",
];
use oxc_allocator::Allocator;
use oxc_ast::ast::Program;
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{SourceType, Span as OxcSpan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Module,
    TypeScript,
    Script,
}
#[derive(Default, Debug)]
pub struct Options {
    pub declared_locales: bool,
    pub computed_global_units: Option<u32>,
    /// Statically linked host operation identifiers whose result is bytes.
    pub byte_host_ops: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub start_offset: u32,
    pub end_offset: u32,
}
impl Diagnostic {
    pub fn new(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            start_offset: span.start,
            end_offset: span.end,
        }
    }
}
#[derive(Debug, Clone)]
pub struct Analysis {
    pub required_units: u32,
    pub eval_sites: Vec<Diagnostic>,
}
pub type Result<T> = std::result::Result<T, Vec<Diagnostic>>;
pub fn analyze(source: &str, mode: Mode, options: &Options) -> Result<Analysis> {
    nesting::on_large_stack(|| frontend(source, mode, options, |_, _, a| Ok(a)))
}
pub fn analyze_named_global(
    source: &str,
    mode: Mode,
    options: &Options,
    name: &str,
) -> Result<bool> {
    nesting::on_large_stack(|| {
        frontend(source, mode, options, |_, semantic, _| {
            Ok(semantic
                .scoping()
                .root_unresolved_references()
                .contains_key(name))
        })
    })
}
pub fn parse(source: &str, mode: Mode, options: &Options) -> Result<hir::Module> {
    nesting::on_large_stack(|| frontend(source, mode, options, lower::module))
}
fn frontend<T>(
    source: &str,
    mode: Mode,
    options: &Options,
    finish: impl FnOnce(&Program, &Semantic, Analysis) -> Result<T>,
) -> Result<T> {
    if let Some(at) = nesting::exceeds(source, nesting::MAX_NESTING) {
        return Err(vec![Diagnostic::new(
            "e6.nesting",
            format!("nesting deeper than {} levels", nesting::MAX_NESTING),
            Span {
                start: at as u32,
                end: at as u32,
            },
        )]);
    }
    let arena = Allocator::default();
    let ty = match mode {
        Mode::Module => SourceType::mjs(),
        Mode::TypeScript => SourceType::ts().with_module(true),
        Mode::Script => SourceType::script(),
    };
    let parsed = Parser::new(&arena, source, ty)
        .with_options(oxc_parser::ParseOptions {
            parse_regular_expression: true,
            ..Default::default()
        })
        .parse();
    let mut errors = vec![];
    let diagnostic = |e: oxc_diagnostics::OxcDiagnostic| {
        let (start, end) = e
            .labels
            .first()
            .map(|s| (s.offset(), s.offset() + s.len()))
            .unwrap_or_default();
        Diagnostic::new("e6.syntax", e.message.to_string(), Span { start, end })
    };
    errors.extend(parsed.diagnostics.into_iter().map(diagnostic));
    if !errors.is_empty() && parsed.program.body.is_empty() {
        return Err(errors);
    }
    let p = &parsed.program;
    if mode == Mode::Script && !p.directives.iter().any(|d| d.directive == "use strict") {
        errors.push(Diagnostic::new(
            "e6.sloppy-mode",
            "Use a module or a strict script directive",
            p.span.into(),
        ));
    }
    let sem = SemanticBuilder::new_compiler()
        .with_build_nodes(true)
        .build(p);
    let report = profile::check(&sem.semantic, options, &mut errors);
    errors.extend(sem.diagnostics.into_iter().map(diagnostic));
    if errors.is_empty() {
        finish(p, &sem.semantic, report)
    } else {
        Err(errors)
    }
}
impl From<OxcSpan> for Span {
    fn from(s: OxcSpan) -> Self {
        Self {
            start: s.start,
            end: s.end,
        }
    }
}
