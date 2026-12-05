use crate::codec::{escape, join_query, split_query, unescape};
use crate::model::refuse;
use crate::*;
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

/// Outlets use one parenthesized path group, with escaped recursive locations.
pub struct Grouped;
impl Spelling for Grouped {
    fn name(&self) -> &'static str {
        "grouped"
    }
    fn extra_forms(&self) -> usize {
        1
    }
    fn write(&self, table: &Routes, mut w: Wire) -> Result<String, Refusal> {
        if !w.outlets.is_empty() {
            w.path.push('(');
            for (i, (name, location)) in w.outlets.into_iter().enumerate() {
                if i != 0 {
                    w.path.push(';');
                }
                w.path.push_str(&name);
                w.path.push('=');
                w.path.push_str(&escape(&location));
            }
            w.path.push(')');
        }
        w.outlets = Default::default();
        Query.write(table, w)
    }
    fn read(&self, table: &Routes, url: &str) -> Result<Wire, Refusal> {
        let (path, query) = split_query(url)?;
        let (base, group) = match path.split_once('(') {
            Some((base, group)) => (
                base,
                Some(group.strip_suffix(')').ok_or_else(|| {
                    refuse(
                        Reason::Syntax,
                        "outlet group",
                        "close the parenthesized outlet group",
                    )
                })?),
            ),
            None => (path.as_str(), None),
        };
        let mut w = Query.read(table, &join_query(base, query))?;
        if !w.outlets.is_empty() {
            return Err(refuse(
                Reason::Syntax,
                "query outlets",
                "put outlets in a parenthesized path group for this candidate",
            ));
        }
        if let Some(group) = group {
            if group.is_empty() {
                return Err(refuse(
                    Reason::Syntax,
                    "empty group",
                    "omit an empty outlet group",
                ));
            }
            for item in group.split(';') {
                let (name, location) = item.split_once('=').ok_or_else(|| {
                    refuse(
                        Reason::Syntax,
                        "outlet entry",
                        "write name=encoded-location",
                    )
                })?;
                if !crate::model::identifier(name) {
                    return Err(refuse(Reason::Syntax, name, "use a declared outlet name"));
                }
                if w.outlets.insert(name.into(), unescape(location)?).is_some() {
                    return Err(refuse(Reason::Duplicate, name, "supply each outlet once"));
                }
            }
        }
        Ok(w)
    }
}
