use super::{copy_slice, ComputedStyle, CoreFault, StyleOperand, StyleValue, TokenWork};
use alloc::vec::Vec;

#[derive(Clone, Copy)]
enum Resolution {
    Fresh(StyleOperand),
    Active(usize),
    Done(Option<StyleValue>),
}

pub(super) struct Declaration {
    token: u16,
    order: usize,
    resolution: Resolution,
}

pub(super) fn declaration(token: u16, order: usize, operand: StyleOperand) -> Declaration {
    Declaration {
        token,
        order,
        resolution: Resolution::Fresh(operand),
    }
}

pub(super) fn resolve_tokens(
    mut local: Vec<Declaration>,
    parent: Option<&ComputedStyle>,
    work: &TokenWork,
) -> Result<Vec<(u16, Option<StyleValue>)>, CoreFault> {
    let inherited = parent.map_or(&[][..], ComputedStyle::custom_tokens);
    if local.is_empty() {
        return copy_slice(inherited);
    }
    // Within a token the last matching declaration wins the cascade.
    local.sort_unstable_by(|a, b| {
        work.visit();
        a.token.cmp(&b.token).then_with(|| b.order.cmp(&a.order))
    });
    local.dedup_by_key(|d| d.token);
    let mut path: Vec<(usize, Option<StyleValue>)> = Vec::new();
    path.try_reserve_exact(local.len())?;
    for start in 0..local.len() {
        let mut at = start;
        let mut value = loop {
            work.visit();
            match local[at].resolution {
                Resolution::Done(v) => break v,
                Resolution::Active(cycle) => {
                    // Fallbacks inside a cycle do not validate any of its members.
                    for (i, _) in path.drain(cycle..) {
                        work.visit();
                        local[i].resolution = Resolution::Done(None);
                    }
                    break None;
                }
                Resolution::Fresh(StyleOperand::Value(v) | StyleOperand::Implied(v)) => {
                    local[at].resolution = Resolution::Done(Some(v));
                    break Some(v);
                }
                Resolution::Fresh(StyleOperand::Var { token, fallback }) => {
                    local[at].resolution = Resolution::Active(path.len());
                    path.push((at, fallback));
                    let next = local.binary_search_by_key(&token, |d| {
                        work.visit();
                        d.token
                    });
                    match next {
                        Ok(i) => at = i,
                        Err(_) => break parent.and_then(|p| p.token(token)),
                    }
                }
            }
        };
        while let Some((i, fallback)) = path.pop() {
            work.visit();
            value = value.or(fallback);
            local[i].resolution = Resolution::Done(value);
        }
    }

    let mut tokens = Vec::new();
    tokens.try_reserve_exact(local.len() + inherited.len())?;
    let mut inherited = inherited.iter().copied().peekable();
    for d in local {
        while inherited.peek().is_some_and(|p| p.0 < d.token) {
            work.visit();
            tokens.push(inherited.next().unwrap());
        }
        if inherited.peek().is_some_and(|p| p.0 == d.token) {
            inherited.next();
        }
        let Resolution::Done(value) = d.resolution else {
            unreachable!()
        };
        tokens.push((d.token, value));
    }
    tokens.extend(inherited);
    Ok(tokens)
}
