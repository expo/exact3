//! A Contract routes table as the location table reads it: every row in the main place,
//! its path parameters those its pattern captures and the router's parameter record
//! declares, then the declared query names, all text. Both engines open a URL through this
//! one rule.
use crate::*;
use alloc::{string::String, vec::Vec};

/// One declared route row.
#[derive(Clone, Copy, Debug)]
pub struct Declared<'a> {
    pub name: &'a str,
    pub pattern: &'a str,
    /// The index of the parent row.
    pub parent: Option<usize>,
    pub notfound: bool,
}

/// The canonical URL of `raw` under the table, or its refusal; `None` checks the table
/// alone and answers the empty string. `params` are the router's declared parameter
/// names and `queries` the table's query names. An unmatched URL is spelled by the
/// notfound row when there is one and the whole table reopens that spelling.
pub fn canonical(
    rows: &[Declared<'_>],
    params: &[&str],
    queries: &[&str],
    raw: Option<&str>,
) -> Result<String, Refusal> {
    let params: Vec<Vec<_>> = rows
        .iter()
        .map(|r| {
            r.pattern
                .split('/')
                .filter_map(|s| s.strip_prefix(':'))
                .filter(|n| params.contains(n))
                .map(|name| (name, true))
                .chain(queries.iter().map(|q| (*q, false)))
                .map(|(name, required)| Param {
                    name,
                    kind: Kind::Text,
                    required,
                })
                .collect()
        })
        .collect();
    let routes: Vec<_> = rows
        .iter()
        .zip(&params)
        .filter(|(r, _)| !r.notfound)
        .map(|(r, params)| Route {
            name: r.name,
            pattern: r.pattern,
            params,
            places: &[Place::Main],
            contexts: &[],
            default_context: None,
            outlets: &[],
            // A parent index past the rows names no row, which the table refuses.
            parent: r.parent.map(|p| rows.get(p).map_or("", |r| r.name)),
            presentation: Presentation::Column,
        })
        .collect();
    let table = Routes::new(&routes)?;
    let Some(url) = raw else {
        return Ok(String::new());
    };
    match table.open(url) {
        Ok(value) => table.url(&value),
        Err(error) if error.reason == Reason::UnknownRoute => {
            let Some(i) = rows.iter().position(|r| r.notfound) else {
                return Err(error);
            };
            let Some(first) = routes.first() else {
                return Err(undeclared());
            };
            let fallback = [Route {
                name: "notfound",
                pattern: "/",
                params: &params[i],
                parent: None,
                ..first.clone()
            }];
            let spelled = Routes::new(&fallback)?.unmatched_url(url)?;
            // Dot segments can leave the fallback's spelling on a declared row, so it is
            // reopened against the whole table: a row that opens it spells it, a row that
            // refuses it refuses the URL, and only a spelling no row matches stays notfound's.
            match table.open(&spelled) {
                Ok(value) => table.url(&value),
                Err(error) if error.reason == Reason::UnknownRoute => Ok(spelled),
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
}

/// The refusal of a router whose parameter record is not the declared one.
pub fn undeclared() -> Refusal {
    refuse(
        Reason::Table,
        "router parameter declaration",
        "supply the router's typed Params record",
    )
}
