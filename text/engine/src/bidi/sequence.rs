use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
fn neutral(c: C) -> bool {
    matches!(c, B | S | WS | ON | FSI | LRI | RLI | PDI)
}
fn as_strong(c: C) -> C {
    if matches!(c, EN | AN) {
        R
    } else {
        c
    }
}
pub(super) async fn resolve(
    seq: &[usize],
    types: &[C],
    original: &[C],
    chars: &[char],
    level: u8,
    (eos, initial): (C, C),
    work: &mut crate::work::Work,
) -> Vec<C> {
    let mut t = crate::work::collect(work, seq.iter().map(|&i| types[i])).await;
    // W1–W3 use the original strong class until the European digits resolve.
    let mut prev = initial;
    let mut strong = initial;
    for c in &mut t {
        charge!(work);
        if *c == NSM {
            *c = if isolate(prev) || prev == PDI {
                ON
            } else {
                prev
            }
        }
        prev = *c;
        match *c {
            EN if strong == AL => *c = AN,
            L | R | AL => strong = *c,
            _ => (),
        }
        if *c == AL {
            *c = R
        }
    }
    for i in 1..t.len().saturating_sub(1) {
        charge!(work);
        match (t[i - 1], t[i], t[i + 1]) {
            (EN, ES | CS, EN) => t[i] = EN,
            (AN, CS, AN) => t[i] = AN,
            _ => (),
        }
    }
    let mut i = 0;
    while i < t.len() {
        charge!(work);
        if t[i] != ET {
            i += 1;
            continue;
        }
        let start = i;
        while i < t.len() && t[i] == ET {
            charge!(work);
            i += 1
        }
        if start > 0 && t[start - 1] == EN || t.get(i) == Some(&EN) {
            t[start..i].fill(EN)
        }
    }
    strong = if initial == AL { R } else { initial };
    for c in &mut t {
        charge!(work);
        match *c {
            ET | CS | ES => *c = ON,
            EN if strong == L => *c = L,
            L | R => strong = *c,
            _ => (),
        }
    }
    let embed = direction(level);
    // N0 visits matched pairs by opening position, including nested pairs.
    let mut stack = vec![];
    let mut pairs = alloc::collections::BTreeMap::new();
    for (i, &idx) in seq.iter().enumerate() {
        charge!(work);
        if t[i] != ON {
            continue;
        }
        if let Some((partner, kind)) = bidi_bracket(chars[idx]) {
            match kind {
                BidiBracketType::Open => {
                    if stack.len() == 63 {
                        pairs.clear();
                        break;
                    }
                    stack.push((i, canonical(partner)))
                }
                BidiBracketType::Close => {
                    if let Some(j) = stack.iter().rposition(|&(_, c)| c == canonical(chars[idx])) {
                        pairs.insert(stack[j].0, i);
                        stack.truncate(j)
                    }
                }
            }
        }
    }
    let mut cursor = 0;
    let mut preceding = as_strong(if initial == AL { R } else { initial });
    for (open, close) in pairs {
        charge!(work);
        for &c in &t[cursor..open] {
            charge!(work);
            if matches!(as_strong(c), R | L) {
                preceding = as_strong(c)
            }
        }
        cursor = open;
        let mut enclosed = None;
        for &c in &t[open + 1..close] {
            charge!(work);
            let c = as_strong(c);
            if c == embed {
                enclosed = Some(c);
                break;
            }
            if matches!(c, R | L) {
                enclosed = Some(c)
            }
        }
        if let Some(inner) = enclosed {
            let c = if inner == embed || preceding != inner {
                embed
            } else {
                inner
            };
            for pos in [open, close] {
                t[pos] = c;
                let mut j = pos + 1;
                while j < t.len() && original[seq[j]] == NSM {
                    charge!(work);
                    t[j] = c;
                    j += 1
                }
            }
        }
    }
    i = 0;
    while i < t.len() {
        charge!(work);
        if !neutral(t[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < t.len() && neutral(t[i]) {
            charge!(work);
            i += 1
        }
        let before = if start > 0 {
            as_strong(t[start - 1])
        } else if initial == AL {
            R
        } else {
            initial
        };
        let after = as_strong(t.get(i).copied().unwrap_or(eos));
        t[start..i].fill(if before == after { before } else { embed });
    }
    t
}
