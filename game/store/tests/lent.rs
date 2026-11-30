//! Rows lent for writing, and every read made while they are lent: one cell for
//! each way the store lends rows (its rows are `Form`) and each read (`Read`),
//! with the outcome the store's law gives it (LLP 1183 D4; LLP 1183.005 P1, P2).
//! A cell is allowed, with why its read cannot alias a row then lent, or refused,
//! by the refusal's name. Each runs with the hold checks as shipped and, in a
//! development build, with both turned off by their seeded faults: a guard
//! reaches its row when its caller dereferences it, so an unchecked read of a
//! guarded row is the caller's to keep apart, and a slice is the store's own
//! reference, so an unchecked read of a column a run writes is refused as a
//! checked one is. These run under Miri (`scripts/miri`).
//!
//! A staging's commit, a spawn, an insert, a remove and a despawn take the
//! store exclusively, so the compiler refuses a read while one applies: they
//! have no cell.

use exact_game_data::{fnv1a, Data, DecodeError, Reader, Shape, Writer};
use exact_game_store::*;
use std::hint::black_box;
use std::panic::{catch_unwind, AssertUnwindSafe};

const LIST: ListId = ListId(1);

macro_rules! component {
    ($ty:ident, $index:expr, $class:ident) => {
        #[repr(transparent)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        struct $ty(u32);
        impl Component for $ty {
            const ID: u64 = fnv1a(stringify!($ty).as_bytes());
            const LIST: ListId = LIST;
            const INDEX: u32 = $index;
            const CLASS: Class = Class::$class;
            const LISTED: Listed = Listed::by_the_list_macro();
        }
        impl Stored for $ty {}
        impl Data for $ty {
            fn encode(&self, w: &mut Writer) {
                self.0.encode(w);
            }
            fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
                u32::decode(r).map(Self)
            }
            fn shape() -> Shape {
                Shape::U32
            }
        }
    };
}

component!(Source, 0, Saved);
component!(DerivedVal, 1, Derived);
component!(Tag, 2, Saved);
component!(Link, 3, Saved);

/// The row a lender is at when the read is made, and the rows around it.
const AT: usize = 4;
const PASSED: usize = 0;
const AHEAD: usize = 5;
const OUTSIDE: usize = 3;
const OTHER_PAGE: usize = 65;

/// A store of pages of 64 rows. Entities 0 to 5, 64 and 65 have a `Source` of
/// their index, and all of those but 3 a `Tag`, so a lender filtered by `Tag`
/// lends rows 0 to 2 and 4 to 5 of the first page and two rows of the second.
/// Entity 1 has a `DerivedVal` of its own, and the lender's row links to 3.
fn world() -> (Store, Vec<Entity>) {
    let kinds = vec![
        Kind::saved::<Source>(Source::ID, "Source", 64),
        Kind::derived::<DerivedVal>(DerivedVal::ID, "DerivedVal", 64),
        Kind::saved::<Tag>(Tag::ID, "Tag", 64),
        Kind::saved::<Link>(Link::ID, "Link", 64),
    ];
    let mut s = Store::new(64, vec![(LIST, kinds)]);
    // SAFETY: `Source` and `DerivedVal` are both `#[repr(transparent)]` over `u32`.
    unsafe { s.set_fallback::<Source, DerivedVal>() };
    let es: Vec<Entity> = (0..66).map(|_| s.spawn(())).collect();
    for i in [0, 1, 2, 3, 4, 5, 64, 65] {
        s.insert(es[i], Source(i as u32));
        if i != OUTSIDE {
            s.insert(es[i], Tag(i as u32));
        }
    }
    s.insert(es[1], DerivedVal(1000));
    s.insert(es[AT], Link(OUTSIDE as u32));
    (s, es)
}

/// How many rows of `Source` there are.
const ROWS: u32 = 8;

/// A way the store lends rows of `Source` for writing. Each lender writes every
/// row it is lent, after the read where the read is made.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    /// `for_each`: a guard a row.
    Each,
    /// `for_each_entity`: a guard a row, with its entity.
    Entity,
    /// `iter`: a cursor held across calls, each guard kept until the loop ends.
    Iter,
    /// `for_each_run`: a slice a run of rows.
    Run,
    /// `for_each_with`: a writer, and a reader that copies the other rows.
    With,
    /// `get_mut`: one row's guard.
    Guard,
}

/// A read made while rows are lent.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Read {
    /// The lender's row, in its column.
    Same,
    /// A row of the column on another page, which the lender has not reached.
    OtherPage,
    /// A row the lender has passed.
    Passed,
    /// A row of the page the lender has not reached.
    Ahead,
    /// A row of the page outside the rows a filtered lender matches.
    Outside,
    /// The lender's row, through the column that falls back to its column.
    DerivedRow,
    /// A query of the column that falls back to the lender's.
    DerivedQuery,
    /// A second query of the lender's term, reading.
    Second,
    /// A second query of the lender's term, writing.
    SecondMut,
    /// The column by pages.
    Pages,
    /// The column that falls back to it, by pages.
    DerivedPages,
    /// Whether the lender's row is present, in both columns.
    Presence,
    /// The link the lender's row keeps to another entity, a column of its own.
    Relation,
    /// Another row, copied by the lending form's reader.
    OthersOther,
    /// The lender's row, asked of the lending form's reader.
    OthersCurrent,
}

/// Makes one read and says what it found.
fn read(kind: Read, s: &Store, es: &[Entity], others: Option<&OtherRows<'_, Source>>) -> u32 {
    let row = |i: usize| s.get::<Source>(es[i]).map_or(u32::MAX, |r| r.0);
    match kind {
        Read::Same => row(AT),
        Read::OtherPage => row(OTHER_PAGE),
        Read::Passed => row(PASSED),
        Read::Ahead => row(AHEAD),
        Read::Outside => row(OUTSIDE),
        Read::DerivedRow => s.get::<DerivedVal>(es[AT]).map_or(u32::MAX, |r| r.0),
        Read::DerivedQuery => {
            let mut rows = 0;
            s.query::<&DerivedVal>().for_each(|v| {
                black_box(v.0);
                rows += 1;
            });
            rows
        }
        Read::Second => {
            let mut rows = 0;
            s.query::<&Source>().for_each(|v| {
                black_box(v.0);
                rows += 1;
            });
            rows
        }
        Read::SecondMut => {
            let mut rows = 0;
            s.query::<&mut Source>().for_each(|mut v| {
                v.0 += 1000;
                rows += 1;
            });
            rows
        }
        Read::Pages => s.pages::<Source>().get(AT as u32).map_or(u32::MAX, |v| v.0),
        Read::DerivedPages => {
            let pages = s.pages::<DerivedVal>();
            pages.get(AT as u32).map_or(u32::MAX, |v| v.0)
        }
        Read::Presence => (s.has::<Source>(es[AT]) && s.has::<DerivedVal>(es[AT])) as u32,
        Read::Relation => s.get::<Link>(es[AT]).map_or(u32::MAX, |r| r.0),
        Read::OthersOther => others.unwrap().get(es[PASSED]).map_or(u32::MAX, |v| v.0),
        Read::OthersCurrent => others.unwrap().get(es[AT]).map_or(u32::MAX, |v| v.0),
    }
}

/// Lends rows of `Source` by `form`, makes the read when the lender is at row
/// [`AT`], before it writes that row, and returns what the read found.
fn lend(form: Form, kind: Read, s: &Store, es: &[Entity]) -> u32 {
    let mut found = None;
    match form {
        Form::Each => {
            let mut calls = 0;
            s.query::<&mut Source>().with::<Tag>().for_each(|mut v| {
                // Rows 0, 1 and 2 come first: row 3 has no `Tag`.
                if calls == 3 {
                    found = Some(read(kind, s, es, None));
                }
                calls += 1;
                v.0 += 100;
            });
        }
        Form::Entity => {
            let mut q = s.query::<&mut Source>().with::<Tag>();
            q.for_each_entity(|e, mut v| {
                if e.index as usize == AT {
                    found = Some(read(kind, s, es, None));
                }
                v.0 += 100;
            });
        }
        Form::Iter => {
            let mut q = s.query::<&mut Source>().with::<Tag>();
            let mut kept = Vec::new();
            for (e, mut v) in q.iter() {
                if e.index as usize == AT {
                    found = Some(read(kind, s, es, None));
                }
                v.0 += 100;
                kept.push(v);
            }
        }
        Form::Run => {
            let mut q = s.query::<&mut Source>().with::<Tag>();
            q.for_each_run(|first, rows| {
                // The second run: rows 4 and 5, after the run of rows 0 to 2.
                if first as usize == AT {
                    found = Some(read(kind, s, es, None));
                }
                rows.iter_mut().for_each(|v| v.0 += 100);
            });
        }
        Form::With => s.for_each_with::<Source>(|e, mut writer, others| {
            if e.index as usize == AT {
                found = Some(read(kind, s, es, Some(&others)));
            }
            writer.0 += 100;
        }),
        Form::Guard => {
            let mut guard = s.get_mut::<Source>(es[AT]).unwrap();
            found = Some(read(kind, s, es, None));
            guard.0 += 100;
        }
    }
    found.expect("the lender reached its row")
}

/// What an allowed read finds: a row the lender wrote before the read holds 100
/// more than its index.
fn value(form: Form, kind: Read) -> u32 {
    let written = |i: usize| match form {
        Form::Guard => false,
        Form::With => i < AT,
        _ => i < AT && i != OUTSIDE,
    };
    let source = |i: usize| i as u32 + if written(i) { 100 } else { 0 };
    match kind {
        Read::Same | Read::DerivedRow | Read::Pages | Read::DerivedPages => source(AT),
        Read::OtherPage => source(OTHER_PAGE),
        Read::Passed | Read::OthersOther => source(PASSED),
        Read::Ahead => source(AHEAD),
        Read::Outside => source(OUTSIDE),
        Read::DerivedQuery | Read::Second | Read::SecondMut => ROWS,
        Read::Presence => 1,
        Read::Relation => OUTSIDE as u32,
        Read::OthersCurrent => unreachable!("the lender's row is never copied"),
    }
}

/// A refusal, by its name: the row of the store's refusal table (its code) or
/// the sentence of a hold met directly.
#[derive(Clone, Copy, Debug)]
enum Name {
    /// A row's read meets a query that writes it.
    RowByQuery,
    /// A row's read meets a borrow that writes it.
    RowByBorrow,
    /// A query meets a query that writes its column.
    QueryByQuery,
    /// A query meets a borrow that writes a row of its column.
    QueryByBorrow,
    /// A read by pages meets a query that writes the column.
    PagesByQuery,
    /// A read by pages meets a borrow that writes a row of the column.
    PagesByBorrow,
    /// `read_through`: a row read through the fallback while the source is written.
    E0487,
    /// `queries_through`: a query meets a hold taken through the fallback.
    E0489,
    /// `read_whole`: a column read whole through the fallback while the source is written.
    E0527,
    /// `current_row`: the lending form's reader asked for its writer's row.
    E0461,
    /// A query that writes meets a query that reads its column.
    WriteByQuery,
    /// A query that writes meets a borrow that reads a row of its column.
    WriteByBorrow,
}

impl Name {
    /// The pieces of the refusal's sentence that only this refusal has.
    fn says(self) -> &'static [&'static str] {
        match self {
            Name::RowByQuery => &[
                "`Source` of entity ",
                " is written by the query at ",
                "so it cannot be read at ",
            ],
            Name::RowByBorrow => &[
                "`Source` of entity 4v0 is written by the borrow at ",
                "so it cannot be read at ",
            ],
            Name::QueryByQuery => &[
                "`Source` is written by the query at ",
                "can match the same entities",
            ],
            Name::QueryByBorrow => &[
                "`Source` is written by the borrow at ",
                "can match the same entities",
            ],
            Name::PagesByQuery => &[
                "`Source` is written by the query at ",
                "so it cannot be read by pages at ",
            ],
            Name::PagesByBorrow => &[
                "`Source` is written by the borrow at ",
                "so it cannot be read by pages at ",
            ],
            Name::E0487 => &[
                "`DerivedVal` of entity 4v0 cannot be read while `Source` is written",
                "read `DerivedVal` before that write begins",
            ],
            Name::E0489 => &[
                "a query is refused where it meets another hold of `Source`",
                "a read of `DerivedVal` holds `Source` too",
                "end the first before the second begins",
            ],
            Name::E0527 => &[
                "`DerivedVal` cannot be read whole while `Source` is written",
                "end the write of `Source` first",
            ],
            Name::E0461 => &["the reader cannot copy the current row"],
            Name::WriteByQuery => &[
                "`Source` is read by the query at ",
                "can match the same entities",
            ],
            Name::WriteByBorrow => &[
                "`Source` is read by the borrow at ",
                "can match the same entities",
            ],
        }
    }
}

/// The outcome the store's law gives a cell.
#[derive(Clone, Copy, Debug)]
enum Law {
    /// Allowed, and why the read cannot alias a row then lent.
    Free(&'static str),
    /// Refused, by name, before the read reaches a row.
    Refused(Name),
}

/// Why an allowed read cannot alias.
const NOT_LENT: &str = "the lender matches no such row, so it yields no guard for it";
const ONE_ROW: &str = "another row: a guard reaches its own row alone";
const NO_ROW: &str = "presence is read from a page's words, and no row is reached";
const ANOTHER: &str = "a column of its own: no page of it is lent";
const COPIED: &str = "another row than the writer's, copied out, with no reference kept";
/// With a hold check off: the store forms no reference to a guarded row until
/// its caller dereferences the guard, which the fault's contract forbids while
/// another reference to the row lives.
#[cfg(debug_assertions)]
const UNCHECKED: &str = "the check is off, and a guard reaches its row only when dereferenced";

use Law::{Free, Refused};
use Name::*;

fn text(panic: Box<dyn std::any::Any + Send>) -> String {
    let text = panic.downcast_ref::<String>().cloned();
    text.or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// Holds an outcome to its law: an allowed read found the value its row holds,
/// and a refusal is the one named.
fn hold(law: Law, found: std::thread::Result<u32>, value: u32) {
    match (law, found.map_err(text)) {
        (Free(_), Ok(found)) => assert_eq!(found, value, "the read found another value"),
        (Free(why), Err(said)) => panic!("allowed ({why}), and refused: {said}"),
        (Refused(name), Ok(found)) => panic!("refused by {name:?}, and it ran and found {found}"),
        (Refused(name), Err(said)) => {
            for piece in name.says() {
                assert!(said.contains(piece), "{name:?} says {piece:?}: {said}");
            }
        }
    }
}

/// Turns both hold checks off.
#[cfg(debug_assertions)]
fn uncheck(s: &Store) {
    // SAFETY: as the faults ask, no guard the store would have refused is
    // dereferenced while another reference to its row lives: each read is made
    // and dropped before the lender writes its row, and each lender writes
    // through its guard after the read. A slice is the store's own reference,
    // and the faults do not turn off the check of the hold it is lent under.
    unsafe {
        s.work().inject_unsound(Fault::NoHoldCheck);
        s.work().inject_unsound(Fault::NoQueryHoldCheck);
    }
}

fn cell(form: Form, kind: Read, unchecked: bool, law: Law) {
    let (s, es) = world();
    #[cfg(debug_assertions)]
    if unchecked {
        uncheck(&s);
    }
    assert!(cfg!(debug_assertions) || !unchecked);
    let found = catch_unwind(AssertUnwindSafe(|| lend(form, kind, &s, &es)));
    let value = match law {
        Free(_) => value(form, kind),
        Refused(_) => 0,
    };
    hold(law, found, value);
}

/// One lending form's row of the table: each read, with its law under the hold
/// checks and its law with both off.
macro_rules! form {
    ($module:ident, $form:ident: $($read:ident $name:ident: $checked:expr, $unchecked:expr;)+) => {
        mod $module {
            use super::*;
            $(
                mod $name {
                    use super::*;
                    #[test]
                    fn checked() {
                        cell(Form::$form, Read::$read, false, $checked);
                    }
                    #[cfg(debug_assertions)]
                    #[test]
                    fn unchecked() {
                        cell(Form::$form, Read::$read, true, $unchecked);
                    }
                }
            )+
        }
    };
}

form! { each, Each:
    Same same: Refused(RowByQuery), Free(UNCHECKED);
    OtherPage other_page: Refused(RowByQuery), Free(UNCHECKED);
    Passed passed: Refused(RowByQuery), Free(UNCHECKED);
    Ahead ahead: Refused(RowByQuery), Free(UNCHECKED);
    Outside outside: Free(NOT_LENT), Free(NOT_LENT);
    DerivedRow derived_row: Refused(E0487), Free(UNCHECKED);
    DerivedQuery derived_query: Refused(E0489), Free(UNCHECKED);
    Second second_read: Refused(QueryByQuery), Free(UNCHECKED);
    SecondMut second_write: Refused(QueryByQuery), Free(UNCHECKED);
    Pages pages: Refused(PagesByQuery), Free(UNCHECKED);
    DerivedPages derived_pages: Refused(E0527), Free(UNCHECKED);
    Presence presence: Free(NO_ROW), Free(NO_ROW);
    Relation relation: Free(ANOTHER), Free(ANOTHER);
}

form! { entity, Entity:
    Same same: Refused(RowByQuery), Free(UNCHECKED);
    OtherPage other_page: Refused(RowByQuery), Free(UNCHECKED);
    Passed passed: Refused(RowByQuery), Free(UNCHECKED);
    Ahead ahead: Refused(RowByQuery), Free(UNCHECKED);
    Outside outside: Free(NOT_LENT), Free(NOT_LENT);
    DerivedRow derived_row: Refused(E0487), Free(UNCHECKED);
    DerivedQuery derived_query: Refused(E0489), Free(UNCHECKED);
    Second second_read: Refused(QueryByQuery), Free(UNCHECKED);
    SecondMut second_write: Refused(QueryByQuery), Free(UNCHECKED);
    Pages pages: Refused(PagesByQuery), Free(UNCHECKED);
    DerivedPages derived_pages: Refused(E0527), Free(UNCHECKED);
    Presence presence: Free(NO_ROW), Free(NO_ROW);
    Relation relation: Free(ANOTHER), Free(ANOTHER);
}

form! { iter, Iter:
    Same same: Refused(RowByQuery), Free(UNCHECKED);
    OtherPage other_page: Refused(RowByQuery), Free(UNCHECKED);
    Passed passed: Refused(RowByQuery), Free(UNCHECKED);
    Ahead ahead: Refused(RowByQuery), Free(UNCHECKED);
    Outside outside: Free(NOT_LENT), Free(NOT_LENT);
    DerivedRow derived_row: Refused(E0487), Free(UNCHECKED);
    DerivedQuery derived_query: Refused(E0489), Free(UNCHECKED);
    Second second_read: Refused(QueryByQuery), Free(UNCHECKED);
    SecondMut second_write: Refused(QueryByQuery), Free(UNCHECKED);
    Pages pages: Refused(PagesByQuery), Free(UNCHECKED);
    DerivedPages derived_pages: Refused(E0527), Free(UNCHECKED);
    Presence presence: Free(NO_ROW), Free(NO_ROW);
    Relation relation: Free(ANOTHER), Free(ANOTHER);
}

// A run's slice is the store's own reference, live for the whole call, so its
// column is held whole: a row outside the lender's rows is refused too. No
// caller can keep a second reference apart from a slice, so no fault turns the
// check of its hold off: each read is refused as it is with the checks on.
form! { run, Run:
    Same same: Refused(RowByQuery), Refused(RowByQuery);
    OtherPage other_page: Refused(RowByQuery), Refused(RowByQuery);
    Passed passed: Refused(RowByQuery), Refused(RowByQuery);
    Ahead ahead: Refused(RowByQuery), Refused(RowByQuery);
    Outside outside: Refused(RowByQuery), Refused(RowByQuery);
    DerivedRow derived_row: Refused(E0487), Refused(E0487);
    DerivedQuery derived_query: Refused(E0489), Refused(E0489);
    Second second_read: Refused(QueryByQuery), Refused(QueryByQuery);
    SecondMut second_write: Refused(QueryByQuery), Refused(QueryByQuery);
    Pages pages: Refused(PagesByQuery), Refused(PagesByQuery);
    DerivedPages derived_pages: Refused(E0527), Refused(E0527);
    Presence presence: Free(NO_ROW), Free(NO_ROW);
    Relation relation: Free(ANOTHER), Free(ANOTHER);
}

// The lending form takes no filter, so row 3 is one of its rows.
form! { with, With:
    Same same: Refused(RowByQuery), Free(UNCHECKED);
    OtherPage other_page: Refused(RowByQuery), Free(UNCHECKED);
    Passed passed: Refused(RowByQuery), Free(UNCHECKED);
    Ahead ahead: Refused(RowByQuery), Free(UNCHECKED);
    Outside outside: Refused(RowByQuery), Free(UNCHECKED);
    DerivedRow derived_row: Refused(E0487), Free(UNCHECKED);
    DerivedQuery derived_query: Refused(E0489), Free(UNCHECKED);
    Second second_read: Refused(QueryByQuery), Free(UNCHECKED);
    SecondMut second_write: Refused(QueryByQuery), Free(UNCHECKED);
    Pages pages: Refused(PagesByQuery), Free(UNCHECKED);
    DerivedPages derived_pages: Refused(E0527), Free(UNCHECKED);
    Presence presence: Free(NO_ROW), Free(NO_ROW);
    Relation relation: Free(ANOTHER), Free(ANOTHER);
    OthersOther others_other: Free(COPIED), Free(COPIED);
    OthersCurrent others_current: Refused(E0461), Refused(E0461);
}

form! { guard, Guard:
    Same same: Refused(RowByBorrow), Free(UNCHECKED);
    OtherPage other_page: Free(ONE_ROW), Free(ONE_ROW);
    Passed passed: Free(ONE_ROW), Free(ONE_ROW);
    Ahead ahead: Free(ONE_ROW), Free(ONE_ROW);
    Outside outside: Free(ONE_ROW), Free(ONE_ROW);
    DerivedRow derived_row: Refused(E0487), Free(UNCHECKED);
    DerivedQuery derived_query: Refused(E0489), Free(UNCHECKED);
    Second second_read: Refused(QueryByBorrow), Free(UNCHECKED);
    SecondMut second_write: Refused(QueryByBorrow), Free(UNCHECKED);
    Pages pages: Refused(PagesByBorrow), Free(UNCHECKED);
    DerivedPages derived_pages: Refused(E0527), Free(UNCHECKED);
    Presence presence: Free(NO_ROW), Free(NO_ROW);
    Relation relation: Free(ANOTHER), Free(ANOTHER);
}

/// A read that is live when a run begins to lend its column: the other order.
#[derive(Clone, Copy, Debug)]
enum Held {
    /// A row a query of the column yielded.
    Item,
    /// A row a query of the column that falls back to it yielded.
    DerivedItem,
    /// A row's guard, not dereferenced.
    Guard,
    /// The column's pages, no row of them read.
    Pages,
}

/// Begins a run that writes `Source` while `held` is live, and returns how
/// many rows the run was lent.
fn begin(held: Held, s: &Store, es: &[Entity]) -> u32 {
    let run = || {
        let mut lent = 0;
        s.query::<&mut Source>().for_each_run(|_, rows| {
            rows.iter_mut().for_each(|v| v.0 += 100);
            lent += rows.len() as u32;
        });
        lent
    };
    let mut lent = None;
    match held {
        Held::Item => s.query::<&Source>().for_each(|v| {
            lent.get_or_insert_with(run);
            black_box(v);
        }),
        Held::DerivedItem => s.query::<&DerivedVal>().for_each(|v| {
            lent.get_or_insert_with(run);
            black_box(v);
        }),
        Held::Guard => {
            let guard = s.get::<Source>(es[AT]).unwrap();
            lent = Some(run());
            drop(guard);
        }
        Held::Pages => {
            let pages = s.pages::<Source>();
            lent = Some(run());
            drop(pages);
        }
    }
    lent.expect("the read reached a row")
}

fn reverse(held: Held, unchecked: bool, law: Law) {
    let (s, es) = world();
    #[cfg(debug_assertions)]
    if unchecked {
        uncheck(&s);
    }
    assert!(cfg!(debug_assertions) || !unchecked);
    let found = catch_unwind(AssertUnwindSafe(|| begin(held, &s, &es)));
    hold(law, found, ROWS);
}

macro_rules! held {
    ($($held:ident $name:ident: $checked:expr, $unchecked:expr;)+) => {
        mod begun {
            use super::*;
            $(
                mod $name {
                    use super::*;
                    #[test]
                    fn checked() {
                        reverse(Held::$held, false, $checked);
                    }
                    #[cfg(debug_assertions)]
                    #[test]
                    fn unchecked() {
                        reverse(Held::$held, true, $unchecked);
                    }
                }
            )+
        }
    };
}

// A run that would lend a slice over rows a read holds is refused with the
// checks off as with them on, before it lends a row.
held! {
    Item item: Refused(WriteByQuery), Refused(WriteByQuery);
    DerivedItem derived_item: Refused(E0489), Refused(E0489);
    Guard guard: Refused(WriteByBorrow), Refused(WriteByBorrow);
    Pages pages: Refused(WriteByQuery), Refused(WriteByQuery);
}

/// Seeded: a run that holds its column for its rows alone is not known to lend,
/// so with the checks off a read of a row it has passed runs, and the cell
/// refuses that store. The row read is in no slice then lent.
#[cfg(debug_assertions)]
#[test]
fn seeded_a_run_whose_hold_is_not_on_its_whole_column_is_refused_by_its_cell() {
    let (s, es) = world();
    uncheck(&s);
    // SAFETY: the one row reached under the fault, row 0, is in no slice that
    // lives: its run's call has returned.
    unsafe { s.work().inject_unsound(Fault::DenseShapeHold) };
    let found = catch_unwind(AssertUnwindSafe(|| lend(Form::Run, Read::Passed, &s, &es)));
    let judged = catch_unwind(AssertUnwindSafe(|| hold(Refused(RowByQuery), found, 0)));
    let why = text(judged.expect_err("the cell passed a run that lends unchecked"));
    assert!(why.contains("it ran and found 100"), "{why}");
}
