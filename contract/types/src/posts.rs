//! Posts name a literal canvas surface or a live iframe id. Canvas-only apps
//! retain literal target checking; repeated iframe instances may compute ids.
use super::{Sink, TypeError};
use contract_syntax::{Expr, File, Node, Span, Stmt};
use std::collections::BTreeSet;

#[derive(Default)]
struct Targets<'a> {
    canvases: BTreeSet<&'a str>,
    frames: BTreeSet<&'a str>,
    dynamic_frames: bool,
    has_frames: bool,
}

/// A call refused as ambiguous (`ambiguous`, LLP 1089 D1) is not checked.
pub(super) fn check_targets(file: &File, ambiguous: &BTreeSet<Span>, sink: &mut Sink) {
    let mut targets = Targets::default();
    for c in &file.components {
        view(&c.view, &mut targets);
    }
    for c in &file.components {
        for a in &c.actions {
            stmts(&a.body, &targets, ambiguous, sink);
        }
    }
}
fn view<'a>(nodes: &'a [Node], out: &mut Targets<'a>) {
    for n in Node::walk(nodes) {
        let Node::Element { tag, attrs, .. } = n else {
            continue;
        };
        if tag == "iframe" {
            out.has_frames = true;
            for a in attrs.iter().filter(|a| a.name == "id") {
                if let Expr::Str(id, _) = &a.value {
                    out.frames.insert(id);
                } else {
                    out.dynamic_frames = true;
                }
            }
        }
        for a in attrs
            .iter()
            .filter(|a| a.name == "surface" && tag == "canvas")
        {
            if let Expr::Ident(name, _) | Expr::Call(name, _, _) = &a.value {
                out.canvases.insert(name);
            }
        }
    }
}
fn stmts(body: &[Stmt], targets: &Targets<'_>, ambiguous: &BTreeSet<Span>, sink: &mut Sink) {
    for s in body {
        match s {
            Stmt::Command { name, args, span }
                if name == "sendGameMessage" && !ambiguous.contains(span) =>
            {
                let issue = match args.as_slice() {
                    [Expr::Str(surface, at), Expr::Str(topic, _), _] if !topic.is_empty() => {
                        (!targets.canvases.contains(surface.as_str())).then(|| (
                            *at, format!("sendGameMessage names no canvas surface `{surface}`")))
                    }
                    _ => Some((*span, "sendGameMessage needs a literal canvas name, a literal nonempty topic and a payload".into())),
                };
                if let Some((span, message)) = issue {
                    sink.push(TypeError {
                        id: "type-game-message",
                        span,
                        message,
                    });
                }
            }
            Stmt::Command { name, args, span }
                if name == "postMessage" && !ambiguous.contains(span) =>
            {
                let Some(Expr::Str(target, target_span)) = args.get(1) else {
                    if !targets.has_frames {
                        sink.push(TypeError {
                            id: "type-post-message",
                            message: "a canvas target is named literally; string expressions address iframe ids".into(),
                            span: *span,
                        });
                    }
                    continue;
                };
                let canvas = targets.canvases.contains(target.as_str());
                let frame = targets.frames.contains(target.as_str());
                let message = if canvas && frame {
                    Some(format!("postMessage target `{target}` is ambiguous: both a canvas surface and an iframe id"))
                } else if !canvas && !frame && !targets.dynamic_frames {
                    Some(format!(
                        "`postMessage(message, \"{target}\")` names no canvas surface or iframe id"
                    ))
                } else {
                    None
                };
                if let Some(message) = message {
                    sink.push(TypeError {
                        id: "type-post-message",
                        message,
                        span: *target_span,
                    });
                }
            }
            Stmt::If {
                then, otherwise, ..
            } => {
                stmts(then, targets, ambiguous, sink);
                stmts(otherwise, targets, ambiguous, sink);
            }
            Stmt::Match { some, none, .. } => {
                stmts(&some.1, targets, ambiguous, sink);
                stmts(none, targets, ambiguous, sink);
            }
            Stmt::MatchArms { arms, .. } => {
                for arm in arms {
                    stmts(&arm.body, targets, ambiguous, sink);
                }
            }
            Stmt::Call { body, .. } => stmts(body, targets, ambiguous, sink),
            Stmt::Let { .. }
            | Stmt::Assign { .. }
            | Stmt::Command { .. }
            | Stmt::Send { .. }
            | Stmt::Refresh { .. }
            | Stmt::More { .. }
            | Stmt::Retry { .. } => {}
        }
    }
}
