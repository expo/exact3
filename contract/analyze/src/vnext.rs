//! Contract vNext static analysis rules (LLP 1218.000):
//! Capability-closed `app Root uses [...]` header verification.

use crate::AnalyzeError;
use contract_syntax::ast::vnext::AppCapability;
use contract_syntax::{File, SourceWord, TaskKind};

/// Verify that when `file` declares an explicit `app Root uses [...]` header,
/// every HTTP `source` origin, `routes` table, timer `task`, and `persist` /
/// `collection` storage use is covered by the declared capability set.
pub(crate) fn check_capabilities(file: &File, errors: &mut Vec<AnalyzeError>) {
    let Some(app) = file.app_decl() else {
        return;
    };

    let http_origins: Vec<&str> = app
        .capabilities
        .iter()
        .filter_map(|c| match c {
            AppCapability::Http(origin, _) => Some(origin.trim_end_matches('/')),
            _ => None,
        })
        .collect();
    let has_routes = app
        .capabilities
        .iter()
        .any(|c| matches!(c, AppCapability::Routes(_)));
    let has_timers = app
        .capabilities
        .iter()
        .any(|c| matches!(c, AppCapability::Timers(_)));
    let has_storage = app
        .capabilities
        .iter()
        .any(|c| matches!(c, AppCapability::Storage(_)));

    // 1. Check every `source` HTTP URL against declared `http("origin")` capabilities.
    for source in &file.sources {
        for line in &source.lines {
            if line.key != "url" {
                continue;
            }
            let Some(SourceWord::Quoted(url)) = line.words.first() else {
                continue;
            };
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                continue;
            }
            let allowed = http_origins
                .iter()
                .any(|origin| url == origin || url.starts_with(&format!("{origin}/")));
            if !allowed {
                errors.push(AnalyzeError {
                    id: "analyze-undeclared-capability",
                    message: format!(
                        "`source {}` reaches `{url}`, which is not permitted by `app {} uses [...]`: add `http(\"{}\")`",
                        source.name,
                        app.root,
                        extract_origin(url)
                    ),
                    span: line.span,
                    related: Vec::new(),
                });
            }
        }
    }

    // 2. Check `routes`.
    if let Some(routes) = &file.routes {
        if !has_routes {
            errors.push(AnalyzeError {
                id: "analyze-undeclared-capability",
                message: format!(
                    "`routes` requires `routes` in `app {} uses [...]`",
                    app.root
                ),
                span: routes.span,
                related: Vec::new(),
            });
        }
    }

    // 3. Check timer tasks (`every`, `after`, `frame`).
    for comp in &file.components {
        for task in &comp.tasks {
            if matches!(
                task.kind,
                TaskKind::Every | TaskKind::After | TaskKind::Frame
            ) && !has_timers
            {
                errors.push(AnalyzeError {
                    id: "analyze-undeclared-capability",
                    message: format!(
                        "`task {}` uses a timer, which requires `timers` in `app {} uses [...]`",
                        task.name, app.root
                    ),
                    span: task.span,
                    related: Vec::new(),
                });
            }
        }
        // 4. Check persisted state.
        for p in &comp.persist {
            if !has_storage {
                errors.push(AnalyzeError {
                    id: "analyze-undeclared-capability",
                    message: format!(
                        "`state {} ... persist` requires `storage` in `app {} uses [...]`",
                        p.name, app.root
                    ),
                    span: p.span,
                    related: Vec::new(),
                });
            }
        }
    }

    // 5. Check origin collections.
    for col in file.collections() {
        if !has_storage {
            errors.push(AnalyzeError {
                id: "analyze-undeclared-capability",
                message: format!(
                    "`collection {}` requires `storage` in `app {} uses [...]`",
                    col.name, app.root
                ),
                span: col.span,
                related: Vec::new(),
            });
        }
    }
}

fn extract_origin(url: &str) -> String {
    if let Some(idx) = url.find("://") {
        let rest = &url[idx + 3..];
        let end = rest.find('/').map_or(url.len(), |s| idx + 3 + s);
        url[..end].to_string()
    } else {
        url.to_string()
    }
}
