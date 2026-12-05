//! Reference whole-walk producer for differential tests against the incremental receipt producer.
use exact_scene::dom::SceneDom;
use exact_scene::*;
use std::collections::{BTreeMap, BTreeSet};

type Ids = BTreeSet<u32>;
type Refused<T> = Result<T, String>;
type Refusal = Refused<()>;

#[derive(Debug)]
pub struct Producer {
    session: u64,
    generation: u32,
    revision: u64,
    acknowledged: Option<(u64, Tables)>,
    pub(crate) out: Option<(u64, Tables, Option<Revision>)>,
    pending: Option<Tables>,
}

impl Producer {
    pub fn new(session: u64, generation: u32) -> Refused<Self> {
        if session == 0 || generation == 0 {
            return Err("session or generation is zero; supply nonzero identities".into());
        }
        Ok(Self { session, generation, revision: 0, acknowledged: None, out: None, pending: None })
    }

    pub fn publish(&mut self, dom: &dyn SceneDom, facts: &Facts) -> Refused<Option<Revision>> {
        self.next(walk(dom, facts)?)
    }

    pub fn next(&mut self, tables: Tables) -> Refused<Option<Revision>> {
        self.offer(tables)?;
        Ok(self.take())
    }

    pub fn take(&mut self) -> Option<Revision> {
        self.out.as_mut().and_then(|o| o.2.take())
    }

    pub fn offer(&mut self, tables: Tables) -> Refusal {
        match &self.out {
            Some((_, _, None)) => self.pending = Some(tables),
            Some((_, t, _)) if *t == tables => {}
            _ if self.acknowledged.as_ref().is_some_and(|(_, t)| *t == tables) => self.out = None,
            _ => {
                let made = self.make(&tables)?;
                self.revision = made.header.revision;
                self.out = Some((self.revision, tables, Some(made)));
            }
        }
        Ok(())
    }

    pub fn acknowledge(&mut self, ack: &Acknowledgement) -> Refusal {
        if (ack.session, ack.generation) != (self.session, self.generation) {
            return Err("an acknowledgement from another session; restart that consumer".into());
        }
        let (n, at) = (ack.revision, self.acknowledged.as_ref().map_or(0, |a| a.0));
        let refuse = |why| Err(format!("revision {n} {why}; acknowledge the revision presented"));
        match &self.out {
            _ if n == at && at != 0 => return Ok(()),
            Some((r, _, None)) if *r == n => {}
            Some((r, ..)) if *r == n => return refuse("was published but not taken"),
            _ if n > at && n <= self.revision => return refuse("was replaced before it was taken"),
            _ => return refuse("was not published since the acknowledged one"),
        }
        self.acknowledged = self.out.take().map(|(r, t, _)| (r, t));
        self.pending.take().map_or(Ok(()), |t| self.offer(t))
    }

    pub fn refused(&mut self) {
        (self.acknowledged, self.out, self.pending) = (None, None, None);
    }

    fn make(&self, tables: &Tables) -> Refused<Revision> {
        let revision = (self.revision.checked_add(1))
            .ok_or("revision sequence exhausted; restart the session")?;
        let (session, generation, schema) = (self.session, self.generation, SCHEMA);
        let nothing = (0, Tables::default());
        let (&(base, ref last), whole) = match &self.acknowledged {
            Some(a) => (a, 0),
            None => (&nothing, 1),
        };
        let header =
            Header { session, revision, base, schema, generation, whole, ..<_>::default() };
        let (old, new) = (placed(last), placed(tables));
        let gone = |i: &&Item| {
            new.get(&i.node.node).is_none_or(|n| n.0.node.generation != i.node.generation)
        };
        let gone: Vec<&Item> = last.items.iter().filter(gone).collect();
        let wiped: Ids = gone.iter().map(|i| i.node.node).collect();
        let removals =
            gone.iter().map(|i| Removal { key: i.node.key(), table: Table::Node as u32 });
        let upserts: Vec<&Item> = tables
            .items
            .iter()
            .filter(|i| old.get(&i.node.node) != new.get(&i.node.node))
            .collect();
        let (old, new, rows) = (&last.sides, &tables.sides, Sides::default());
        let mut diff = Diff { old, new, wiped: &wiped, rows, removals: removals.collect() };
        each_side(&mut diff);
        encode(header, &tables.roots, &upserts, &diff.rows, diff.removals)
    }
}

fn placed(t: &Tables) -> BTreeMap<u32, (&Item, Option<u32>)> {
    let parents = t.items.iter().flat_map(|i| i.children.iter().map(|&c| (c, i.node.node)));
    let parents: BTreeMap<u32, u32> = parents.collect();
    t.items.iter().map(|i| (i.node.node, (i, parents.get(&i.node.node).copied()))).collect()
}

fn encode(
    header: Header,
    roots: &[u32],
    items: &[&Item],
    sides: &Sides,
    removals: Vec<Removal>,
) -> Refused<Revision> {
    let mut r = Revision { header, ..Revision::default() };
    r.header.roots = roots.len() as u32;
    r.children.extend(roots);
    for item in items {
        let mut n = item.node;
        n.children_offset = r.children.len() as u32;
        n.children_count = item.children.len() as u32;
        r.children.extend(&item.children);
        r.nodes.push(n);
        r.header.tables |= 1 << Table::Node as u32;
    }
    struct Feed<'a>(&'a mut Revision, &'a Sides);
    impl Visit for Feed<'_> {
        fn side<R: Side>(&mut self) {
            for (row, text) in R::of(self.1).values() {
                let mut row = *row;
                row.set_text((self.0.utf8.len() as u32, text.len() as u32));
                self.0.utf8.extend(text.as_bytes());
                R::rows_mut(self.0).push(row);
                self.0.header.tables |= 1 << R::TABLE as u32;
            }
        }
    }
    each_side(&mut Feed(&mut r, sides));
    for gone in &removals {
        r.header.tables |= 1 << gone.table;
    }
    r.removals = removals;
    Ok(r)
}

struct Diff<'a> {
    old: &'a Sides,
    new: &'a Sides,
    wiped: &'a Ids,
    rows: Sides,
    removals: Vec<Removal>,
}

impl Visit for Diff<'_> {
    fn side<R: Side>(&mut self) {
        let (old, new) = (R::of(self.old), R::of(self.new));
        let wiped = |k: &u64| R::BY_NODE && self.wiped.contains(&(*k as u32));
        for (k, row) in new.iter().filter(|(k, row)| wiped(k) || old.get(k) != Some(row)) {
            R::of_mut(&mut self.rows).insert(*k, row.clone());
        }
        self.removals.extend(
            old.keys()
                .filter(|k| !new.contains_key(k) && !wiped(k))
                .map(|&key| Removal { key, table: R::TABLE as u32 }),
        );
    }
}
