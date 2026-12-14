//! Contract vNext static analysis rules (`LLP 1218.000`, `LLP 1223.002` D4):
//! Complete capability-closed `app Root uses [...]` header verification.

use crate::AnalyzeError;
use contract_syntax::ast::vnext::AppCapability;
use contract_syntax::{Component, File, Node, SourceWord, Span, Stmt, TaskKind};
use std::collections::BTreeSet;

/// Closed table of recognized capability-bearing named grants (`LLP 1223.002` D4).
const KNOWN_NAMED_CAPABILITIES: &[&str] = &[
    "audio",
    "camera",
    "clipboard",
    "files",
    "haptics",
    "midi",
    "open-url",
    "share",
    "wakelock",
    "window",
];

/// Map a capability-bearing host command to its required named capability.
/// Purely UI-local DOM/focus/dialog commands (`showModal`, `close`, `focus`, `blur`,
/// `preventDefault`, `stopPropagation`, `scrollIntoView`, `scrollBy`, `showPopover`,
/// `hidePopover`, `togglePopover`, etc.) return `None` (`LLP 1223.002` D4).
fn command_capability(name: &str) -> Option<&'static str> {
    match name {
        "playSound" | "playSounds" | "stopSounds" | "setSounds" => Some("audio"),
        "copyText" => Some("clipboard"),
        "saveFile"
        | "showOpenFilePicker"
        | "showDirectoryPicker"
        | "showSaveFilePicker"
        | "requestPermission"
        | "showPicker" => Some("files"),
        "haptic" => Some("haptics"),
        "requestMIDIAccess" | "sendMIDI" => Some("midi"),
        "openURL" => Some("open-url"),
        "share" => Some("share"),
        "openWindow"
        | "setWindowOpacity"
        | "hideWindow"
        | "requestFullscreen"
        | "exitFullscreen"
        | "requestPictureInPicture"
        | "exitPictureInPicture"
        | "openDevTools" => Some("window"),
        _ => None,
    }
}

/// Verify that when `file` declares an explicit `app Root uses [...]` header,
/// every HTTP `source` origin, `routes` table, timer `task`/`sequence`, `persist`/
/// `keep`/`collection` storage use, and capability-bearing host command or module
/// across BOTH `file.components` and `expanded_root` is covered by the declared set.
pub(crate) fn check_capabilities(
    file: &File,
    expanded_root: &Component,
    errors: &mut Vec<AnalyzeError>,
) {
    let Some(app) = file.app_decl() else {
        return;
    };

    let mut http_origins: BTreeSet<String> = BTreeSet::new();
    let mut named_caps: BTreeSet<&str> = BTreeSet::new();
    let mut has_routes = false;
    let mut has_timers = false;
    let mut has_storage = false;

    let module_names: BTreeSet<&str> = file.modules.iter().map(|m| m.name.as_str()).collect();

    for cap in &app.capabilities {
        match cap {
            AppCapability::Http(origin, span) => {
                match contract_types::normalize_http_origin(origin) {
                    Ok(norm) => {
                        http_origins.insert(norm);
                    }
                    Err(why) => errors.push(AnalyzeError {
                        id: "analyze-undeclared-capability",
                        message: format!(
                            "`http(\"{origin}\")` in `app {} uses [...]` is not a valid HTTP origin: {why}",
                            app.root
                        ),
                        span: *span,
                        related: Vec::new(),
                    }),
                }
            }
            AppCapability::Routes(_) => has_routes = true,
            AppCapability::Timers(_) => has_timers = true,
            AppCapability::Storage(_) => has_storage = true,
            AppCapability::Named(name, span) => {
                if !KNOWN_NAMED_CAPABILITIES.contains(&name.as_str())
                    && !module_names.contains(name.as_str())
                {
                    errors.push(AnalyzeError {
                        id: "analyze-unknown-capability",
                        message: format!(
                            "unknown capability `{name}` in `app {} uses [...]`: known capabilities are `http(\"origin\")`, `routes`, `timers`, `storage`, {}, or a declared `module` name",
                            app.root,
                            KNOWN_NAMED_CAPABILITIES
                                .iter()
                                .map(|c| format!("`{c}`"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        span: *span,
                        related: Vec::new(),
                    });
                } else {
                    named_caps.insert(name.as_str());
                }
            }
        }
    }

    // 1. Check every `source` URL (`Bare` or `Quoted`) via canonical `normalize_http_origin`.
    for source in &file.sources {
        for line in &source.lines {
            if line.key != "url" {
                continue;
            }
            let Some(SourceWord::Quoted(url) | SourceWord::Bare(url)) = line.words.first() else {
                continue;
            };
            match contract_types::normalize_http_origin(url) {
                Ok(norm) => {
                    if !http_origins.contains(&norm) {
                        errors.push(AnalyzeError {
                            id: "analyze-undeclared-capability",
                            message: format!(
                                "`source {}` reaches `{norm}`, which is not permitted by `app {} uses [...]`: add `http(\"{norm}\")`",
                                source.name, app.root
                            ),
                            span: line.span,
                            related: Vec::new(),
                        });
                    }
                }
                Err(why) => {
                    errors.push(AnalyzeError {
                        id: "analyze-undeclared-capability",
                        message: format!(
                            "`source {}` URL `{url}` has no static HTTP origin permitted by `app {} uses [...]`: {why}",
                            source.name, app.root
                        ),
                        span: line.span,
                        related: Vec::new(),
                    });
                }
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

    // 3. Walk both `file.components` and `expanded_root` (deduplicating by span so lifted
    //    child/imported components are caught without double-reporting root items).
    let mut seen_spans: BTreeSet<(String, Span)> = BTreeSet::new();
    let mut push_once = |cap: &str, span: Span, msg: String| {
        if seen_spans.insert((cap.to_string(), span)) {
            errors.push(AnalyzeError {
                id: "analyze-undeclared-capability",
                message: msg,
                span,
                related: Vec::new(),
            });
        }
    };

    for comp in file.components.iter().chain(std::iter::once(expanded_root)) {
        for task in &comp.tasks {
            if matches!(
                task.kind,
                TaskKind::Every | TaskKind::After | TaskKind::Frame
            ) && !has_timers
            {
                push_once(
                    "timers",
                    task.span,
                    format!(
                        "`task {}` uses a timer, which requires `timers` in `app {} uses [...]`",
                        task.name, app.root
                    ),
                );
            }
        }
        for seq in &comp.sequences {
            if !has_timers {
                push_once(
                    "timers",
                    seq.span,
                    format!(
                        "`sequence {}` uses a timer, which requires `timers` in `app {} uses [...]`",
                        seq.name, app.root
                    ),
                );
            }
        }
        for p in &comp.persist {
            if !has_storage {
                push_once(
                    "storage",
                    p.span,
                    format!(
                        "`state {} ... persist` requires `storage` in `app {} uses [...]`",
                        p.name, app.root
                    ),
                );
            }
        }
        for r in &comp.resources {
            if r.keep && !has_storage {
                push_once(
                    "storage",
                    r.span,
                    format!(
                        "`resource {} ... keep` requires `storage` in `app {} uses [...]`",
                        r.name, app.root
                    ),
                );
            }
            if r.source == "exactMIDI" && !named_caps.contains("midi") {
                push_once(
                    "midi",
                    r.span,
                    format!(
                        "`exactMIDI()` requires `midi` in `app {} uses [...]`",
                        app.root
                    ),
                );
            }
            if let Some(mod_name) = matching_module(&r.source, &module_names) {
                if !named_caps.contains(mod_name) {
                    push_once(
                        mod_name,
                        r.span,
                        format!(
                            "`resource {}` calls module `{mod_name}`, which requires `{mod_name}` in `app {} uses [...]`",
                            r.name, app.root
                        ),
                    );
                }
            }
        }
        for action in &comp.actions {
            check_stmt_capabilities(
                &action.body,
                &named_caps,
                &module_names,
                &app.root,
                &mut push_once,
            );
        }
    }

    // 4. Check `midimessage` handlers in expanded view -> require `midi`.
    if !named_caps.contains("midi") {
        for node in Node::walk(&expanded_root.view) {
            if let Node::Element { attrs, .. } = node {
                for a in attrs {
                    if a.name == "midimessage" {
                        push_once(
                            "midi",
                            a.span,
                            format!(
                                "`midimessage=` requires `midi` in `app {} uses [...]`",
                                app.root
                            ),
                        );
                    }
                }
            }
        }
    }

    // 5. Check origin collections -> require `storage`.
    for col in file.collections() {
        if !has_storage {
            push_once(
                "storage",
                col.span,
                format!(
                    "`collection {}` requires `storage` in `app {} uses [...]`",
                    col.name, app.root
                ),
            );
        }
    }
}

fn matching_module<'a>(callee: &str, module_names: &BTreeSet<&'a str>) -> Option<&'a str> {
    if let Some(&m) = module_names.get(callee) {
        return Some(m);
    }
    if let Some((prefix, _)) = callee.split_once('.') {
        if let Some(&m) = module_names.get(prefix) {
            return Some(m);
        }
    }
    None
}

fn check_stmt_capabilities<'a>(
    stmts: &[Stmt],
    named_caps: &BTreeSet<&str>,
    module_names: &BTreeSet<&'a str>,
    app_root: &str,
    push_once: &mut impl FnMut(&str, Span, String),
) {
    for stmt in stmts {
        match stmt {
            Stmt::Command { name, span, .. } => {
                if let Some(cap) = command_capability(name) {
                    if !named_caps.contains(cap) {
                        push_once(
                            cap,
                            *span,
                            format!(
                                "`{name}(...)` requires `{cap}` in `app {app_root} uses [...]`"
                            ),
                        );
                    }
                } else if let Some(mod_name) = matching_module(name, module_names) {
                    if !named_caps.contains(mod_name) {
                        push_once(
                            mod_name,
                            *span,
                            format!(
                                "`{name}(...)` requires `{mod_name}` in `app {app_root} uses [...]`"
                            ),
                        );
                    }
                }
            }
            Stmt::Send { source, span, .. } => {
                if let Some(cap) = command_capability(source) {
                    if !named_caps.contains(cap) {
                        push_once(
                            cap,
                            *span,
                            format!(
                                "`send ... = {source}(...)` requires `{cap}` in `app {app_root} uses [...]`"
                            ),
                        );
                    }
                } else if let Some(mod_name) = matching_module(source, module_names) {
                    if !named_caps.contains(mod_name) {
                        push_once(
                            mod_name,
                            *span,
                            format!(
                                "`send ... = {source}(...)` requires `{mod_name}` in `app {app_root} uses [...]`"
                            ),
                        );
                    }
                }
            }
            Stmt::If {
                then, otherwise, ..
            } => {
                check_stmt_capabilities(then, named_caps, module_names, app_root, push_once);
                check_stmt_capabilities(otherwise, named_caps, module_names, app_root, push_once);
            }
            Stmt::Match { some, none, .. } => {
                check_stmt_capabilities(&some.1, named_caps, module_names, app_root, push_once);
                check_stmt_capabilities(none, named_caps, module_names, app_root, push_once);
            }
            Stmt::MatchArms { arms, .. } => {
                for arm in arms {
                    check_stmt_capabilities(
                        &arm.body,
                        named_caps,
                        module_names,
                        app_root,
                        push_once,
                    );
                }
            }
            Stmt::Call { body, .. } => {
                check_stmt_capabilities(body, named_caps, module_names, app_root, push_once);
            }
            Stmt::Assign { .. }
            | Stmt::Let { .. }
            | Stmt::Refresh { .. }
            | Stmt::More { .. }
            | Stmt::Retry { .. } => {}
        }
    }
}
