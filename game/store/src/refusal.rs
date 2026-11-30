//! Refusals of a hold that a read through a fallback took (LLP 1183.005 P2).
//!
//! A read of a column that falls back to another holds both, so a write of the
//! source conflicts with a read of the target. Each row names the column read and
//! the column held, and the accesses: one query, one row, or every row. Every row
//! takes the same arguments, so a delivery raises each from one place: the code,
//! the two columns' ids, from which its host names them, and the entity, if one
//! is refused. A development build panics with the row's sentence and the source
//! lines of both holds after it.

use crate::column::Column;
use crate::holds::{At, Conflict};
use crate::Entity;

macro_rules! refusals {
    ($( $name:ident($($arg:ident: $ty:ty),*) = $code:literal: $message:literal; )*) => {
        /// The rows, in the order written.
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy)]
        enum Row { $($name),* }
        /// Each row's code, by its place.
        #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
        const CODES: &[&str] = &[$($code),*];
        /// Each row's sentence, by its place.
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        const SAY: &[fn(u64, &'static str, u64, &'static str, u32, u32) -> String] = &[$(
            |$($arg: $ty),*| {
                let _ = ($(&$arg),*);
                format!($message)
            }
        ),*];
    };
}

// The web build reads these rows for the sidecar's templates and argument names.
// Each gives the advice that holds for every query shape: end the first access
// before the second begins, or read first, keep the values, and write after.
refusals! {
    own_query(read_id: u64, read: &'static str, held_id: u64, held: &'static str, index: u32, generation: u32) = "E0485": "a query that reads `{read}` and writes `{held}` is refused: a read of `{read}` holds `{held}` too, the column it falls back to; read `{read}` in a query of its own first and keep the values, then write `{held}` in a second query that does not read `{read}`";
    own_without(read_id: u64, read: &'static str, held_id: u64, held: &'static str, index: u32, generation: u32) = "E0525": "a query that writes `{held}` with `.without::<{read}>()` is refused: every row of `{held}` is a row of `{read}`, which falls back to it, so the filter leaves the query no row to write; it writes nothing, so remove the query";
    read_through(read_id: u64, read: &'static str, held_id: u64, held: &'static str, index: u32, generation: u32) = "E0487": "`{read}` of entity {index}v{generation} cannot be read while `{held}` is written: a read of `{read}` holds `{held}` too, the column it falls back to; read `{read}` before that write begins and keep the value, or read it after the write ends";
    held_through(read_id: u64, read: &'static str, held_id: u64, held: &'static str, index: u32, generation: u32) = "E0488": "`{held}` of entity {index}v{generation} cannot be written while `{read}` is read: `{read}` falls back to `{held}`, so its read holds `{held}` too; copy what the read gives out of it and write after the read ends";
    queries_through(read_id: u64, read: &'static str, held_id: u64, held: &'static str, index: u32, generation: u32) = "E0489": "a query is refused where it meets another hold of `{held}`: a read of `{read}` holds `{held}` too, the column it falls back to, and one of the two writes `{held}`; end the first before the second begins, or read `{read}` first, keep the values, and write `{held}` after";
    read_whole(read_id: u64, read: &'static str, held_id: u64, held: &'static str, index: u32, generation: u32) = "E0527": "`{read}` cannot be read whole while `{held}` is written: a read of `{read}` holds `{held}` too, the column it falls back to; end the write of `{held}` first, or read `{read}` before it begins";
}

/// What took a refused hold, for the advice its refusal gives.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Door {
    /// A borrow of one entity's row.
    Row,
    /// A query, dense or by rows, on the rows its shape matches.
    Query,
    /// A read of every row: pages, or a watch.
    Whole,
    /// A query whose plan reads a column that falls back to one it writes,
    /// refused before it takes a hold; `Empty`, one that excludes the column
    /// read, so writes no row.
    Own,
    Empty,
}

/// Panics for a refused hold of `column` where one of the two holds was taken
/// for a read of `read`, which falls back to `column`: the new one when
/// `reading`, else the one it met (`conflict`, which a query refused by its
/// own plan has none of). `entity` is the row of a [`Door::Row`].
#[cold]
#[inline(never)]
pub(crate) fn through(
    column: &Column,
    read: &Column,
    reading: bool,
    door: Door,
    entity: Option<Entity>,
    at: At,
    conflict: Option<&Conflict>,
) -> ! {
    let row = match door {
        Door::Own => Row::own_query,
        Door::Empty => Row::own_without,
        Door::Row if reading => Row::read_through,
        Door::Row => Row::held_through,
        Door::Query => Row::queries_through,
        Door::Whole => Row::read_whole,
    };
    let (index, generation) = entity.map_or((0, 0), |e| (e.index, e.generation));
    let (read_id, read) = (read.kind().id(), read.kind().name());
    let (held_id, held) = (column.kind().id(), column.kind().name());
    #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
    {
        let _ = (at, conflict);
        exact_game_data::refusal::raise_refusal(exact_game_data::refusal::Refusal {
            code: CODES[row as usize],
            arguments: vec![
                read_id.into(),
                read.into(),
                held_id.into(),
                held.into(),
                index.into(),
                generation.into(),
            ],
        })
    }
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    {
        let said = SAY[row as usize](read_id, read, held_id, held, index, generation);
        let Some(conflict) = conflict else {
            panic!("{said} (the query at {at})");
        };
        let by = match (conflict.query, conflict.whole, conflict.mutable) {
            (false, ..) => "borrow",
            (true, false, _) => "query",
            (true, true, true) => "query that writes every row",
            (true, true, false) => "read of every row",
        };
        panic!(
            "{said} (the {by} at {} holds `{held}`, and this is at {at})",
            conflict.at
        );
    }
}
