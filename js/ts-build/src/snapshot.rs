use crate::{bundle_error, BuildError, BuildRequest};
use exact_js_admit::GrantedCapabilities;
use oxc_allocator::Allocator;
use oxc_ast::ast::{Declaration, Expression, Statement};
use oxc_parser::Parser;
use oxc_span::SourceType;
use std::fs;
use std::path::{Component, Path};

pub fn copy(req: &BuildRequest<'_>) -> Result<tempfile::TempDir, BuildError> {
    let stage = tempfile::tempdir()?;
    let app = req.app_dir.canonicalize()?;
    for entry in fs::read_dir(&app)? {
        let entry = entry?;
        let name = entry.file_name();
        let display = name.to_string_lossy();
        if matches!(
            &*display,
            "app.contract.d.ts" | "tsconfig.json" | "meta.json" | ".git"
        ) || display.starts_with("__exact_")
            || display.starts_with("app.bundle.")
            || display == "node_modules" && req.dep_root.is_some()
        {
            continue;
        }
        copy_input(
            &app,
            &entry.path(),
            &stage.path().join(name),
            &mut Vec::new(),
        )?;
    }
    if let Some(root) = req.dep_root {
        let nm = root.join("node_modules");
        let root = if nm.is_dir() { nm.as_path() } else { root }.canonicalize()?;
        copy_input(
            &root,
            &root,
            &stage.path().join("node_modules"),
            &mut Vec::new(),
        )?;
    }
    Ok(stage)
}

fn copy_input(
    root: &Path,
    source: &Path,
    dest: &Path,
    ancestors: &mut Vec<std::path::PathBuf>,
) -> Result<(), BuildError> {
    let path = source.canonicalize()?;
    if !path.starts_with(root) || ancestors.contains(&path) {
        return Err(bundle_error(format!(
            "input {} escapes its source root or forms a cycle",
            source.display()
        )));
    }
    let ty = fs::metadata(&path)?.file_type();
    if ty.is_dir() {
        fs::create_dir(dest)?;
        ancestors.push(path);
        for entry in fs::read_dir(ancestors.last().unwrap())? {
            let entry = entry?;
            copy_input(
                root,
                &entry.path(),
                &dest.join(entry.file_name()),
                ancestors,
            )?;
        }
        ancestors.pop();
    } else if ty.is_file() {
        if let Ok(ty) = SourceType::from_path(dest) {
            let text = fs::read_to_string(path)?;
            fs::write(dest, without_input_map(text, ty)?)?;
        } else {
            fs::copy(path, dest)?;
        }
    } else {
        return Err(bundle_error(format!(
            "input {} must be a regular file or directory",
            source.display()
        )));
    }
    Ok(())
}

pub fn input(stage: &Path, path: &str) -> Result<std::path::PathBuf, BuildError> {
    let relative = Path::new(path);
    let joined = stage.join(relative);
    if relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
        && joined.is_file()
    {
        return Ok(joined);
    }
    Err(bundle_error(format!(
        "input {path:?} is outside the staged sources"
    )))
}

/// Esbuild composes input source maps when emitting its own. Disable just the
/// comment directive in the snapshot so the output map describes immediate inputs.
fn without_input_map(mut text: String, ty: SourceType) -> Result<String, BuildError> {
    if !text.contains("sourceMappingURL") {
        return Ok(text);
    }
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, &text, ty).parse();
    if !parsed.diagnostics.is_empty() {
        return Err(bundle_error(
            "cannot identify source map comments in invalid module syntax",
        ));
    }
    let markers: Vec<_> = parsed
        .program
        .comments
        .iter()
        .filter_map(|comment| {
            let span = comment.content_span();
            let content = span.source_text(&text).trim_start();
            let directive = content.strip_prefix(['#', '@'])?.trim_start();
            directive
                .starts_with("sourceMappingURL")
                .then(|| span.end as usize - content.len())
        })
        .collect();
    for at in markers {
        text.replace_range(at..at + 1, " ");
    }
    Ok(text)
}

/// The app's grant record is metadata. Keep its local value available to app
/// code while removing it from the named source exports.
pub fn entry_source(
    path: &Path,
    text: &str,
    mut grants: GrantedCapabilities,
) -> Result<(String, GrantedCapabilities), BuildError> {
    let arena = Allocator::default();
    let ty = SourceType::from_path(path).unwrap_or_else(|_| SourceType::ts());
    let parsed = Parser::new(&arena, text, ty).parse();
    for stmt in &parsed.program.body {
        let Statement::ExportDeclaration(export) = stmt else {
            continue;
        };
        let Declaration::VariableDeclaration(var) = &export.declaration else {
            continue;
        };
        if !var
            .declarations
            .iter()
            .any(|d| d.id.get_identifier_name().is_some_and(|id| id == "grants"))
        {
            continue;
        }
        let literal = match var.declarations.as_slice() {
            [d] if var.kind.is_const() => match &d.init {
                Some(Expression::StringLiteral(s)) => s.value.as_str(),
                Some(Expression::TemplateLiteral(t)) if t.expressions.is_empty() => t
                    .quasis
                    .first()
                    .and_then(|q| q.value.cooked.as_ref())
                    .and_then(|s| s.as_str()),
                _ => None,
            },
            _ => None,
        }
        .ok_or_else(|| {
            BuildError::new(
                "contract-ts-grants",
                "declare grants as a standalone export const grants = '…'",
            )
        })?;
        for line in literal.lines().map(str::trim) {
            match line {
                "clock" => grants.clock = true,
                "timers" => grants.timers = true,
                "crypto.random" => grants.crypto_random = true,
                _ => {}
            }
        }
        let start = export.span.start as usize;
        let mut source = text.to_owned();
        source.replace_range(start..start + "export".len(), "      ");
        return Ok((source, grants));
    }
    Ok((text.to_owned(), grants))
}
