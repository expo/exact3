/// A side table's rows by key, each with its string (the record's string range is empty).
#[cfg(not(test))]
pub type Rows<R> = BTreeMap<u64, (R, String)>;
#[cfg(test)]
pub use crate::apply_work::Rows;
/// A value, or a refusal that names its fix.
pub(crate) type Refused<T> = Result<T, String>;
/// Done, or a refusal that names its fix.
pub(crate) type Refusal = Refused<()>;
/// The `index`th of the space-separated spellings `all`, or empty.
#[inline(never)]
pub(crate) fn spelling(all: &'static str, index: u32) -> &'static str {
    let mut words = all.split(' ');
    words.nth(index as usize).unwrap_or_default()
}

/// The position of `name` among the space-separated spellings `all`, ASCII case-insensitively.
#[inline(never)]
pub(crate) fn spelled(all: &str, name: &str) -> Option<u32> {
    let position = all.split(' ').position(|s| s.eq_ignore_ascii_case(name))?;
    u32::try_from(position).ok()
}

/// A set of node ids.
type Ids = alloc::collections::BTreeSet<u32>;

/// A table keyed by node or visit, beside the node table. Generated for each from the table.
pub trait Side: Copy + PartialEq + core::fmt::Debug + Default {
    const TABLE: Table;
    /// Keyed by node: removing the node removes its row.
    const BY_NODE: bool;
    fn key(&self) -> u64;
    /// Validate the constraints declared on this record.
    fn validate(&self) -> Refusal;
    /// The record's string as an offset and count in the UTF-8 arena; `(0, 0)` for none.
    fn text(&self) -> (u32, u32);
    fn set_text(&mut self, at: (u32, u32));
    fn rows(r: &Revision) -> &Vec<Self>;
    fn rows_mut(r: &mut Revision) -> &mut Vec<Self>;
    fn of(s: &Sides) -> &Rows<Self>;
    fn of_mut(s: &mut Sides) -> &mut Rows<Self>;
}

/// An operation over every side table ([`each_side`]).
pub trait Visit {
    fn side<R: Side>(&mut self);
}

impl Node {
    /// A node's key: its id and its id's generation.
    pub fn key(&self) -> u64 {
        u64::from(self.node) | u64::from(self.generation) << 32
    }
}

/// A node as the producer and a consumer hold it: its record, with its child list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub node: Node,
    pub children: Vec<u32>,
}

/// The content of a whole snapshot: the nodes in preorder and every side table.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tables {
    pub roots: Vec<u32>,
    pub items: Vec<Item>,
    pub sides: Sides,
}

impl Tables {
    /// The tables a whole snapshot carries.
    pub fn of(whole: &Revision) -> Refused<Self> {
        if whole.header.whole == 0 {
            return Err("a change carries part of the tables; read a whole snapshot".into());
        }
        let (roots, items, sides) = sides::decode(whole)?;
        Ok(Self { roots, items, sides })
    }
}

fn len32(n: usize) -> Refused<u32> {
    u32::try_from(n).map_err(|_| "a revision table exceeds u32; split the screen".into())
}

#[cfg(any(all(feature = "kernel", not(exact_core_no_std)), test))]
fn entry_order(n: usize) -> Refused<u32> {
    let order = len32(n)?;
    if order >= Entry::BACK_GUARDED {
        return Err("a navigation stack order exceeds 31 bits; split the stack".into());
    }
    Ok(order)
}

#[cfg(test)]
#[test]
fn dimensions_entry_order_leaves_room_for_the_back_guard() {
    assert_eq!(entry_order((1 << 31) - 1), Ok((1 << 31) - 1));
    assert!(entry_order(1 << 31).is_err(), "the order consumes the guard bit");
}

/// A revision written as the walk or the producer goes, with no table kept beside it. It
/// takes the side tables `T` names.
struct Pack<const T: u64>(Revision);

/// What hello's records need: the node, text and font tables, which nearly every app uses.
#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
const CORE: u64 = (1u64 << Table::Text as u32) | (1u64 << Table::Font as u32);

impl<const T: u64> Sink for Pack<T> {
    const TABLES: u64 = T;
    fn roots(&mut self, roots: Vec<u32>) -> Refusal {
        self.0.header.roots = len32(roots.len())?;
        self.0.children = roots;
        Ok(())
    }
    fn item(&mut self, item: Item) -> Refusal {
        let (r, mut n) = (&mut self.0, item.node);
        n.children_offset = len32(r.children.len())?;
        n.children_count = len32(item.children.len())?;
        r.children.extend(&item.children);
        r.nodes.push(n);
        r.header.tables |= 1u64 << Table::Node as u32;
        Ok(())
    }
    fn row<R: Side>(&mut self, mut row: R, text: String) -> Refusal {
        let r = &mut self.0;
        row.set_text((len32(r.utf8.len())?, len32(text.len())?));
        r.utf8.extend_from_slice(text.as_bytes());
        R::rows_mut(r).push(row);
        r.header.tables |= 1u64 << R::TABLE as u32;
        Ok(())
    }
}

/// Pack records and arenas: `items` and `sides` are the rows carried, `removals` the keys.
fn encode(
    header: Header,
    roots: &[u32],
    items: &[&Item],
    sides: &Sides,
    removals: Vec<Removal>,
) -> Refused<Revision> {
    let mut pack = Pack::<{ !0 }>(Revision { header, ..Revision::default() });
    pack.roots(roots.to_vec())?;
    items.iter().try_for_each(|&i| pack.item(i.clone()))?;
    let mut feed = sides::Feed(&mut pack, sides, Ok(()));
    each_side(&mut feed);
    feed.2?;
    pack.0.header.tables |= removals.iter().fold(0u64, |m, r| m | (1u64 << r.table));
    pack.0.removals = removals;
    Ok(pack.0)
}

impl Entry {
    /// Nonzero modal presentation group id for a modal root and its pushed descendants;
    /// `None` for non-modal entries. Distinct from `presented_stack`, which owns tab-stack selection.
    pub fn modal_group_id(&self) -> Option<u32> {
        (self.modal_group != 0).then_some(self.modal_group)
    }
}

impl Revision {
    /// Refuse, by name, the first kind or authored role in this revision that `host` does not
    /// present, so that a host never shows a node it would draw or expose wrongly.
    pub fn presentable(&self, host: Host) -> Refusal {
        let kinds = self
            .nodes
            .iter()
            .map(|n| (Kind::of(n.kind).map(|k| (k.presented(host), k.name())), n.node));
        let roles = self
            .roles
            .iter()
            .map(|r| (Role::of(r.role).map(|r| (r.presented(host), r.name())), r.node));
        match kinds.chain(roles).find(|(r, _)| !matches!(r, Some((true, _)))) {
            None => Ok(()),
            Some((r, node)) => Err(format!(
                "{} does not present {} (node {node}); see scene/tables/scene.json",
                host.name(),
                r.map_or("a value outside the scene's table", |r| r.1)
            )),
        }
    }

    /// A whole snapshot of the settled kernel that follows revision `base` (0 for the first),
    /// in generation 1, carrying the core tables only. A [`Producer`] sends changes.
    #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
    pub fn after(kernel: &exact_kernel::Kernel, session: u64, base: u64) -> Refused<Self> {
        if session == 0 {
            return Err("session identity is zero; supply a nonzero session identity".into());
        }
        let exhausted = "revision sequence exhausted; restart the session";
        let revision = base.checked_add(1).ok_or(exhausted)?;
        let (schema, generation, whole) = (SCHEMA, 1, 1);
        let header =
            Header { session, revision, base, schema, generation, whole, ..<_>::default() };
        let mut pack = Pack::<CORE>(Revision { header, ..Revision::default() });
        walk_into(kernel, &Facts::default(), &mut pack)?;
        Ok(pack.0)
    }
}
