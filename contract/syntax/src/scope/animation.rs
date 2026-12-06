//! Animation shorthand slot analysis shared by [`super::rescope`].

use exact_motion::animation::{is_easing, Role, Slots};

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
