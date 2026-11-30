//! The generator's worlds and programs: four columns, of which `WorldPose`
//! falls back to `Transform`, entities with every mix of them, and a program
//! of one access, or one access run inside another at each row it visits.

use super::table::{Filters, Kind as TermKind, Shape, Way};
use exact_game_data::{fnv1a, Data, DecodeError, Reader, Shape as DataShape, Writer};
use exact_game_store::*;

const LIST: ListId = ListId(1);

/// A column's value, written by adding.
pub trait Val: Stored {
    fn get(&self) -> u32;
    fn add(&mut self, delta: u32);
}

macro_rules! column {
    ($ty:ident, $index:expr, $class:ident) => {
        #[repr(transparent)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $ty(pub u32);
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
            fn shape() -> DataShape {
                DataShape::U32
            }
        }
        impl Val for $ty {
            fn get(&self) -> u32 {
                self.0
            }
            fn add(&mut self, delta: u32) {
                self.0 = self.0.wrapping_add(delta);
            }
        }
    };
}

column!(Transform, 0, Saved);
column!(WorldPose, 1, Derived);
column!(Node, 2, Saved);
column!(Unrelated, 3, Saved);

/// A column, by name.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Col {
    Transform,
    WorldPose,
    Node,
    Unrelated,
}

pub const COLS: [Col; 4] = [Col::Transform, Col::WorldPose, Col::Node, Col::Unrelated];

/// A world: its page size, and each entity's own columns (bit `i` for `COLS[i]`).
#[derive(Clone, Debug)]
pub struct World {
    pub rows: usize,
    pub own: Vec<u8>,
}

impl World {
    pub fn has_own(&self, e: u32, col: Col) -> bool {
        self.own[e as usize] >> col as u8 & 1 == 1
    }

    /// Whether the entity has the column, through the fallback too.
    #[allow(dead_code)]
    pub fn has(&self, e: u32, col: Col) -> bool {
        self.has_own(e, col) || col == Col::WorldPose && self.has_own(e, Col::Transform)
    }

    pub fn store(&self) -> (Store, Vec<Entity>) {
        let kinds = vec![
            Kind::saved::<Transform>(Transform::ID, "Transform", self.rows),
            Kind::derived::<WorldPose>(WorldPose::ID, "WorldPose", self.rows),
            Kind::saved::<Node>(Node::ID, "Node", self.rows),
            Kind::saved::<Unrelated>(Unrelated::ID, "Unrelated", self.rows),
        ];
        let mut s = Store::new(self.rows, vec![(LIST, kinds)]);
        // SAFETY: both columns are `#[repr(transparent)]` over `u32`.
        unsafe { s.set_fallback::<Transform, WorldPose>() };
        let mut es = Vec::new();
        for (i, _) in self.own.iter().enumerate() {
            let i = i as u32;
            let e = s.spawn(());
            let has = |c| self.has_own(i, c);
            if has(Col::Transform) {
                s.insert(e, Transform(10_000 + i));
            }
            if has(Col::WorldPose) {
                s.insert(e, WorldPose(20_000 + i));
            }
            if has(Col::Node) {
                s.insert(e, Node(30_000 + i));
            }
            if has(Col::Unrelated) {
                s.insert(e, Unrelated(40_000 + i));
            }
            es.push(e);
        }
        (s, es)
    }
}

/// Each entity's own value of each column, after a program.
pub type State = Vec<[Option<u32>; 4]>;

pub fn state(s: &Store, es: &[Entity]) -> State {
    es.iter()
        .map(|&e| {
            [
                s.own_has::<Transform>(e)
                    .then(|| s.get::<Transform>(e).unwrap().0),
                s.own_has::<WorldPose>(e)
                    .then(|| s.get::<WorldPose>(e).unwrap().0),
                s.own_has::<Node>(e).then(|| s.get::<Node>(e).unwrap().0),
                s.own_has::<Unrelated>(e)
                    .then(|| s.get::<Unrelated>(e).unwrap().0),
            ]
        })
        .collect()
}

/// The entity a single-row access is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The row the access it runs inside is at.
    Current,
    /// An entity by its index.
    Fixed(u32),
}

/// One access to the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    Query {
        shape: usize,
        filters: Filters,
        way: Way,
    },
    /// `get`, its borrow kept while what runs inside it runs.
    Get { col: Col, at: Target },
    /// `require`, where the entity has the column.
    Require { col: Col, at: Target },
    /// `require_mut`, where the entity has its own row, written by its delta.
    RequireMut { col: Col, at: Target },
    /// `pages`, kept while what runs inside it runs.
    Pages { col: Col },
    /// A development watch's read of a row.
    Watch { col: Col, at: Target },
}

/// One step of a program: an access with its delta, and what runs at each
/// row it visits; `deferred`, the inner access runs after the access ends,
/// once for each row it visited, in order.
#[derive(Clone, Debug)]
pub struct Step {
    pub access: Access,
    pub delta: u32,
    pub inner: Option<(Access, u32)>,
    pub deferred: bool,
}

pub type Program = Vec<Step>;

/// The delta of the outer access, and of the one inside it.
pub const OUTER: u32 = 1;
pub const INNER: u32 = 100;

/// The access as an unchecked run makes it: a query is replayed by `iter`,
/// whose items are read and dropped before the access inside it runs. A row
/// that `for_each` or `for_each_entity` yields is its closure's argument, a
/// reference no caller can end before the call returns, and a slice is the
/// store's own reference for the whole of its call, which no fault lets a
/// second access reach: neither has an unchecked run that keeps the faults'
/// contract.
fn by_rows(a: &Access) -> Access {
    match a {
        Access::Query { shape, filters, .. } => Access::Query {
            shape: *shape,
            filters: filters.clone(),
            way: Way::Iter,
        },
        a => a.clone(),
    }
}

/// The first row of each run a dense traversal makes of the world, alone and
/// under every check: where a replay by rows runs what the traversal runs
/// inside it.
fn firsts(world: &World, shapes: &[Shape], dense: &Access) -> Vec<u32> {
    let (s, es) = world.store();
    let mut firsts = Vec::new();
    access(&s, &es, shapes, dense, 0, None, &mut |at| firsts.extend(at));
    firsts
}

/// Runs a program on the world's store and returns the state after it.
pub fn run(world: &World, shapes: &[Shape], program: &Program, suppressed: bool) -> State {
    let (s, es) = world.store();
    if suppressed {
        // SAFETY: the generator's programs dereference no guard while another
        // reference to its row lives: every query is replayed by `iter`
        // (`by_rows`), each item is read and dropped before the access inside
        // it runs, and a tuple's terms are read before one is written.
        unsafe {
            s.work().inject_unsound(Fault::NoHoldCheck);
            s.work().inject_unsound(Fault::NoQueryHoldCheck);
        }
    }
    for step in program {
        let way = |a: &Access| match a {
            Access::Query { way, .. } => Some(*way),
            _ => None,
        };
        // A replay by `iter` names each row's entity: `for_each` names none,
        // and a dense traversal the first of each run.
        let unnamed = suppressed && way(&step.access) == Some(Way::Each);
        let replayed = suppressed && way(&step.access) == Some(Way::Run);
        let runs = (replayed && step.inner.is_some()).then(|| firsts(world, shapes, &step.access));
        let (outer, inner) = match suppressed {
            true => (
                by_rows(&step.access),
                step.inner.as_ref().map(|(a, delta)| (by_rows(a), *delta)),
            ),
            false => (step.access.clone(), step.inner.clone()),
        };
        let mut visits = Vec::new();
        let mut inside = |at: Option<u32>| {
            let at = at.filter(|_| !unnamed);
            let begins = |runs: &Vec<u32>| at.is_some_and(|at| runs.contains(&at));
            if !runs.as_ref().is_none_or(begins) {
                return;
            }
            match (&inner, step.deferred) {
                (Some((inner, delta)), false) => {
                    access(&s, &es, shapes, inner, *delta, at, &mut |_| {})
                }
                (Some(_), true) => visits.push(at),
                (None, _) => {}
            }
        };
        access(&s, &es, shapes, &outer, step.delta, None, &mut inside);
        if let Some((inner, delta)) = &inner {
            for at in visits {
                access(&s, &es, shapes, inner, *delta, at, &mut |_| {});
            }
        }
    }
    state(&s, &es)
}

macro_rules! by_col {
    ($col:expr, $f:ident!($($arg:tt)*)) => {
        match $col {
            Col::Transform => $f!(Transform, $($arg)*),
            Col::WorldPose => $f!(WorldPose, $($arg)*),
            Col::Node => $f!(Node, $($arg)*),
            Col::Unrelated => $f!(Unrelated, $($arg)*),
        }
    };
}

/// Runs one access, `current` the row of the access it runs inside, calling
/// `inside` at each row it visits (once for a borrow or pages).
fn access(
    s: &Store,
    es: &[Entity],
    shapes: &[Shape],
    a: &Access,
    delta: u32,
    current: Option<u32>,
    inside: &mut dyn FnMut(Option<u32>),
) {
    let entity = |at: &Target| match at {
        Target::Current => current.map(|i| es[i as usize]),
        Target::Fixed(i) => Some(es[*i as usize]),
    };
    macro_rules! get {
        ($C:ident, $e:expr) => {
            if let Some(r) = s.get::<$C>($e) {
                std::hint::black_box(r.get());
                inside(Some($e.index));
            }
        };
    }
    macro_rules! require {
        ($C:ident, $e:expr) => {
            if s.has::<$C>($e) {
                let r = s.require::<$C>($e);
                std::hint::black_box(r.get());
                inside(Some($e.index));
            }
        };
    }
    macro_rules! require_mut {
        ($C:ident, $e:expr) => {
            if s.own_has::<$C>($e) {
                let mut m = s.require_mut::<$C>($e);
                m.add(delta);
                inside(Some($e.index));
            }
        };
    }
    macro_rules! pages {
        ($C:ident,) => {{
            let p = s.pages::<$C>();
            std::hint::black_box(p.len());
            inside(None);
        }};
    }
    macro_rules! slot {
        ($C:ident,) => {
            s.slot::<$C>()
        };
    }
    match a {
        Access::Query {
            shape,
            filters,
            way,
        } => {
            let shape = &shapes[*shape];
            let runner = match way {
                Way::Run => shape
                    .runs
                    .expect("a dense traversal of a shape without options"),
                _ => shape.rows,
            };
            runner(s, filters, *way, delta, inside);
        }
        Access::Get { col, at } => {
            if let Some(e) = entity(at) {
                by_col!(col, get!(e))
            }
        }
        Access::Require { col, at } => {
            if let Some(e) = entity(at) {
                by_col!(col, require!(e))
            }
        }
        Access::RequireMut { col, at } => {
            if let Some(e) = entity(at) {
                by_col!(col, require_mut!(e))
            }
        }
        Access::Pages { col } => by_col!(col, pages!()),
        // A watch reads a row's saved bytes, which a derived column's own row
        // has none of.
        Access::Watch { col, at } => {
            let own_pose = |e: Entity| *col == Col::WorldPose && s.own_has::<WorldPose>(e);
            if let Some(e) = entity(at).filter(|&e| !own_pose(e)) {
                let slot = by_col!(col, slot!());
                watch(s, slot, e);
            }
        }
    }
}

#[cfg(debug_assertions)]
fn watch(s: &Store, slot: usize, e: Entity) {
    std::hint::black_box(s.column_encoded(slot, e.index, std::panic::Location::caller()));
}

#[cfg(not(debug_assertions))]
fn watch(_: &Store, _: usize, _: Entity) {
    unreachable!("a release build has no watch, and the generator draws none there")
}

/// Whether the access reads `WorldPose`, so holds `Transform` through the fallback.
pub fn reads_pose(shapes: &[Shape], a: &Access) -> bool {
    let pose = Col::WorldPose;
    match a {
        Access::Query { shape, filters, .. } => {
            let terms = &shapes[*shape].terms;
            terms.iter().any(|&(k, c)| c == pose && k != TermKind::Mut)
                || filters.iter().any(|&(c, _)| c == pose)
        }
        Access::Get { col, .. }
        | Access::Require { col, .. }
        | Access::Pages { col }
        | Access::Watch { col, .. } => *col == pose,
        Access::RequireMut { .. } => false,
    }
}
