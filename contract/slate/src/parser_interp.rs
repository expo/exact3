//! Token-aware string interpolation scanner with exact source byte span mapping
//! (`LLP 1229.005` D3.1).

use crate::cst::*;
use crate::lexer::lex;
use crate::parser::Parser;
use contract_hir_api::Span;

impl Parser<'_> {
    pub(crate) fn split_interpolation(&mut self, raw: String, span: Span) -> Expr {
        let src_bytes = self.src.as_bytes();
        let start = span.start as usize;
        let end = span.end as usize;
        let has_raw_slice = start < end && end <= src_bytes.len() && src_bytes[start] == b'"';

        let (decoded, byte_map, escaped_brace, body_end) = if has_raw_slice {
            let body_start = start + 1;
            let body_end = if end > body_start && src_bytes[end - 1] == b'"' {
                end - 1
            } else {
                end
            };
            decode_with_map(self.src, body_start, body_end)
        } else {
            // Fallback when synthesized without raw source quotes.
            let mut decoded = String::with_capacity(raw.len());
            let mut byte_map = Vec::with_capacity(raw.len() + 1);
            let mut escaped_brace = Vec::with_capacity(raw.len());
            let bytes = raw.as_bytes();
            let mut p = 0usize;
            while p < bytes.len() {
                if bytes[p] == b'\\'
                    && p + 1 < bytes.len()
                    && (bytes[p + 1] == b'{' || bytes[p + 1] == b'}')
                {
                    decoded.push(bytes[p + 1] as char);
                    byte_map.push(start + p);
                    escaped_brace.push(true);
                    p += 2;
                    continue;
                }
                let ch = raw[p..].chars().next().unwrap();
                let clen = ch.len_utf8();
                decoded.push(ch);
                for k in 0..clen {
                    byte_map.push(start + p + k);
                    escaped_brace.push(false);
                }
                p += clen;
            }
            byte_map.push(end);
            (decoded, byte_map, escaped_brace, end)
        };

        let bytes = decoded.as_bytes();
        let has_unescaped_open = bytes
            .iter()
            .enumerate()
            .any(|(i, &b)| b == b'{' && !escaped_brace[i]);
        if !has_unescaped_open {
            return Expr::Str(decoded, span);
        }

        let mut parts = Vec::new();
        let mut lit = String::new();
        let mut lit_start: Option<usize> = None;
        let mut i = 0usize;

        while i < bytes.len() {
            if bytes[i] == b'{' && !escaped_brace[i] {
                if !lit.is_empty() {
                    let ls = lit_start.unwrap_or(start);
                    let le = byte_map[i];
                    parts.push(Expr::Str(
                        std::mem::take(&mut lit),
                        Span::new(self.module, ls as u32, le as u32),
                    ));
                    lit_start = None;
                }
                let open_i = i;
                i += 1;
                let expr_start = i;
                let mut depth = 1usize;
                let mut in_inner_str = false;
                while i < bytes.len() && depth > 0 {
                    let b = bytes[i];
                    if in_inner_str {
                        if b == b'\\' && i + 1 < bytes.len() {
                            i += 2;
                            continue;
                        }
                        if b == b'"' {
                            in_inner_str = false;
                        }
                        i += 1;
                        continue;
                    }
                    if b == b'"' {
                        in_inner_str = true;
                        i += 1;
                        continue;
                    }
                    if b == b'{' && !escaped_brace[i] {
                        depth += 1;
                        i += 1;
                        continue;
                    }
                    if b == b'}' && !escaped_brace[i] {
                        depth -= 1;
                        if depth > 0 {
                            i += 1;
                        }
                        continue;
                    }
                    i += 1;
                }
                if depth > 0 {
                    self.diags.push(SlateDiag::new(
                        "S007",
                        "unclosed `{` in string interpolation",
                        Span::new(self.module, byte_map[open_i] as u32, body_end as u32),
                    ));
                    break;
                }
                let expr_end = i;
                i += 1; // consume closing `}`

                let sub_src = &decoded[expr_start..expr_end];
                let map_offset = |off: u32| -> u32 {
                    let idx = (expr_start + off as usize).min(byte_map.len() - 1);
                    byte_map[idx] as u32
                };
                let map_span = |s: Span| -> Span {
                    Span::new(self.module, map_offset(s.start), map_offset(s.end))
                };

                if sub_src.trim().is_empty() {
                    self.diags.push(SlateDiag::new(
                        "S007",
                        "empty `{}` string interpolation",
                        Span::new(
                            self.module,
                            byte_map[open_i] as u32,
                            byte_map[expr_end.min(byte_map.len() - 1)] as u32,
                        ),
                    ));
                    continue;
                }

                let mut sub_diags = Vec::new();
                let mut none_sink = None;
                let toks = lex(self.module, sub_src, &mut none_sink, &mut sub_diags);
                for mut d in sub_diags {
                    d.span = map_span(d.span);
                    self.diags.push(d);
                }
                let mut sub_p = Parser {
                    module: self.module,
                    src: sub_src,
                    tokens: toks,
                    pos: 0,
                    diags: Vec::new(),
                    ternary_questions: std::collections::BTreeSet::new(),
                    ternary_colons: std::collections::BTreeSet::new(),
                };
                let mut parsed = sub_p.parse_expr();
                sub_p.skip_newlines();
                if sub_p.peek().kind != TokenKind::Eof {
                    let extra = sub_p.peek().clone();
                    sub_p.diags.push(SlateDiag::new(
                        "S007",
                        format!(
                            "unexpected trailing token `{}` in string interpolation",
                            extra.text
                        ),
                        extra.span,
                    ));
                }
                remap_expr_spans(&mut parsed, &map_span);
                for mut d in sub_p.diags {
                    d.span = map_span(d.span);
                    self.diags.push(d);
                }
                parts.push(parsed);
                continue;
            }
            if lit_start.is_none() {
                lit_start = Some(byte_map[i]);
            }
            let ch = decoded[i..].chars().next().unwrap();
            lit.push(ch);
            i += ch.len_utf8();
        }

        if !lit.is_empty() {
            let ls = lit_start.unwrap_or(start);
            parts.push(Expr::Str(
                lit,
                Span::new(self.module, ls as u32, body_end as u32),
            ));
        }
        if parts.len() == 1 && matches!(parts[0], Expr::Str(..)) {
            parts.into_iter().next().unwrap()
        } else {
            Expr::Interpolated(parts, span)
        }
    }
}

fn decode_with_map(
    src: &str,
    body_start: usize,
    body_end: usize,
) -> (String, Vec<usize>, Vec<bool>, usize) {
    let inner = &src[body_start..body_end];
    let bytes = inner.as_bytes();
    let mut decoded = String::with_capacity(inner.len());
    let mut byte_map = Vec::with_capacity(inner.len() + 1);
    let mut escaped_brace = Vec::with_capacity(inner.len());
    let mut p = 0usize;
    while p < bytes.len() {
        let src_off = body_start + p;
        if bytes[p] == b'\\' && p + 1 < bytes.len() {
            let next = bytes[p + 1];
            let (ch, is_esc_brace) = match next {
                b'"' => ('"', false),
                b'\\' => ('\\', false),
                b'n' => ('\n', false),
                b't' => ('\t', false),
                b'r' => ('\r', false),
                b'$' => ('$', false),
                b'{' => ('{', true),
                b'}' => ('}', true),
                other => (other as char, false),
            };
            decoded.push(ch);
            byte_map.push(src_off);
            escaped_brace.push(is_esc_brace);
            p += 2;
            continue;
        }
        let ch = inner[p..].chars().next().unwrap();
        let clen = ch.len_utf8();
        decoded.push(ch);
        for k in 0..clen {
            byte_map.push(src_off + k);
            escaped_brace.push(false);
        }
        p += clen;
    }
    byte_map.push(body_end);
    (decoded, byte_map, escaped_brace, body_end)
}

fn remap_pattern_spans(pat: &mut MatchPattern, map: &impl Fn(Span) -> Span) {
    match pat {
        MatchPattern::Wildcard(s)
        | MatchPattern::Str(_, s)
        | MatchPattern::StrOr(_, s)
        | MatchPattern::Int(_, s)
        | MatchPattern::Bool(_, s)
        | MatchPattern::Null(s)
        | MatchPattern::Ident(_, s)
        | MatchPattern::Outcome { span: s, .. } => *s = map(*s),
        MatchPattern::Variant { args, span, .. } => {
            *span = map(*span);
            for a in args {
                remap_pattern_spans(a, map);
            }
        }
    }
}

fn remap_expr_spans(expr: &mut Expr, map: &impl Fn(Span) -> Span) {
    match expr {
        Expr::Int(_, s)
        | Expr::Float(_, s)
        | Expr::UnitLit(_, s)
        | Expr::Bool(_, s)
        | Expr::Str(_, s)
        | Expr::HexColor(_, s)
        | Expr::Anchor(_, s)
        | Expr::Null(s)
        | Expr::Ident(_, s)
        | Expr::Hole(s) => *s = map(*s),
        Expr::Interpolated(parts, s)
        | Expr::List {
            items: parts,
            span: s,
        } => {
            *s = map(*s);
            for p in parts {
                remap_expr_spans(p, map);
            }
        }
        Expr::Unary { expr, span, .. }
        | Expr::NamedArg {
            value: expr, span, ..
        } => {
            *span = map(*span);
            remap_expr_spans(expr, map);
        }
        Expr::Binary {
            left, right, span, ..
        }
        | Expr::Coalesce { left, right, span }
        | Expr::Index {
            base: left,
            index: right,
            span,
        } => {
            *span = map(*span);
            remap_expr_spans(left, map);
            remap_expr_spans(right, map);
        }
        Expr::Ternary {
            cond,
            yes,
            no,
            span,
        } => {
            *span = map(*span);
            remap_expr_spans(cond, map);
            remap_expr_spans(yes, map);
            remap_expr_spans(no, map);
        }
        Expr::Field { base, span, .. } => {
            *span = map(*span);
            remap_expr_spans(base, map);
        }
        Expr::Call { callee, args, span } => {
            *span = map(*span);
            remap_expr_spans(callee, map);
            for a in args {
                remap_expr_spans(a, map);
            }
        }
        Expr::With { base, fields, span } => {
            *span = map(*span);
            remap_expr_spans(base, map);
            for (_, v) in fields {
                remap_expr_spans(v, map);
            }
        }
        Expr::Match {
            subject,
            arms,
            span,
        } => {
            *span = map(*span);
            remap_expr_spans(subject, map);
            for (p, e) in arms {
                remap_pattern_spans(p, map);
                remap_expr_spans(e, map);
            }
        }
        Expr::Lambda { body, span, .. } => {
            *span = map(*span);
            remap_expr_spans(body, map);
        }
        Expr::Record { fields, span } => {
            *span = map(*span);
            for (_, v) in fields {
                remap_expr_spans(v, map);
            }
        }
    }
}
