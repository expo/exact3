use crate::lex::{Tok, TokKind};

pub(crate) fn is_foreign_global(name: &str) -> bool {
    matches!(
        name,
        "window"
            | "document"
            | "process"
            | "global"
            | "self"
            | "top"
            | "parent"
            | "frames"
            | "opener"
            | "content"
            | "navigator"
            | "localStorage"
    )
}

pub(crate) fn is_nondeterministic_global(name: &str) -> bool {
    matches!(name, "setInterval" | "setImmediate" | "XMLHttpRequest")
}

/// Explicit ECMA-262 allowlist of pure deterministic `Math` constants and functions.
/// Every non-allowlisted property (including `random`, `valueOf`, `toString`,
/// `constructor`, `__proto__`) is denied or gated so `Math.valueOf()` cannot leak `Math`.
pub(crate) fn is_safe_math_member(prop: &str) -> bool {
    matches!(
        prop,
        "E" | "LN10"
            | "LN2"
            | "LOG2E"
            | "LOG10E"
            | "PI"
            | "SQRT1_2"
            | "SQRT2"
            | "abs"
            | "acos"
            | "acosh"
            | "asin"
            | "asinh"
            | "atan"
            | "atanh"
            | "atan2"
            | "cbrt"
            | "ceil"
            | "clz32"
            | "cos"
            | "cosh"
            | "exp"
            | "expm1"
            | "floor"
            | "fround"
            | "f16round"
            | "hypot"
            | "imul"
            | "log"
            | "log1p"
            | "log10"
            | "log2"
            | "max"
            | "min"
            | "pow"
            | "round"
            | "sign"
            | "sin"
            | "sinh"
            | "sqrt"
            | "tan"
            | "tanh"
            | "trunc"
    )
}

pub(crate) fn is_forbidden_builtin_specifier(spec: &str) -> bool {
    spec.starts_with("node:")
        || matches!(
            spec,
            "fs" | "fs/promises"
                | "path"
                | "child_process"
                | "os"
                | "net"
                | "http"
                | "https"
                | "vm"
                | "worker_threads"
                | "crypto"
                | "stream"
                | "stream/promises"
                | "buffer"
                | "url"
                | "module"
                | "process"
                | "dgram"
                | "dns"
                | "tls"
                | "zlib"
                | "readline"
                | "cluster"
                | "inspector"
                | "perf_hooks"
                | "v8"
                | "async_hooks"
                | "diagnostics_channel"
                | "timers/promises"
        )
}

pub(crate) fn is_continuation(kind: &TokKind) -> bool {
    matches!(
        kind,
        TokKind::Dot
            | TokKind::OptDot
            | TokKind::LParen
            | TokKind::LBracket
            | TokKind::TemplateStart
    )
}

const MAX_CONST_EXPR_DEPTH: usize = 64;

pub(crate) enum ConstStrEval {
    Value(String),
    Dynamic,
    TooDeep,
}

/// Evaluates a constant string atom (`"x"`, `` `x` ``, `` `${"a"}b` ``, or `(<const-str-expr>)`)
/// starting at `tokens[*idx]`, advancing `*idx` past it on success. Bounded by
/// `MAX_CONST_EXPR_DEPTH` so pathological parenthesized nesting cannot exhaust the stack.
fn eval_const_string_atom(tokens: &[Tok], idx: &mut usize, depth: usize) -> ConstStrEval {
    if depth > MAX_CONST_EXPR_DEPTH {
        return ConstStrEval::TooDeep;
    }
    match tokens.get(*idx).map(|t| &t.kind) {
        Some(TokKind::Str(s)) => {
            *idx += 1;
            ConstStrEval::Value(s.clone())
        }
        Some(TokKind::TemplateStart) => {
            let mut at = *idx + 1;
            let mut out = String::new();
            loop {
                match tokens.get(at).map(|t| &t.kind) {
                    Some(TokKind::Str(chunk)) => {
                        out.push_str(chunk);
                        at += 1;
                    }
                    Some(TokKind::TemplateExprStart) => {
                        at += 1;
                        let inner = match eval_const_string_expr(tokens, &mut at, depth + 1) {
                            ConstStrEval::Value(v) => v,
                            other => return other,
                        };
                        if !matches!(
                            tokens.get(at).map(|t| &t.kind),
                            Some(TokKind::TemplateExprEnd)
                        ) {
                            return ConstStrEval::Dynamic;
                        }
                        out.push_str(&inner);
                        at += 1;
                    }
                    Some(TokKind::TemplateEnd) => {
                        *idx = at + 1;
                        return ConstStrEval::Value(out);
                    }
                    _ => return ConstStrEval::Dynamic,
                }
            }
        }
        Some(TokKind::LParen) => {
            let mut at = *idx + 1;
            let inner = match eval_const_string_expr(tokens, &mut at, depth + 1) {
                ConstStrEval::Value(v) => v,
                other => return other,
            };
            if matches!(tokens.get(at).map(|t| &t.kind), Some(TokKind::RParen)) {
                *idx = at + 1;
                ConstStrEval::Value(inner)
            } else {
                ConstStrEval::Dynamic
            }
        }
        _ => ConstStrEval::Dynamic,
    }
}

/// Evaluates constant `+` concatenations of string/template/parenthesized atoms.
pub(crate) fn eval_const_string_expr(
    tokens: &[Tok],
    idx: &mut usize,
    depth: usize,
) -> ConstStrEval {
    if depth > MAX_CONST_EXPR_DEPTH {
        return ConstStrEval::TooDeep;
    }
    let mut at = *idx;
    let mut out = match eval_const_string_atom(tokens, &mut at, depth + 1) {
        ConstStrEval::Value(v) => v,
        other => return other,
    };
    while matches!(tokens.get(at).map(|t| &t.kind), Some(TokKind::Other('+'))) {
        at += 1;
        let rhs = match eval_const_string_atom(tokens, &mut at, depth + 1) {
            ConstStrEval::Value(v) => v,
            other => return other,
        };
        out.push_str(&rhs);
    }
    *idx = at;
    ConstStrEval::Value(out)
}

/// Finds the matching `RBracket` for `LBracket` at `open_idx`, returning `(eval, close_idx)`.
pub(crate) fn inspect_bracket_key(
    tokens: &[Tok],
    open_idx: usize,
) -> Option<(ConstStrEval, usize)> {
    if !matches!(
        tokens.get(open_idx).map(|t| &t.kind),
        Some(TokKind::LBracket)
    ) {
        return None;
    }
    let mut depth = 0usize;
    let mut close_idx = None;
    for (j, tok) in tokens.iter().enumerate().skip(open_idx) {
        match tok.kind {
            TokKind::LBracket => depth += 1,
            TokKind::RBracket => {
                depth -= 1;
                if depth == 0 {
                    close_idx = Some(j);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close_idx?;
    let mut at = open_idx + 1;
    let eval = match eval_const_string_expr(tokens, &mut at, 0) {
        ConstStrEval::Value(s) if at == close => ConstStrEval::Value(s),
        ConstStrEval::TooDeep => ConstStrEval::TooDeep,
        _ => ConstStrEval::Dynamic,
    };
    Some((eval, close))
}

/// Finds the matching `RParen` for `LParen` at `open_idx`.
pub(crate) fn find_matching_rparen(tokens: &[Tok], open_idx: usize) -> Option<usize> {
    if !matches!(tokens.get(open_idx).map(|t| &t.kind), Some(TokKind::LParen)) {
        return None;
    }
    let mut depth = 0usize;
    for (j, tok) in tokens.iter().enumerate().skip(open_idx) {
        match tok.kind {
            TokKind::LParen => depth += 1,
            TokKind::RParen | TokKind::ControlRParen => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether `LBracket` at `open_idx` is a computed member access (`recv[key]`) rather than
/// an array literal, destructuring pattern, or computed object-property declaration.
/// Includes `RBrace` and `Regex` receivers (`function(){}[k]`, `/a/[k]`) while distinguishing
/// `for (... of [arr])`, `yield [arr]`, and async-context `await [arr]` from receiver variables.
pub(crate) fn is_computed_member_bracket(
    tokens: &[Tok],
    open_idx: usize,
    in_for_of_lhs: bool,
    in_async_context: bool,
    last_rbrace_was_expr: bool,
) -> bool {
    let Some(prev_idx) = open_idx.checked_sub(1) else {
        return false;
    };
    let prev_after_dot = prev_idx
        .checked_sub(1)
        .is_some_and(|j| matches!(tokens[j].kind, TokKind::Dot | TokKind::OptDot));
    match &tokens[prev_idx].kind {
        TokKind::RBrace => last_rbrace_was_expr,
        TokKind::RParen
        | TokKind::RBracket
        | TokKind::Regex
        | TokKind::Str(_)
        | TokKind::Num
        | TokKind::TemplateEnd
        | TokKind::OptDot => true,
        TokKind::Ident(id) => {
            if prev_after_dot {
                return true;
            }
            if id == "of" {
                let is_for_of_kw = in_for_of_lhs
                    && prev_idx.checked_sub(1).is_some_and(|b| {
                        let b_dot = b
                            .checked_sub(1)
                            .is_some_and(|j| matches!(tokens[j].kind, TokKind::Dot | TokKind::OptDot));
                        matches!(&tokens[b].kind, TokKind::RBracket | TokKind::RBrace | TokKind::RParen)
                            || matches!(&tokens[b].kind, TokKind::Ident(lhs) if b_dot || !matches!(lhs.as_str(),
                                "typeof" | "void" | "delete" | "new" | "in" | "instanceof"
                                | "return" | "throw" | "yield" | "await" | "const" | "let" | "var" | "of"))
                    });
                return !is_for_of_kw;
            }
            if id == "yield" {
                return false;
            }
            if id == "await" {
                return !in_async_context;
            }
            !matches!(
                id.as_str(),
                "const"
                    | "let"
                    | "var"
                    | "return"
                    | "throw"
                    | "typeof"
                    | "delete"
                    | "void"
                    | "in"
                    | "instanceof"
                    | "new"
                    | "case"
                    | "else"
                    | "do"
                    | "export"
                    | "default"
                    | "extends"
            )
        }
        _ => false,
    }
}

/// Whether `tokens[open_idx + 1 .. close_idx]` matches a closed provably-numeric index grammar:
/// `[Num]`, `[+x]`/`[-x]`/`[~x]` (`x` is `Num` or `Ident`), `[x | Num]`, `[x & Num]`, or
/// `[x >>> Num]`. Rejects all conditionals, logical/nullish operators, commas, and strings.
pub(crate) fn is_provably_numeric_bracket(
    tokens: &[Tok],
    open_idx: usize,
    close_idx: usize,
) -> bool {
    let slice = &tokens[(open_idx + 1)..close_idx];
    let is_atom = |t: &Tok| matches!(t.kind, TokKind::Num | TokKind::Ident(_));
    match slice {
        [a] => matches!(a.kind, TokKind::Num),
        [op, a] => matches!(op.kind, TokKind::Other('+' | '-' | '~')) && is_atom(a),
        [a, op, b] => {
            is_atom(a)
                && matches!(op.kind, TokKind::Other('|' | '&'))
                && matches!(b.kind, TokKind::Num)
        }
        [a, g1, g2, g3, b] => {
            is_atom(a)
                && matches!(g1.kind, TokKind::Other('>'))
                && matches!(g2.kind, TokKind::Other('>'))
                && matches!(g3.kind, TokKind::Other('>'))
                && matches!(b.kind, TokKind::Num)
        }
        _ => false,
    }
}

/// Extracts static property name after `tokens[i]` from `.prop`, `?.prop`, `[<const-str>]`,
/// or `?.[<const-str>]`, returning `(prop_name, next_token_index, end_byte)`.
pub(crate) fn static_member_after(tokens: &[Tok], i: usize) -> Option<(String, usize, usize)> {
    match tokens.get(i + 1).map(|t| &t.kind) {
        Some(TokKind::Dot) => match tokens.get(i + 2) {
            Some(Tok {
                kind: TokKind::Ident(m),
                end,
                ..
            }) => Some((m.clone(), i + 3, *end)),
            _ => None,
        },
        Some(TokKind::OptDot) => match tokens.get(i + 2) {
            Some(Tok {
                kind: TokKind::Ident(m),
                end,
                ..
            }) => Some((m.clone(), i + 3, *end)),
            Some(Tok {
                kind: TokKind::LBracket,
                ..
            }) => {
                let (eval, close) = inspect_bracket_key(tokens, i + 2)?;
                let ConstStrEval::Value(key) = eval else {
                    return None;
                };
                Some((key, close + 1, tokens[close].end))
            }
            _ => None,
        },
        Some(TokKind::LBracket) => {
            let (eval, close) = inspect_bracket_key(tokens, i + 1)?;
            let ConstStrEval::Value(key) = eval else {
                return None;
            };
            Some((key, close + 1, tokens[close].end))
        }
        _ => None,
    }
}

/// Whether `LBrace` at `tokens[i]` starts an object literal rather than a statement/function/class block.
pub(crate) fn brace_opens_object_literal(tokens: &[Tok], i: usize, pending_fn_brace: bool) -> bool {
    if pending_fn_brace || i == 0 {
        return false;
    }
    match &tokens[i - 1].kind {
        TokKind::LParen | TokKind::LBracket => true,
        TokKind::Other('=' | ',' | ':' | '?' | '&' | '|' | '!') => true,
        TokKind::Ident(id) if matches!(id.as_str(), "return" | "throw" | "yield" | "await") => true,
        _ => false,
    }
}

/// Whether the token sequence starting at `pos` is a JavaScript assignment or update operator
/// (`=`, `+=`, `-=`, `*=`, `/=`, `%=`, `&=`, `|=`, `^=`, `**=`, `<<=`, `>>=`, `&&=`, `||=`, `??=`, `>>>=`, `++`, `--`).
fn is_assignment_op_at(tokens: &[Tok], pos: usize) -> bool {
    let k0 = tokens.get(pos).map(|t| &t.kind);
    let k1 = tokens.get(pos + 1).map(|t| &t.kind);
    let k2 = tokens.get(pos + 2).map(|t| &t.kind);
    let k3 = tokens.get(pos + 3).map(|t| &t.kind);
    match (k0, k1, k2, k3) {
        (Some(TokKind::PostfixUpdate), _, _, _) => true,
        (Some(TokKind::Other('=')), Some(TokKind::Other('=' | '>')), _, _) => false,
        (Some(TokKind::Other('=')), _, _, _) => true,
        (
            Some(TokKind::Other('+' | '-' | '*' | '/' | '%' | '&' | '|' | '^')),
            Some(TokKind::Other('=')),
            _,
            _,
        ) => true,
        (Some(TokKind::Other('*')), Some(TokKind::Other('*')), Some(TokKind::Other('=')), _) => {
            true
        }
        (Some(TokKind::Other('<')), Some(TokKind::Other('<')), Some(TokKind::Other('=')), _) => {
            true
        }
        (Some(TokKind::Other('>')), Some(TokKind::Other('>')), Some(TokKind::Other('=')), _) => {
            true
        }
        (Some(TokKind::Other('&')), Some(TokKind::Other('&')), Some(TokKind::Other('=')), _) => {
            true
        }
        (Some(TokKind::Other('|')), Some(TokKind::Other('|')), Some(TokKind::Other('=')), _) => {
            true
        }
        (Some(TokKind::Other('?')), Some(TokKind::Other('?')), Some(TokKind::Other('=')), _) => {
            true
        }
        (
            Some(TokKind::Other('>')),
            Some(TokKind::Other('>')),
            Some(TokKind::Other('>')),
            Some(TokKind::Other('=')),
        ) => true,
        _ => false,
    }
}

/// Whether `tokens[start_idx]` is enclosed at any nesting depth inside an object or array
/// destructuring assignment target (`({ window } = x)`, `({ a: { window } } = x)`,
/// `({ a: { window }, b = function(){;} } = x)`, `[window] = x`, `for ({ window } of xs)`).
fn is_inside_destructuring_target(tokens: &[Tok], start_idx: usize) -> bool {
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    for (j, tok) in tokens.iter().enumerate().skip(start_idx + 1) {
        match tok.kind {
            TokKind::LParen => paren_depth += 1,
            TokKind::RParen | TokKind::ControlRParen => {
                if paren_depth == 0 {
                    break;
                }
                paren_depth -= 1;
            }
            TokKind::LBrace => brace_depth += 1,
            TokKind::RBrace => {
                if brace_depth == 0 && paren_depth == 0 {
                    if is_assignment_op_at(tokens, j + 1)
                        || matches!(
                            tokens.get(j + 1).map(|t| &t.kind),
                            Some(TokKind::Ident(id)) if id == "of" || id == "in"
                        )
                    {
                        return true;
                    }
                    if matches!(
                        tokens.get(j + 1).map(|t| &t.kind),
                        Some(
                            TokKind::Other(',')
                                | TokKind::RBrace
                                | TokKind::RBracket
                                | TokKind::RParen
                        )
                    ) {
                        continue;
                    }
                    break;
                }
                brace_depth = brace_depth.saturating_sub(1);
            }
            TokKind::LBracket => bracket_depth += 1,
            TokKind::RBracket => {
                if bracket_depth == 0 && paren_depth == 0 {
                    if is_assignment_op_at(tokens, j + 1)
                        || matches!(
                            tokens.get(j + 1).map(|t| &t.kind),
                            Some(TokKind::Ident(id)) if id == "of" || id == "in"
                        )
                    {
                        return true;
                    }
                    if matches!(
                        tokens.get(j + 1).map(|t| &t.kind),
                        Some(
                            TokKind::Other(',')
                                | TokKind::RBrace
                                | TokKind::RBracket
                                | TokKind::RParen
                        )
                    ) {
                        continue;
                    }
                    break;
                }
                bracket_depth = bracket_depth.saturating_sub(1);
            }
            TokKind::Other(';') if brace_depth == 0 && bracket_depth == 0 && paren_depth == 0 => {
                break;
            }
            _ => {}
        }
    }
    false
}

/// Whether replacing `tokens[start_idx..end_idx]` with a call-expression trap would land
/// on a JavaScript assignment, update, or destructuring target (emitting invalid syntax).
pub(crate) fn is_assignment_target(tokens: &[Tok], start_idx: usize, end_idx: usize) -> bool {
    if start_idx > 0 && matches!(tokens[start_idx - 1].kind, TokKind::PrefixUpdate) {
        return true;
    }
    if is_assignment_op_at(tokens, end_idx) {
        return true;
    }
    // Check shorthand/element destructuring (`({ window } = x)`, `[window] = x`).
    let prev_delim = start_idx > 0
        && matches!(
            tokens[start_idx - 1].kind,
            TokKind::LBrace | TokKind::LBracket | TokKind::Other(',' | ':')
        );
    let next_delim = matches!(
        tokens.get(end_idx).map(|t| &t.kind),
        Some(TokKind::RBrace | TokKind::RBracket | TokKind::Other(',' | '='))
    );
    prev_delim && next_delim && is_inside_destructuring_target(tokens, start_idx)
}
