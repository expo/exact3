//! Animation shorthand slot analysis and keyframes rescoping shared by [`super::rescope`].

use super::{Kind, Scope, R};
use crate::ast::{Expr, TemplatePart};
use crate::parser::SyntaxError;
use crate::Span;
use exact_motion::animation::{is_easing, Role, Slots};

/// One part of an `animation` literal: text to read, or a computed value.
enum Part<'a> {
    Text(&'a mut String),
    Computed,
}

/// Rewrite keyframes names inside an `animation` or `animation-name` attribute.
pub(super) fn rewrite(scope: &Scope, value: &mut Expr, shorthand: bool) -> R {
    match value {
        Expr::Str(text, span) => {
            let span = *span;
            let mut parts = [Part::Text(text)];
            keyframes_in(scope, &mut parts, shorthand, span)
        }
        Expr::Template(template, span) => {
            let span = *span;
            let mut parts: Vec<Part<'_>> = template
                .iter_mut()
                .map(|part| match part {
                    TemplatePart::Text(text) => Part::Text(text),
                    TemplatePart::Expr(_) => Part::Computed,
                })
                .collect();
            keyframes_in(scope, &mut parts, shorthand, span)
        }
        Expr::Ternary(_, yes, no, _) => {
            rewrite(scope, yes, shorthand)?;
            rewrite(scope, no, shorthand)
        }
        Expr::Match { some, none, .. } => {
            rewrite(scope, some, shorthand)?;
            rewrite(scope, none, shorthand)
        }
        _ => Ok(()),
    }
}

/// Resolve and rename the keyframes names in a literal's text parts.
fn keyframes_in(scope: &Scope, parts: &mut [Part<'_>], shorthand: bool, span: Span) -> R {
    const HOLE: char = '\u{1}';
    let combined: String = parts
        .iter()
        .map(|part| match part {
            Part::Text(text) => text.as_str(),
            Part::Computed => "\u{1}",
        })
        .collect();
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    for (at, decl) in split_top(&combined, ',', 0) {
        let lead = decl.len() - decl.trim_start().len();
        let tokens: Vec<(usize, &str)> = split_top(decl.trim(), ' ', at + lead)
            .into_iter()
            .filter(|(_, t)| !t.is_empty())
            .collect();
        let names: Vec<(usize, &str)> = if shorthand {
            let roles = literal_roles(&tokens, HOLE, |t| {
                let bare = t.trim_matches(|c| c == '"' || c == '\'');
                scope.split_qualified(bare).is_some()
            });
            let mut names = Vec::new();
            for (i, &(at, t)) in tokens.iter().enumerate() {
                if t.contains(HOLE) {
                    continue;
                }
                let (can_name, can_other) = roles[i];
                let all = can_name && !can_other;
                let some = can_name && can_other;
                if all {
                    names.push((at, t));
                } else if some {
                    let bare = t.trim_matches(|c| c == '"' || c == '\'');
                    if scope
                        .get(Kind::Keyframes, bare)
                        .is_some_and(|to| to != bare)
                    {
                        return Err(SyntaxError {
                            id: "contract-animation-ambiguous",
                            message: format!(
                                "`{t}` beside a computed value is the animation's name or a keyword depending on the value when it runs, and `{t}` here is keyframes another file's `{t}` renamed; quote the name (`'{bare}'`) or name the keyframes otherwise (LLP 1091 D5)"
                            ),
                            span,
                        });
                    }
                }
            }
            names
        } else {
            tokens
                .into_iter()
                .filter(|(_, t)| !t.contains(HOLE))
                .collect()
        };
        for (start, token) in names {
            let quoted = token.len() >= 2
                && ((token.starts_with('"') && token.ends_with('"'))
                    || (token.starts_with('\'') && token.ends_with('\'')));
            let (name, start) = if quoted {
                (&token[1..token.len() - 1], start + 1)
            } else {
                (token, start)
            };
            if name == "none" || (!quoted && name.eq_ignore_ascii_case("none")) {
                continue;
            }
            if let Some(to) = scope.resolve(Kind::Keyframes, name, span)? {
                if to != name {
                    edits.push((start..start + name.len(), to.to_owned()));
                }
            }
        }
    }
    if edits.is_empty() {
        return Ok(());
    }
    let mut out = combined;
    for (range, to) in edits.into_iter().rev() {
        out.replace_range(range, &to);
    }
    let mut segments = out.split(HOLE);
    let mut segment = segments.next();
    for part in parts.iter_mut() {
        match part {
            Part::Text(text) => {
                if let Some(to) = segment.take() {
                    if text.as_str() != to {
                        **text = to.to_owned();
                    }
                }
            }
            Part::Computed => segment = segments.next(),
        }
    }
    Ok(())
}

/// What a computed part of a shorthand may be: any part.
const ROLES: [Role; 7] = [
    Role::Time,
    Role::Easing,
    Role::Count,
    Role::Direction,
    Role::Fill,
    Role::Play,
    Role::Name,
];

/// For each literal part of one animation, whether some reading `motion`
/// would accept takes it as the name, and whether some takes it as anything
/// else. A computed part (holding `hole`) whose text says its kind is that
/// kind; any other may be any kind of value, or empty (no part at all). Read
/// exactly, at any length, by the slots each prefix can leave filled: those
/// reachable from the start, and those from which the rest still reads.
pub(super) fn literal_roles(
    tokens: &[(usize, &str)],
    hole: char,
    is_ns_name: impl Fn(&str) -> bool,
) -> Vec<(bool, bool)> {
    use std::collections::HashSet;
    let known = |t: &str| {
        let quoted = t.len() >= 2
            && ((t.starts_with('"') && t.ends_with('"'))
                || (t.starts_with('\'') && t.ends_with('\'')));
        if quoted {
            Some(Role::Name)
        } else if t.contains('(') && is_easing(t) {
            Some(Role::Easing)
        } else {
            None
        }
    };
    let step = |state: &Slots, token: &str| -> Vec<(Slots, bool)> {
        let mut out = Vec::new();
        if !token.contains(hole) {
            let mut next = state.clone();
            if let Some(role) = next.take(token) {
                out.push((next, role == Role::Name));
            } else if is_ns_name(token) && next.fill(Role::Name) {
                out.push((next, true));
            }
            return out;
        }
        match known(token) {
            Some(role) => {
                let mut next = state.clone();
                if next.fill(role) {
                    out.push((next, role == Role::Name));
                }
            }
            None => {
                if token.chars().all(|c| c == hole) {
                    out.push((state.clone(), false));
                }
                out.push((Slots::default(), false));
                for role in ROLES {
                    let mut next = Slots::default();
                    if next.fill(role) {
                        out.push((next, role == Role::Name));
                    }
                }
                for role in ROLES {
                    let mut next = state.clone();
                    if next.fill(role) {
                        out.push((next, role == Role::Name));
                    }
                }
            }
        }
        out
    };
    let n = tokens.len();
    let mut forward: Vec<HashSet<Slots>> = vec![HashSet::new(); n + 1];
    forward[0].insert(Slots::default());
    for i in 0..n {
        let next: HashSet<Slots> = forward[i]
            .iter()
            .flat_map(|s| step(s, tokens[i].1).into_iter().map(|(t, _)| t))
            .collect();
        forward[i + 1] = next;
    }
    let mut alive: Vec<HashSet<Slots>> = vec![HashSet::new(); n + 1];
    alive[n] = forward[n].clone();
    for i in (0..n).rev() {
        let keep: HashSet<Slots> = forward[i]
            .iter()
            .filter(|s| {
                step(s, tokens[i].1)
                    .iter()
                    .any(|(t, _)| alive[i + 1].contains(t))
            })
            .cloned()
            .collect();
        alive[i] = keep;
    }
    (0..n)
        .map(|i| {
            let mut roles = (false, false);
            for s in &alive[i] {
                for (t, named) in step(s, tokens[i].1) {
                    if alive[i + 1].contains(&t) {
                        if named {
                            roles.0 = true;
                        } else {
                            roles.1 = true;
                        }
                    }
                }
            }
            roles
        })
        .collect()
}

/// `s` split at `sep` outside parentheses, each piece with its byte offset
/// (plus `base`), as `motion`'s `split_top_level` splits.
pub(super) fn split_top(s: &str, sep: char, base: usize) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            c if c == sep && depth == 0 => {
                out.push((base + start, &s[start..i]));
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push((base + start, &s[start..]));
    out
}
