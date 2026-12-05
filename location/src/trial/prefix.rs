use crate::codec::{escape, split_query, unescape};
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

/// Context uses a framed path prefix; outlets retain the query spelling.
pub struct Prefix;
impl Spelling for Prefix {
    fn name(&self) -> &'static str {
        "prefix"
    }
    fn extra_forms(&self) -> usize {
        1
    }
    fn write(&self, table: &Routes, mut w: Wire) -> Result<String, Refusal> {
        if let Some(c) = w.context.take() {
            w.path = format!("/in/{}/at{}", escape(&c), w.path);
        }
        Query.write(table, w)
    }
    fn read(&self, table: &Routes, url: &str) -> Result<Wire, Refusal> {
        let mut w = Query.read(table, url)?;
        if w.context.is_some() {
            return Err(refuse(
                Reason::Syntax,
                "context query",
                "put context in the path prefix for this candidate",
            ));
        }
        if let Some(tail) = w.path.strip_prefix("/in/") {
            let (context, path) = tail.split_once("/at/").ok_or_else(|| {
                refuse(
                    Reason::Syntax,
                    "context prefix",
                    "write /in/encoded-context/at/destination",
                )
            })?;
            w.context = Some(unescape(context)?);
            w.path = format!("/{path}");
        }
        // A context-free path must still obey the common query grammar.
        split_query(url)?;
        Ok(w)
    }
}
