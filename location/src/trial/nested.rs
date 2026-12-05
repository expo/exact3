use crate::codec::{decode_destination, join_query, split_query, unescape};
use crate::model::{parts, refuse};
use crate::*;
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

/// Context and resource patterns concatenate; each query key has one route owner.
pub struct Nested;
#[derive(Clone, Debug)]
pub struct Pattern<'a> {
    pub path: String,
    pub route: &'a str,
    pub context: Option<&'a str>,
    context_segments: usize,
}
fn query_keys<'a>(row: &Route<'a>) -> BTreeSet<&'a str> {
    row.params
        .iter()
        .map(|p| p.name)
        .filter(|name| !parts(row.pattern).any(|segment| segment.strip_prefix(':') == Some(name)))
        .collect()
}
fn overlaps(a: &str, b: &str) -> bool {
    let a: Vec<_> = parts(a).collect();
    let b: Vec<_> = parts(b).collect();
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| *a == b || a.starts_with(':') || b.starts_with(':'))
}
impl Nested {
    pub fn patterns<'a>(table: &Routes<'a>) -> Result<Vec<Pattern<'a>>, Refusal> {
        let mut patterns = Vec::new();
        for row in table.rows() {
            patterns.push(Pattern {
                path: row.pattern.into(),
                route: row.name,
                context: None,
                context_segments: 0,
            });
            for context in row.contexts {
                let c = table.row(context)?;
                if !query_keys(c).is_disjoint(&query_keys(row)) {
                    return Err(refuse(Reason::Table, format!("{} and {} share a query key", c.name, row.name),
                        "give context and resource query parameters distinct names for nested paths"));
                }
                patterns.push(Pattern {
                    path: format!("{}{}", c.pattern, row.pattern),
                    route: row.name,
                    context: Some(c.name),
                    context_segments: parts(c.pattern).count(),
                });
            }
        }
        for (i, a) in patterns.iter().enumerate() {
            for b in &patterns[..i] {
                if overlaps(&a.path, &b.path) {
                    return Err(refuse(
                        Reason::Table,
                        format!("{} overlaps {}", a.path, b.path),
                        "choose disjoint ordinary and context-prefixed route patterns",
                    ));
                }
            }
        }
        Ok(patterns)
    }
    pub fn route_path<'a>(table: &Routes<'a>, path: &str) -> Result<Pattern<'a>, Refusal> {
        let patterns = Self::patterns(table)?;
        if !path.starts_with('/') || path.starts_with("//") || path.contains(['?', '#', '\\']) {
            return Err(refuse(
                Reason::Syntax,
                "nested path",
                "use an origin-relative route path",
            ));
        }
        let segments = parts(path).map(unescape).collect::<Result<Vec<_>, _>>()?;
        patterns
            .into_iter()
            .find(|p| {
                let pattern: Vec<_> = parts(&p.path).collect();
                pattern.len() == segments.len()
                    && pattern.iter().zip(&segments).all(|(p, s)| {
                        if p.starts_with(':') {
                            !s.is_empty()
                        } else {
                            *p == s
                        }
                    })
            })
            .ok_or_else(|| {
                refuse(
                    Reason::UnknownRoute,
                    path,
                    "use a declared ordinary or context-prefixed path",
                )
            })
    }
}
impl Spelling for Nested {
    fn name(&self) -> &'static str {
        "nested"
    }
    fn extra_forms(&self) -> usize {
        0
    }
    fn write(&self, table: &Routes, mut w: Wire) -> Result<String, Refusal> {
        Self::patterns(table)?;
        if let Some(c) = w.context.take() {
            let (path, query) = split_query(&c)?;
            w.path = format!("{path}{}", w.path);
            for (key, value) in query {
                if w.query.insert(key.clone(), value).is_some() {
                    return Err(refuse(
                        Reason::Duplicate,
                        key,
                        "give each nested query key one route owner",
                    ));
                }
            }
        }
        Query.write(table, w)
    }
    fn read(&self, table: &Routes, url: &str) -> Result<Wire, Refusal> {
        let mut w = Query.read(table, url)?;
        if w.context.is_some() {
            return Err(refuse(
                Reason::Syntax,
                "context query",
                "put context in the nested path for this candidate",
            ));
        }
        let pattern = Self::route_path(table, &w.path)?;
        if let Some(context) = pattern.context {
            let row = table.row(context)?;
            let owned = query_keys(row);
            let mut query = BTreeMap::new();
            for key in owned {
                if let Some(value) = w.query.remove(key) {
                    query.insert(key.to_owned(), value);
                }
            }
            let segments: Vec<_> = parts(&w.path).collect();
            let context_path = format!("/{}", segments[..pattern.context_segments].join("/"));
            // Use the ordinary destination codec for typed context arguments as well.
            decode_destination(table, &context_path, query.clone())?;
            w.context = Some(join_query(&context_path, query));
            w.path = format!("/{}", segments[pattern.context_segments..].join("/"));
        }
        Ok(w)
    }
}
