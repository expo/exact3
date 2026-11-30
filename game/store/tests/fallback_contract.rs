//! Binding, capture and page-borrow contracts for fallback columns (LLP 1183.005 P2).
//! The sharing and lifetime cases run under Miri.

use exact_game_data::{fnv1a, Data, DecodeError, Reader, Shape, Writer};
use exact_game_store::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

const LIST: ListId = ListId(9);

macro_rules! component {
    ($ty:ident, $index:expr, $class:ident) => {
        impl Component for $ty {
            const ID: u64 = fnv1a(stringify!($ty).as_bytes());
            const LIST: ListId = LIST;
            const INDEX: u32 = $index;
            const CLASS: Class = Class::$class;
            const LISTED: Listed = Listed::by_the_list_macro();
        }
        impl Stored for $ty {}
    };
}

macro_rules! number {
    ($ty:ident) => {
        impl Data for $ty {
            fn encode(&self, w: &mut Writer) {
                w.u32(self.0);
            }
            fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
                r.u32().map($ty)
            }
            fn shape() -> Shape {
                Shape::U32
            }
        }
    };
}

#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Src(u32);
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dst(u32);
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dst2(u32);
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Src2(u32);
/// Eight bytes at an alignment of one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bytes([u8; 8]);
/// Eight bytes at an alignment of eight.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Wide(u64);
/// A row that owns an allocation, and its derived view.
#[repr(transparent)]
#[derive(Clone, Debug, PartialEq)]
struct Text(Box<u32>);
#[repr(transparent)]
#[derive(Clone, Debug, PartialEq)]
struct TextView(Box<u32>);

number!(Src);
number!(Src2);

impl Data for Bytes {
    fn encode(&self, w: &mut Writer) {
        self.0.iter().for_each(|b| w.u8(*b));
    }
    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        let mut out = [0; 8];
        for b in &mut out {
            *b = r.u8()?;
        }
        Ok(Bytes(out))
    }
    fn shape() -> Shape {
        Shape::U64
    }
}

impl Data for Text {
    fn encode(&self, w: &mut Writer) {
        w.u32(*self.0);
    }
    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        r.u32().map(|n| Text(Box::new(n)))
    }
    fn shape() -> Shape {
        Shape::U32
    }
}

component!(Src, 0, Saved);
component!(Dst, 1, Derived);
component!(Dst2, 2, Derived);
component!(Src2, 3, Saved);
component!(Bytes, 4, Saved);
component!(Wide, 5, Derived);
component!(Text, 6, Saved);
component!(TextView, 7, Derived);

const ROWS: usize = 64;

/// A store of every column here, bound to nothing.
fn unbound() -> Store {
    let kinds = vec![
        Kind::saved::<Src>(Src::ID, "Src", ROWS),
        Kind::derived::<Dst>(Dst::ID, "Dst", ROWS),
        Kind::derived::<Dst2>(Dst2::ID, "Dst2", ROWS),
        Kind::saved::<Src2>(Src2::ID, "Src2", ROWS),
        Kind::saved::<Bytes>(Bytes::ID, "Bytes", ROWS),
        Kind::derived::<Wide>(Wide::ID, "Wide", ROWS),
        Kind::saved_owned::<Text>(Text::ID, "Text", ROWS),
        Kind::derived_owned::<TextView>(TextView::ID, "TextView", ROWS),
    ];
    Store::new(ROWS, vec![(LIST, kinds)])
}

/// `Dst` falling back to `Src`, and `TextView` to `Text`.
fn bound() -> Store {
    let mut s = unbound();
    // SAFETY: each pair is `#[repr(transparent)]` over one type.
    unsafe {
        s.set_fallback::<Src, Dst>();
        s.set_fallback::<Text, TextView>();
    }
    s
}

fn said(panic: Box<dyn std::any::Any + Send>) -> String {
    let text = panic.downcast_ref::<String>().cloned();
    text.or(panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// What a binding made after `first` refuses, or `None`. Each call that
/// refuses only reads its two types, so nothing else here is unsound to run.
fn refused(first: impl FnOnce(&mut Store), then: impl FnOnce(&mut Store)) -> Option<String> {
    let mut s = unbound();
    first(&mut s);
    catch_unwind(AssertUnwindSafe(|| then(&mut s)))
        .err()
        .map(said)
}

/// Evidence: each check the binding states, each refusing by name.
#[test]
fn the_binding_refuses_what_it_says_it_checks() {
    // SAFETY (every call here): the binding refuses before it binds, or each pair
    // is `#[repr(transparent)]` over one type.
    let none = |_: &mut Store| {};
    let itself = refused(none, |s| unsafe { s.set_fallback::<Dst, Dst>() });
    let layout = refused(none, |s| unsafe { s.set_fallback::<Bytes, Wide>() });
    let saved = refused(none, |s| unsafe { s.set_fallback::<Src, Src2>() });
    let from_bound = refused(
        |s| unsafe { s.set_fallback::<Src, Dst>() },
        |s| unsafe { s.set_fallback::<Dst, Dst2>() },
    );
    let onto_source = refused(
        |s| unsafe { s.set_fallback::<Dst2, Dst>() },
        |s| unsafe { s.set_fallback::<Src, Dst2>() },
    );
    let again = refused(
        |s| unsafe { s.set_fallback::<Src, Dst>() },
        |s| unsafe { s.set_fallback::<Src2, Dst>() },
    );
    let same = refused(
        |s| unsafe { s.set_fallback::<Src, Dst>() },
        |s| unsafe { s.set_fallback::<Src, Dst>() },
    );
    let found = [
        (itself, "cannot fall back to itself"),
        (layout, "differ in layout"),
        (saved, "is not a derived column"),
        (from_bound, "fallback chains are not allowed"),
        (onto_source, "fallback chains are not allowed"),
        (again, "already falls back to another column"),
    ];
    for (found, because) in found {
        assert!(
            found.as_deref().is_some_and(|m| m.contains(because)),
            "{because}: {found:?}"
        );
    }
    assert_eq!(same, None, "binding the same pair again is accepted");
}

#[test]
fn a_derived_or_owning_source_can_be_bound() {
    let mut s = unbound();
    // SAFETY: `Dst2` and `Dst` are `#[repr(transparent)]` over `u32`.
    unsafe { s.set_fallback::<Dst2, Dst>() };
    let c = s.spawn(Dst2(3));
    assert_eq!(s.get::<Dst>(c).map(|r| r.0), Some(3));
    // A source that owns an allocation: its rows are read, never dropped, through
    // the target; each is dropped once, by its own column.
    let mut s = bound();
    let d = s.spawn(Text(Box::new(4)));
    let e = s.spawn((Text(Box::new(5)), TextView(Box::new(50))));
    assert_eq!(s.get::<TextView>(d).map(|r| *r.0), Some(4));
    assert_eq!(s.get::<TextView>(e).map(|r| *r.0), Some(50));
    assert_eq!(s.remove::<TextView>(e).map(|v| *v.0), Some(50));
    assert_eq!(s.get::<TextView>(e).map(|r| *r.0), Some(5));
    s.despawn(d);
    assert!(!s.has::<TextView>(d));
}

fn bind_numbers(s: &mut Store) {
    // SAFETY: both columns are transparent wrappers over u32.
    unsafe { s.set_fallback::<Src, Dst>() }
}

#[test]
fn a_new_binding_requires_empty_uncaptured_columns() {
    for target in [false, true] {
        let mut s = unbound();
        let name = if target {
            s.spawn(Dst(2));
            "Dst"
        } else {
            s.spawn(Src(1));
            "Src"
        };
        let reason = catch_unwind(AssertUnwindSafe(|| bind_numbers(&mut s))).unwrap_err();
        let reason = said(reason);
        assert!(reason.contains(name) && reason.contains("rows"), "{reason}");
        assert_eq!(s.fallback(s.slot::<Dst>()), None);
    }

    let mut s = unbound();
    let capture = s.capture();
    let reason = catch_unwind(AssertUnwindSafe(|| bind_numbers(&mut s))).unwrap_err();
    let reason = said(reason);
    assert!(
        reason.contains("capture") && reason.contains("Src"),
        "{reason}"
    );
    s.restore(&capture);
    assert_eq!(Store::open(&capture).fallback(s.slot::<Dst>()), None);
}

#[test]
fn opening_a_capture_accepts_its_existing_binding_with_rows() {
    let mut s = bound();
    let e = s.spawn(Src(7));
    let capture = s.capture();
    let mut opened = Store::open(&capture);
    bind_numbers(&mut opened);
    assert_eq!(opened.get::<Dst>(e).unwrap().0, 7);
}

#[test]
fn raw_page_rows_require_one_backing_slice() {
    let mut s = bound();
    s.spawn((Src(1), Dst(100)));
    s.spawn(Src(2));
    let pages = s.pages::<Dst>();
    let page = pages.page(0).unwrap();
    assert_eq!(page.word(0), 3);
    let reason = catch_unwind(AssertUnwindSafe(|| page.rows()))
        .err()
        .map(said);
    assert!(
        reason
            .as_deref()
            .is_some_and(|m| m.contains("mixed") && m.contains("for_each_run")),
        "{reason:?}"
    );
    let mut values = Vec::new();
    page.for_each_run(0..ROWS, |start, rows| {
        values.extend(rows.iter().enumerate().map(|(i, r)| (start + i, r.0)));
    });
    assert_eq!(values, [(0, 100), (1, 2)]);
    drop(pages);

    let mut s = bound();
    s.spawn(Src(8));
    let pages = s.pages::<Dst>();
    let pure = pages.page(0).unwrap();
    assert_eq!(pure.word(0), 1);
    assert_eq!(pure.rows()[0].as_ptr(), pure.get(0).unwrap() as *const Dst);
}

/// The lifetime question: a capture's pages read through the fallback, the
/// source then written in the store it was taken from (a copy on write), the
/// capture read again. A store opened over the capture holds its pages: what it
/// lends stays the captured rows, alive and unchanged, until it lets go, whatever
/// the other store writes, drops or releases.
#[test]
fn a_capture_read_through_the_fallback_outlives_a_copy_on_write_of_its_source() {
    let mut s = bound();
    let n = if cfg!(miri) { 70 } else { 2 * ROWS as u32 + 7 };
    let all: Vec<Entity> = (0..n)
        .map(|i| {
            let e = s.spawn((Src(i), Text(Box::new(i))));
            if i % 5 == 3 && i >= ROWS as u32 {
                s.insert(e, Dst(1000 + i));
                s.insert(e, TextView(Box::new(1000 + i)));
            }
            e
        })
        .collect();
    let want = |i: u32| match i % 5 == 3 && i >= ROWS as u32 {
        true => 1000 + i,
        false => i,
    };
    let capture = s.capture();
    let opened = Store::open(&capture);
    // Read through the fallback, and keep what was lent: a pure fallback page's
    // slice, a mixed page's runs, and single rows of an owning source.
    let pages = opened.pages::<Dst>();
    let mut lent: Vec<(usize, &[Dst])> = Vec::new();
    for p in 0..pages.len() {
        let page = pages.page(p).unwrap();
        page.for_each_run(0..ROWS, |start, rows| lent.push((p * ROWS + start, rows)));
    }
    let views: Vec<_> = all
        .iter()
        .map(|e| opened.get::<TextView>(*e).unwrap())
        .collect();
    // The other store writes every source row (each page copied), writes the own
    // rows, takes some off, and lets the capture go.
    s.query::<&mut Src>()
        .for_each_run(|_, rows| rows.iter_mut().for_each(|r| r.0 += 10_000));
    s.query::<&mut Text>().for_each(|mut t| *t.0 += 10_000);
    s.query::<&mut Dst>().for_each(|mut d| d.0 += 20_000);
    for e in all.iter().step_by(7) {
        s.remove::<Text>(*e);
        s.remove::<Src>(*e);
    }
    drop(capture);
    // What the opened store lent is the captured rows still.
    let mut seen = 0;
    for (first, rows) in &lent {
        for (k, row) in rows.iter().enumerate() {
            assert_eq!(row.0, want((first + k) as u32));
            seen += 1;
        }
    }
    assert_eq!(seen, n as usize);
    for (i, view) in views.iter().enumerate() {
        assert_eq!(*view.0, want(i as u32));
    }
    drop(views);
    drop(lent);
    drop(pages);
    // The store it was taken from reads its own writes through the fallback.
    for (i, e) in all.iter().enumerate() {
        let i = i as u32;
        let gone = i.is_multiple_of(7);
        let own = i % 5 == 3 && i >= ROWS as u32;
        let dst = s.get::<Dst>(*e).map(|r| r.0);
        let want = match (own, gone) {
            (true, _) => Some(1000 + i + 20_000),
            (false, true) => None,
            (false, false) => Some(i + 10_000),
        };
        assert_eq!(dst, want, "entity {i}");
    }
    drop(opened);
    drop(s);
}
