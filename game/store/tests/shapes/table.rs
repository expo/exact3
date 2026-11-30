//! Every query shape the generator draws: one to four terms over distinct
//! columns, in every order, each term `&C`, `&mut C` or `Option<&C>`. Each is a
//! type the store compiles, with a runner for each way a query runs; a shape
//! costs a tenth of a second to compile, so the columns that do not fall back
//! take fewer kinds (`shapes`).

use super::world::{Col, Node, Transform, Unrelated, Val, WorldPose};
use exact_game_store::{Dense, Fetch, Mut, Query, Store};

/// A term's kind.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Ref,
    Mut,
    Opt,
}

/// How a query runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way {
    /// `for_each`: each row, no entity.
    Each,
    /// `for_each_entity`.
    Entity,
    /// `iter`.
    Iter,
    /// `for_each_run`: each run of rows, its first entity's index.
    Run,
}

/// A query's filters: each column, and whether it is excluded.
pub type Filters = Vec<(Col, bool)>;

/// What a runner calls at each row or run it visits, with the entity's index
/// where the way gives one.
pub type Visit<'a> = &'a mut dyn FnMut(Option<u32>);

/// Runs a query of the shape over `store` with its filters, adding `delta` to
/// each row it writes and calling the visit after each row or run.
pub type Runner = fn(&Store, &[(Col, bool)], Way, u32, Visit<'_>);

/// One shape: its terms in order, and its runners (`runs` where no term is
/// optional, as a dense traversal requires).
pub struct Shape {
    pub terms: Vec<(Kind, Col)>,
    pub rows: Runner,
    pub runs: Option<Runner>,
}

/// An item a row way yields: its rows are read, and what is left is its guards,
/// to write. The read takes the item, so every row a term yielded has gone
/// before a guard is written: a guard an unchecked run lets write such a row
/// then writes it with no other reference to it alive.
pub trait Touch: Sized {
    type Guards: Write;
    fn read(self) -> Self::Guards;
}

/// The guards of an item, written by `delta`.
pub trait Write {
    fn write(self, delta: u32);
}

impl Write for () {
    fn write(self, _: u32) {}
}

impl<C: Val> Write for Mut<'_, C> {
    fn write(mut self, delta: u32) {
        self.add(delta);
    }
}

impl<C: Val> Touch for &C {
    type Guards = ();
    fn read(self) {
        std::hint::black_box(self.get());
    }
}

impl<C: Val> Touch for Option<&C> {
    type Guards = ();
    fn read(self) {
        std::hint::black_box(self.map(Val::get));
    }
}

impl<'w, C: Val> Touch for Mut<'w, C> {
    type Guards = Mut<'w, C>;
    fn read(self) -> Self {
        self
    }
}

/// The slices a dense traversal lends.
pub trait TouchRun {
    fn touch(self, delta: u32);
}

impl<C: Val> TouchRun for &[C] {
    fn touch(self, _: u32) {
        std::hint::black_box(self.iter().map(Val::get).sum::<u32>());
    }
}

impl<C: Val> TouchRun for &mut [C] {
    fn touch(self, delta: u32) {
        self.iter_mut().for_each(|v| v.add(delta));
    }
}

macro_rules! tuples {
    ($tr:ident; $($T:ident $i:tt),+) => {
        impl<$($T: $tr),+> $tr for ($($T,)+) {
            fn touch(self, delta: u32) {
                $(self.$i.touch(delta);)+
            }
        }
    };
}

macro_rules! rows {
    ($($T:ident $i:tt),+) => {
        impl<$($T: Touch),+> Touch for ($($T,)+) {
            type Guards = ($($T::Guards,)+);
            fn read(self) -> Self::Guards {
                ($(self.$i.read(),)+)
            }
        }
        impl<$($T: Write),+> Write for ($($T,)+) {
            fn write(self, delta: u32) {
                $(self.$i.write(delta);)+
            }
        }
    };
}

rows!(A 0);
rows!(A 0, B 1);
rows!(A 0, B 1, C 2);
rows!(A 0, B 1, C 2, D 3);
tuples!(TouchRun; A 0);
tuples!(TouchRun; A 0, B 1);
tuples!(TouchRun; A 0, B 1, C 2);
tuples!(TouchRun; A 0, B 1, C 2, D 3);

/// The query with each filter added in order.
pub fn filtered<'w, Q: Fetch>(mut q: Query<'w, Q>, filters: &[(Col, bool)]) -> Query<'w, Q> {
    for &(col, out) in filters {
        q = match (col, out) {
            (Col::Transform, false) => q.with::<Transform>(),
            (Col::Transform, true) => q.without::<Transform>(),
            (Col::WorldPose, false) => q.with::<WorldPose>(),
            (Col::WorldPose, true) => q.without::<WorldPose>(),
            (Col::Node, false) => q.with::<Node>(),
            (Col::Node, true) => q.without::<Node>(),
            (Col::Unrelated, false) => q.with::<Unrelated>(),
            (Col::Unrelated, true) => q.without::<Unrelated>(),
        };
    }
    q
}

fn rows<Q: Fetch>(s: &Store, filters: &[(Col, bool)], way: Way, delta: u32, visit: Visit<'_>)
where
    for<'q> Q::Item<'q>: Touch,
{
    let mut q = filtered(s.query::<Q>(), filters);
    match way {
        Way::Each => q.for_each(|item| {
            item.read().write(delta);
            visit(None)
        }),
        Way::Entity => q.for_each_entity(|e, item| {
            item.read().write(delta);
            visit(Some(e.index))
        }),
        Way::Iter => {
            for (e, item) in q.iter() {
                item.read().write(delta);
                visit(Some(e.index));
            }
        }
        Way::Run => unreachable!("a shape with an optional term has no dense traversal"),
    }
}

fn runs<Q: Dense>(s: &Store, filters: &[(Col, bool)], way: Way, delta: u32, visit: Visit<'_>)
where
    for<'q> Q::Item<'q>: Touch,
    for<'q> Q::Slices<'q>: TouchRun,
{
    if way != Way::Run {
        return rows::<Q>(s, filters, way, delta, visit);
    }
    filtered(s.query::<Q>(), filters).for_each_run(|first, slices| {
        slices.touch(delta);
        visit(Some(first))
    });
}

macro_rules! ty {
    (Ref $c:ident) => { &'static $c };
    (Mut $c:ident) => { &'static mut $c };
    (Opt $c:ident) => { Option<&'static $c> };
}

macro_rules! shapes {
    ($v:ident; $($order:tt)*) => {
        $(shapes!(@kinds $v; dense; []; $order);)*
    };
    (@kinds $v:ident; $d:ident; $done:tt; []) => {
        shapes!(@leaf $v; $d; $done)
    };
    (@kinds $v:ident; $d:ident; $done:tt; [$first:tt $($rest:tt)*]) => {
        shapes!(@split $v; $d; $done; $first; [$($rest)*])
    };
    (@split $v:ident; $d:ident; $done:tt; ($c:ident $($k:ident)+); $rest:tt) => {
        $(shapes!(@kind $v; $d; $done; $k $c; $rest);)+
    };
    (@kind $v:ident; $d:ident; [$($done:tt)*]; Opt $c:ident; $rest:tt) => {
        shapes!(@kinds $v; rows; [$($done)* (Opt $c)]; $rest)
    };
    (@kind $v:ident; $d:ident; [$($done:tt)*]; $k:ident $c:ident; $rest:tt) => {
        shapes!(@kinds $v; $d; [$($done)* ($k $c)]; $rest)
    };
    (@leaf $v:ident; dense; [$(($k:ident $c:ident))+]) => {
        $v.push(Shape {
            terms: vec![$((Kind::$k, Col::$c)),+],
            rows: runs::<($(ty!($k $c),)+)>,
            runs: Some(runs::<($(ty!($k $c),)+)>),
        })
    };
    (@leaf $v:ident; rows; [$(($k:ident $c:ident))+]) => {
        $v.push(Shape {
            terms: vec![$((Kind::$k, Col::$c)),+],
            rows: rows::<($(ty!($k $c),)+)>,
            runs: None,
        })
    };
}

/// Every shape, a query needing one term that is not optional among them.
#[allow(clippy::vec_init_then_push)]
pub fn shapes() -> Vec<Shape> {
    let mut v = Vec::new();
    // Every order of one to four distinct columns. `Transform` and `WorldPose`
    // take every kind of term; `Node` is read or written, and read alone in a
    // shape of four terms; the unrelated column is read.
    shapes! { v;
        [(Transform Ref Mut Opt)] [(WorldPose Ref Mut Opt)] [(Node Ref Mut)] [(Unrelated Ref)]
        [(Transform Ref Mut Opt) (WorldPose Ref Mut Opt)] [(Transform Ref Mut Opt) (Node Ref Mut)]
        [(Transform Ref Mut Opt) (Unrelated Ref)] [(WorldPose Ref Mut Opt) (Transform Ref Mut Opt)]
        [(WorldPose Ref Mut Opt) (Node Ref Mut)] [(WorldPose Ref Mut Opt) (Unrelated Ref)]
        [(Node Ref Mut) (Transform Ref Mut Opt)] [(Node Ref Mut) (WorldPose Ref Mut Opt)]
        [(Node Ref Mut) (Unrelated Ref)] [(Unrelated Ref) (Transform Ref Mut Opt)]
        [(Unrelated Ref) (WorldPose Ref Mut Opt)] [(Unrelated Ref) (Node Ref Mut)]
        [(Transform Ref Mut Opt) (WorldPose Ref Mut Opt) (Node Ref Mut)]
        [(Transform Ref Mut Opt) (WorldPose Ref Mut Opt) (Unrelated Ref)]
        [(Transform Ref Mut Opt) (Node Ref Mut) (WorldPose Ref Mut Opt)]
        [(Transform Ref Mut Opt) (Node Ref Mut) (Unrelated Ref)]
        [(Transform Ref Mut Opt) (Unrelated Ref) (WorldPose Ref Mut Opt)]
        [(Transform Ref Mut Opt) (Unrelated Ref) (Node Ref Mut)]
        [(WorldPose Ref Mut Opt) (Transform Ref Mut Opt) (Node Ref Mut)]
        [(WorldPose Ref Mut Opt) (Transform Ref Mut Opt) (Unrelated Ref)]
        [(WorldPose Ref Mut Opt) (Node Ref Mut) (Transform Ref Mut Opt)]
        [(WorldPose Ref Mut Opt) (Node Ref Mut) (Unrelated Ref)]
        [(WorldPose Ref Mut Opt) (Unrelated Ref) (Transform Ref Mut Opt)]
        [(WorldPose Ref Mut Opt) (Unrelated Ref) (Node Ref Mut)]
        [(Node Ref Mut) (Transform Ref Mut Opt) (WorldPose Ref Mut Opt)]
        [(Node Ref Mut) (Transform Ref Mut Opt) (Unrelated Ref)]
        [(Node Ref Mut) (WorldPose Ref Mut Opt) (Transform Ref Mut Opt)]
        [(Node Ref Mut) (WorldPose Ref Mut Opt) (Unrelated Ref)]
        [(Node Ref Mut) (Unrelated Ref) (Transform Ref Mut Opt)]
        [(Node Ref Mut) (Unrelated Ref) (WorldPose Ref Mut Opt)]
        [(Unrelated Ref) (Transform Ref Mut Opt) (WorldPose Ref Mut Opt)]
        [(Unrelated Ref) (Transform Ref Mut Opt) (Node Ref Mut)]
        [(Unrelated Ref) (WorldPose Ref Mut Opt) (Transform Ref Mut Opt)]
        [(Unrelated Ref) (WorldPose Ref Mut Opt) (Node Ref Mut)]
        [(Unrelated Ref) (Node Ref Mut) (Transform Ref Mut Opt)]
        [(Unrelated Ref) (Node Ref Mut) (WorldPose Ref Mut Opt)]
        [(Transform Ref Mut Opt) (WorldPose Ref Mut Opt) (Node Ref) (Unrelated Ref)]
        [(Transform Ref Mut Opt) (WorldPose Ref Mut Opt) (Unrelated Ref) (Node Ref)]
        [(Transform Ref Mut Opt) (Node Ref) (WorldPose Ref Mut Opt) (Unrelated Ref)]
        [(Transform Ref Mut Opt) (Node Ref) (Unrelated Ref) (WorldPose Ref Mut Opt)]
        [(Transform Ref Mut Opt) (Unrelated Ref) (WorldPose Ref Mut Opt) (Node Ref)]
        [(Transform Ref Mut Opt) (Unrelated Ref) (Node Ref) (WorldPose Ref Mut Opt)]
        [(WorldPose Ref Mut Opt) (Transform Ref Mut Opt) (Node Ref) (Unrelated Ref)]
        [(WorldPose Ref Mut Opt) (Transform Ref Mut Opt) (Unrelated Ref) (Node Ref)]
        [(WorldPose Ref Mut Opt) (Node Ref) (Transform Ref Mut Opt) (Unrelated Ref)]
        [(WorldPose Ref Mut Opt) (Node Ref) (Unrelated Ref) (Transform Ref Mut Opt)]
        [(WorldPose Ref Mut Opt) (Unrelated Ref) (Transform Ref Mut Opt) (Node Ref)]
        [(WorldPose Ref Mut Opt) (Unrelated Ref) (Node Ref) (Transform Ref Mut Opt)]
        [(Node Ref) (Transform Ref Mut Opt) (WorldPose Ref Mut Opt) (Unrelated Ref)]
        [(Node Ref) (Transform Ref Mut Opt) (Unrelated Ref) (WorldPose Ref Mut Opt)]
        [(Node Ref) (WorldPose Ref Mut Opt) (Transform Ref Mut Opt) (Unrelated Ref)]
        [(Node Ref) (WorldPose Ref Mut Opt) (Unrelated Ref) (Transform Ref Mut Opt)]
        [(Node Ref) (Unrelated Ref) (Transform Ref Mut Opt) (WorldPose Ref Mut Opt)]
        [(Node Ref) (Unrelated Ref) (WorldPose Ref Mut Opt) (Transform Ref Mut Opt)]
        [(Unrelated Ref) (Transform Ref Mut Opt) (WorldPose Ref Mut Opt) (Node Ref)]
        [(Unrelated Ref) (Transform Ref Mut Opt) (Node Ref) (WorldPose Ref Mut Opt)]
        [(Unrelated Ref) (WorldPose Ref Mut Opt) (Transform Ref Mut Opt) (Node Ref)]
        [(Unrelated Ref) (WorldPose Ref Mut Opt) (Node Ref) (Transform Ref Mut Opt)]
        [(Unrelated Ref) (Node Ref) (Transform Ref Mut Opt) (WorldPose Ref Mut Opt)]
        [(Unrelated Ref) (Node Ref) (WorldPose Ref Mut Opt) (Transform Ref Mut Opt)]
    }
    v.retain(|s| s.terms.iter().any(|t| t.0 != Kind::Opt));
    v
}
