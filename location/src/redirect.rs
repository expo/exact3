#![forbid(unsafe_code)]
//! Static single-hop redirects evaluated deterministically before route matching (LLP 1209 D1).
//!
//! Every redirect source pattern is statically disjoint from all declared route patterns and
//! every redirect target names a declared route, so redirects are acyclic by construction and
//! every resolved destination is validated through the typed location codec before returning.

use crate::codec::{escape, unescape};
use crate::model::{identifier, parts, refuse};
use crate::{Location, Reason, Refusal, Routes};
use alloc::collections::{BTreeMap, BTreeSet};
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

/// One unconditional redirect rule from a retired or aliased pattern to a declared target route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Redirect<'a> {
    pub from_pattern: &'a str,
    /// Target route name declared in the owning `Routes` table.
    pub to_route: &'a str,
    /// Pairs of `(target_param, source_capture)` mapping path captures into the destination.
    pub param_map: &'a [(&'a str, &'a str)],
    /// HTTP status code for web/server emission (301, 302, 307, or 308).
    pub status: u16,
}

/// The validated outcome of resolving a URL through a [`RedirectTable`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedRedirect {
    pub url: String,
    pub location: Location,
    pub redirected: bool,
    pub status: Option<u16>,
}

/// Validated, statically acyclic redirect table bound to a [`Routes`] table.
#[derive(Clone, Debug)]
pub struct RedirectTable<'a> {
    routes: &'a Routes<'a>,
    rules: &'a [Redirect<'a>],
}

impl<'a> RedirectTable<'a> {
    /// Validate redirect patterns, target routes, disjointness from declared routes, and mappings.
    pub fn new(routes: &'a Routes<'a>, rules: &'a [Redirect<'a>]) -> Result<Self, Refusal> {
        let bad = |detail: &str| {
            refuse(
                Reason::Table,
                detail,
                "declare disjoint redirects targeting declared routes with valid parameter mappings",
            )
        };
        let mut patterns: Vec<Vec<&str>> = Vec::with_capacity(rules.len());
        for rule in rules {
            if !matches!(rule.status, 301 | 302 | 307 | 308) {
                return Err(bad("redirect status"));
            }
            if !rule.from_pattern.starts_with('/') {
                return Err(bad(rule.from_pattern));
            }
            let segs: Vec<&str> = parts(rule.from_pattern).collect();
            let mut captures = BTreeSet::new();
            for seg in &segs {
                if let Some(name) = seg.strip_prefix(':') {
                    if !valid_capture(name) || !captures.insert(name) {
                        return Err(bad(rule.from_pattern));
                    }
                } else if !identifier(seg) {
                    return Err(bad(rule.from_pattern));
                }
            }
            if patterns.iter().any(|prev| intersects(prev, &segs)) {
                return Err(bad(rule.from_pattern));
            }
            for row in routes.rows() {
                let row_segs: Vec<&str> = parts(row.pattern).collect();
                let intersects_pages = routes.static_pages(row.name).is_none_or(|pages| {
                    !pages.is_empty()
                        && row_segs.iter().zip(&segs).all(|(route, from)| {
                            !route.starts_with(':') || from.starts_with(':') || pages.contains(from)
                        })
                });
                if intersects_pages && intersects(&row_segs, &segs) {
                    return Err(bad(rule.from_pattern));
                }
            }
            let target = routes.row(rule.to_route)?;
            let target_captures: BTreeSet<&str> = parts(target.pattern)
                .filter_map(|seg| seg.strip_prefix(':'))
                .collect();
            let mut mapped_targets = BTreeSet::new();
            for &(dst, src) in rule.param_map {
                if !captures.contains(src)
                    || !target_captures.contains(dst)
                    || !mapped_targets.insert(dst)
                {
                    return Err(bad(rule.from_pattern));
                }
            }
            for req in target_captures {
                if !mapped_targets.contains(req) {
                    return Err(bad(rule.to_route));
                }
            }
            patterns.push(segs);
        }
        Ok(Self { routes, rules })
    }

    /// Resolve a URL through static redirects and validate/canonicalize the resulting destination
    /// (including query parameters and `#fragment`) through the typed location codec.
    pub fn resolve(&self, raw: &str) -> Result<ResolvedRedirect, Refusal> {
        let (candidate, status) = Self::rewrite(self.rules, raw, |name| {
            self.routes.row(name).map(|row| row.pattern)
        })?;
        let location = self.routes.open_with_fragment(&candidate)?;
        let url = self.routes.url_with_fragment(&location)?;
        Ok(ResolvedRedirect {
            url,
            location,
            redirected: status.is_some(),
            status,
        })
    }

    /// Project path captures into the target before its typed route codec runs.
    pub fn rewrite(
        rules: &'a [Redirect<'a>],
        raw: &str,
        pattern: impl FnOnce(&str) -> Result<&'a str, Refusal>,
    ) -> Result<(String, Option<u16>), Refusal> {
        let (path, suffix) = raw.split_at(raw.find(['?', '#']).unwrap_or(raw.len()));
        let (candidate, status) = match Self::match_rule(rules, path)? {
            Some((rule, bound)) => {
                let target = pattern(rule.to_route)?;
                let mut next_path = String::new();
                for seg in parts(target) {
                    next_path.push('/');
                    if let Some(dst_name) = seg.strip_prefix(':') {
                        let src_name = rule
                            .param_map
                            .iter()
                            .find(|(d, _)| *d == dst_name)
                            .map(|(_, s)| *s)
                            .ok_or_else(|| {
                                refuse(Reason::Missing, dst_name, "map required redirect parameter")
                            })?;
                        let value = bound.get(src_name).ok_or_else(|| {
                            refuse(Reason::Missing, src_name, "capture source parameter")
                        })?;
                        next_path.push_str(&escape(value));
                    } else {
                        next_path.push_str(seg);
                    }
                }
                if next_path.is_empty() {
                    next_path.push('/');
                }
                next_path.push_str(suffix);
                (next_path, Some(rule.status))
            }
            None => (raw.to_owned(), None),
        };
        Ok((candidate, status))
    }

    fn match_rule(
        rules: &'a [Redirect<'a>],
        path: &str,
    ) -> Result<Option<(&'a Redirect<'a>, BTreeMap<&'a str, String>)>, Refusal> {
        if !path.starts_with('/') || path.starts_with("//") || path.contains(['?', '#', '\\']) {
            return Ok(None);
        }
        let incoming: Vec<String> = parts(path).map(unescape).collect::<Result<_, _>>()?;
        for rule in rules {
            let pattern: Vec<&str> = parts(rule.from_pattern).collect();
            if pattern.len() != incoming.len() {
                continue;
            }
            let mut bound = BTreeMap::new();
            let mut matched = true;
            for (pat, seg) in pattern.iter().zip(&incoming) {
                if let Some(name) = pat.strip_prefix(':') {
                    if seg.is_empty() || seg == "." || seg == ".." || seg.contains(['/', '\\']) {
                        matched = false;
                        break;
                    }
                    bound.insert(name, seg.clone());
                } else if *pat != seg {
                    matched = false;
                    break;
                }
            }
            if matched {
                return Ok(Some((rule, bound)));
            }
        }
        Ok(None)
    }
}

fn valid_capture(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '_' | '$'))
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_$".contains(&b))
}

fn intersects(a: &[&str], b: &[&str]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x == y || x.starts_with(':') || y.starts_with(':'))
}
