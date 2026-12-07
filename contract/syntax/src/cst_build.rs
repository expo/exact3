//! Grammar-aware lossless green CST builder (`LLP 1223.000` D4, `P19`).
//!
//! Folds parser-emitted completed-interval [`CstEvent`]s and raw [`RawToken`]s
//! into a byte-exact [`CstNode`] tree (`tree.text() == src` for every input,
//! valid or malformed), wrapping uncovered/recovered error regions cleanly under
//! [`SyntaxKind::Error`] and preserving bracket balance checks (`ParenGroup`,
//! `BracketGroup`, `BraceGroup`).

use crate::cst::{CstChild, CstNode, CstToken, SyntaxKind};
use crate::lex_raw::{RawKind, RawToken};
use crate::parser::blocks::CstEvent;

/// Convert a [`RawToken`] into a lossless [`CstToken`].
pub(crate) fn raw_to_cst_token(src: &str, rt: RawToken) -> CstToken {
    let kind = match rt.kind {
        RawKind::Bom | RawKind::Whitespace => SyntaxKind::Whitespace,
        RawKind::Newline => SyntaxKind::Newline,
        RawKind::Comment => SyntaxKind::Comment,
        RawKind::Slashdash => SyntaxKind::Slashdash,
        RawKind::Ident => SyntaxKind::Ident,
        RawKind::Number => SyntaxKind::Number,
        RawKind::UnitNumber => SyntaxKind::UnitLiteral,
        RawKind::Str => SyntaxKind::Str,
        RawKind::Template => SyntaxKind::Template,
        RawKind::HexColor => SyntaxKind::HexColor,
        RawKind::Punct => SyntaxKind::Punct,
        RawKind::Error => SyntaxKind::Error,
    };
    CstToken {
        kind,
        text: rt.text(src).to_string(),
        start: rt.start as usize,
        end: rt.end as usize,
        line: rt.line,
        col: rt.col,
    }
}

/// Fold `raw` tokens and parser `events` into a byte-exact hierarchical [`CstNode`].
pub(crate) fn build_cst(src: &str, raw: &[RawToken], events: Vec<CstEvent>) -> CstNode {
    // Tag parser-emitted grammar events (`true`) ahead of fallback delimiter groups (`false`).
    // Parser events finish in post-order (inner before outer), so when two grammar events own
    // the exact same `(start_raw, end_raw)` span (e.g. `Attr` wrapping `TernaryExpr`), the
    // outer event has the higher `seq` and must sort first.
    let mut tagged: Vec<(CstEvent, bool)> = events.into_iter().map(|e| (e, true)).collect();
    // Also collect balanced delimiter group spans `( )`, `[ ]`, `{ }` directly from `raw`
    // so balanced-group introspection works even on malformed/partial parses.
    let mut delim_stack: Vec<(usize, SyntaxKind, &str)> = Vec::new();
    let mut seq = 0u32;
    for (idx, &rt) in raw.iter().enumerate() {
        if rt.kind != RawKind::Punct {
            continue;
        }
        match rt.text(src) {
            "(" => delim_stack.push((idx, SyntaxKind::ParenGroup, ")")),
            "[" => delim_stack.push((idx, SyntaxKind::BracketGroup, "]")),
            "{" => delim_stack.push((idx, SyntaxKind::BraceGroup, "}")),
            closer @ (")" | "]" | "}") => {
                if let Some(pos) = delim_stack.iter().rposition(|&(_, _, c)| c == closer) {
                    let (start_i, kind, _) = delim_stack[pos];
                    delim_stack.truncate(pos);
                    let s = start_i as u32;
                    let e = (idx + 1) as u32;
                    // Skip adding a redundant BraceGroup/ParenGroup if a grammar event
                    // already owns the exact same `(start, end)` span.
                    let covered = tagged.iter().any(|(ev, is_grammar)| {
                        *is_grammar
                            && ev.start_raw == s
                            && ev.end_raw == e
                            && matches!(ev.kind, SyntaxKind::BraceBlock | SyntaxKind::ParenArgs)
                    });
                    if !covered {
                        tagged.push((
                            CstEvent {
                                start_raw: s,
                                end_raw: e,
                                kind,
                                seq,
                            },
                            false,
                        ));
                        seq = seq.wrapping_add(1);
                    }
                }
            }
            _ => {}
        }
    }
    // Any unclosed opening delimiter still yields an unbalanced group node up to EOF so
    // `CstNode::is_balanced()` detects unclosed delimiters accurately.
    for (start_i, kind, _) in delim_stack {
        tagged.push((
            CstEvent {
                start_raw: start_i as u32,
                end_raw: raw.len() as u32,
                kind,
                seq,
            },
            false,
        ));
        seq = seq.wrapping_add(1);
    }

    // Clamp and sort intervals: earlier start first, wider interval first, grammar events
    // before fallback delimiter groups, and higher post-order `seq` (outer) before inner.
    let n = raw.len() as u32;
    tagged.retain(|(e, _)| e.start_raw < e.end_raw && e.end_raw <= n);
    tagged.sort_by(|(a, ag), (b, bg)| {
        a.start_raw
            .cmp(&b.start_raw)
            .then_with(|| b.end_raw.cmp(&a.end_raw))
            .then_with(|| bg.cmp(ag))
            .then_with(|| b.seq.cmp(&a.seq))
    });
    // Drop exact duplicate `(start, end, kind)` events and strictly crossing overlaps.
    let mut clean: Vec<CstEvent> = Vec::with_capacity(tagged.len());
    for (ev, _) in tagged {
        if clean.last().is_some_and(|prev| {
            prev.start_raw == ev.start_raw && prev.end_raw == ev.end_raw && prev.kind == ev.kind
        }) {
            continue;
        }
        clean.push(ev);
    }

    let mut ev_idx = 0usize;
    let children = build_range(src, raw, &clean, &mut ev_idx, 0, raw.len(), "root");
    CstNode {
        kind: SyntaxKind::Root,
        address: "root".into(),
        children,
        start: 0,
        end: src.len(),
    }
}

fn build_range(
    src: &str,
    raw: &[RawToken],
    events: &[CstEvent],
    ev_idx: &mut usize,
    start: usize,
    end: usize,
    prefix: &str,
) -> Vec<CstChild> {
    let mut out = Vec::new();
    let mut cursor = start;
    let mut child_seq = 0usize;

    while *ev_idx < events.len() {
        let ev = events[*ev_idx];
        let es = ev.start_raw as usize;
        let ee = ev.end_raw as usize;

        // Past our range: hand back to parent.
        if es >= end {
            break;
        }
        // Starts before our cursor or crosses past our end: skip non-nested overlap.
        if es < cursor || ee > end {
            *ev_idx += 1;
            continue;
        }

        // Emit raw tokens before this event.
        while cursor < es {
            out.push(CstChild::Token(raw_to_cst_token(src, raw[cursor])));
            cursor += 1;
        }

        *ev_idx += 1;
        let addr = format!("{prefix}/{child_seq}");
        child_seq += 1;
        let inner = build_range(src, raw, events, ev_idx, es, ee, &addr);
        let byte_start = raw[es].start as usize;
        let byte_end = raw[ee - 1].end as usize;
        out.push(CstChild::Node(CstNode {
            kind: ev.kind,
            address: addr,
            children: inner,
            start: byte_start,
            end: byte_end,
        }));
        cursor = ee;
    }

    while cursor < end {
        out.push(CstChild::Token(raw_to_cst_token(src, raw[cursor])));
        cursor += 1;
    }
    out
}
