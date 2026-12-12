//! Apple build admission for a compiled collection envelope.

use super::{Failure, Result};
use crate::selection::OriginCollection;
use contract::{CompileError, CompiledCollection, PortCompiled, SourceMap};
use exact_diag::{Applicability, Diagnostic, Fix, Range};
use exact_plan::{
    collection::{ORIGIN, SERVED},
    Plan,
};
use std::path::Path;

pub(super) enum Target<'a> {
    Standalone(&'a Path, bool),
    Resident,
    Core,
}

pub(super) struct Origin {
    pub(super) envelope: Vec<u8>,
    range: Option<Range>,
    /// The collection entries the product's archive compiles.
    pub(super) collection: OriginCollection,
    /// The sign-in record of an account product (`account_origin.rs`).
    pub(super) account: Option<String>,
}

pub(super) fn compile(
    source: &Path,
    target: Target<'_>,
    compiler_error: impl Fn(Vec<CompileError>) -> Failure,
) -> Result<(Plan, SourceMap)> {
    compile_in(None, source, target, compiler_error)
}

pub(super) fn compile_in(
    session: Option<&mut contract::CompileSession>,
    source: &Path,
    target: Target<'_>,
    compiler_error: impl Fn(Vec<CompileError>) -> Failure,
) -> Result<(Plan, SourceMap)> {
    compile_for_build_in(session, source, target, false, compiler_error)
        .map(|(compiled, _)| compiled)
}

pub(super) fn compile_for_build(
    source: &Path,
    target: Target<'_>,
    qualify: bool,
    compiler_error: impl Fn(Vec<CompileError>) -> Failure,
) -> Result<((Plan, SourceMap), Option<Origin>)> {
    compile_for_build_in(None, source, target, qualify, compiler_error)
}

pub(super) fn compile_for_build_in(
    session: Option<&mut contract::CompileSession>,
    source: &Path,
    target: Target<'_>,
    qualify: bool,
    compiler_error: impl Fn(Vec<CompileError>) -> Failure,
) -> Result<((Plan, SourceMap), Option<Origin>)> {
    let compiled = match session {
        Some(session) => session.compile_path_ported_for_target(source, "ios"),
        None => contract::compile_path_ported_for_target(source, "ios"),
    }
    .map_err(&compiler_error)?;
    let (plan, map) = match &compiled {
        PortCompiled::Ordinary(plan, map) => (plan, map),
        PortCompiled::Collection(app) => (app.plan.plan(), &app.map),
    };
    contract::check_plan_target(plan, "ios", Some(map), source).map_err(compiler_error)?;
    match compiled {
        PortCompiled::Ordinary(plan, map) => Ok(((plan, map), None)),
        PortCompiled::Collection(compiled) => select_collection(source, target, compiled, qualify)
            .map(|(mapped, origin)| (mapped, Some(origin))),
    }
}

/// Apply the ordinary standalone iOS build's collection selection to the editor's compiled source.
pub fn admit_ios_collection(
    source: &Path,
    compiled: CompiledCollection,
) -> Result<(Plan, SourceMap)> {
    let app = source.parent().unwrap_or(Path::new("."));
    select_collection(source, Target::Standalone(app, false), compiled, false)
        .map(|(mapped, _)| mapped)
}

fn select_collection(
    source: &Path,
    target: Target<'_>,
    compiled: CompiledCollection,
    qualify: bool,
) -> Result<((Plan, SourceMap), Origin)> {
    let app = source.parent().unwrap_or(Path::new("."));
    let (manifest, kept) = (
        contract::Manifest::read(app),
        contract::kept_secret_names(app),
    );
    let account = super::account_origin::select_in(
        manifest,
        &kept,
        &compiled.plan,
        app.join("app.ibc").is_file(),
    )
    .map_err(|why| refusal(source, declaration_range(source, &compiled.map), why))?;
    let (plan, mut origin) = Origin::select(source, target, compiled, declaration_range)?;
    origin.account = account;
    if qualify || origin.account.is_some() {
        Ok((plan, origin))
    } else {
        Err(origin.window_refusal(source))
    }
}

impl Origin {
    /// The prefix of the view entries the product's session view, fields included, calls.
    pub(super) fn view_prefix(&self) -> &'static str {
        match self.account {
            Some(_) => "exact_account_view_",
            None => "exact_origin_view_",
        }
    }

    pub(super) fn select(
        source: &Path,
        target: Target<'_>,
        compiled: CompiledCollection,
        locate: impl FnOnce(&Path, &SourceMap) -> Option<Range>,
    ) -> Result<((Plan, SourceMap), Self)> {
        let declaration = compiled.plan.declaration();
        let name = &declaration.name;
        let range = locate(source, &compiled.map);
        match declaration.authority {
            SERVED => {
                return Err(refusal(
                    source,
                    range,
                    format!("Apple builds do not yet carry the served collection `{name}`."),
                ));
            }
            ORIGIN => {}
            other => {
                return Err(format!("unexpected authority {other} for collection `{name}`").into())
            }
        }
        let message = match target {
            Target::Resident => {
                format!("Apple's resident host does not yet carry the collection `{name}`.")
            }
            Target::Core => {
                format!("The Apple incremental-core product does not yet carry the collection `{name}`.")
            }
            Target::Standalone(app_dir, compile_only) => {
                let plan = compiled.plan.plan();
                if !crate::selection::app_drawers_requested(plan, app_dir, compile_only) {
                    let collection = OriginCollection::for_envelope(&compiled.envelope)
                        .map_err(|reason| refusal(source, range.clone(), reason.to_string()))?;
                    return Ok((
                        (plan.clone(), compiled.map),
                        Self {
                            envelope: compiled.envelope,
                            range,
                            collection,
                            account: None,
                        },
                    ));
                }
                format!("Apple Canvas products do not yet carry the collection `{name}`.")
            }
        };
        Err(refusal(source, range, message))
    }

    pub(super) fn window_refusal(self, source: &Path) -> Failure {
        refusal(
            source,
            self.range,
            "Ordinary Apple builds do not yet carry origin collections. Notebook is the only product supported by the Apple qualification build.".into(),
        )
    }
}

/// The envelope names the declaration but carries no source coordinates. Reuse the
/// compiler's unported diagnostic over the same source texts for its declaration range.
pub(super) fn declaration_range(source: &Path, map: &SourceMap) -> Option<Range> {
    let texts: Vec<(std::path::PathBuf, String)> = map
        .compiled_sources()
        .map(|(path, text)| (path.to_owned(), text.to_owned()))
        .collect();
    let mut session = contract::CompileSession::new();
    session.set_contract_overlays(texts);
    let diagnostic = session
        .compile_path_mapped(source)
        .err()
        .filter(|error| error.id == "lower-collection-port")?;
    let file = diagnostic.file?;
    let text = map
        .compiled_sources()
        .find_map(|(path, text)| (path == &*file).then_some(text))?;
    let span = diagnostic.span;
    let line = text
        .split_inclusive('\n')
        .take(span.line.checked_sub(1)? as usize)
        .map(str::len)
        .sum::<usize>();
    let start = line + span.col.checked_sub(1)? as usize;
    let end = line + span.end_col.checked_sub(1)? as usize;
    if end < start || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return None;
    }
    // Apple plan admission reports the compiler's UTF-8 byte column.
    Some(Range {
        file: file.display().to_string(),
        start,
        end,
        line: span.line as usize,
        column: span.col as usize,
    })
}

fn refusal(source: &Path, range: Option<Range>, message: String) -> Failure {
    let message = if range.is_some() {
        message
    } else {
        format!("{}: {message}", source.display())
    };
    let diagnostic = Diagnostic::new(crate::failure::CHECK_FAILED, message)
        .lost("No Apple app was built.")
        .fix(Fix::command(
            "Use an Apple toolchain that carries this collection on the selected product",
            Applicability::None,
            std::env::args(),
        ));
    Failure::Findings(vec![match range {
        Some(range) => diagnostic.range(range),
        None => diagnostic,
    }])
}
