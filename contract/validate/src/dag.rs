//! Hash-consed symbolic observation DAG for Stage 2 VM lowering validation (`LLP 1196` D5a).
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub usize);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DagNode {
    Number(u64),
    Str(String),
    Bool(bool),
    None,
    Unit,
    Slot(u32),
    Param(u16),
    Derive(u32),
    Resource(u32),
    Some(NodeId),
    Unary(u8, NodeId),
    Binary(u8, NodeId, NodeId),
    Concat(NodeId, NodeId),
    Ternary(NodeId, NodeId, NodeId),
    StdlibCall(u8, Vec<NodeId>),
    List(Vec<NodeId>),
    Record(u32, Vec<NodeId>),
    Field(NodeId, u16),
    LoadEnv(u8),
    CollectionStatus(u16),
    CollectionWriteResult(u16, u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffectObs {
    Send(u32, String, Vec<NodeId>),
    Command(String, Vec<NodeId>),
    Emit(u16, Vec<NodeId>),
    Refresh(u32),
    CollectionWrite(u16, NodeId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyObs {
    pub return_val: NodeId,
    pub writes: BTreeMap<u32, NodeId>,
    pub writes_mask: BTreeMap<u32, NodeId>,
    pub effects: Vec<(NodeId, EffectObs)>,
    pub aborted_cond: NodeId,
    pub write_allowlist_ok: bool,
    pub post_store_load_ok: bool,
    pub single_store_ok: bool,
    pub instructions: usize,
    pub dag_nodes: usize,
}

pub struct DagArena {
    nodes: Vec<DagNode>,
    sizes: Vec<usize>,
    intern: BTreeMap<DagNode, NodeId>,
    pub hash_cons: bool,
    pub created: usize,
}

impl DagArena {
    pub fn new(hash_cons: bool) -> Self {
        Self {
            nodes: vec![],
            sizes: vec![],
            intern: BTreeMap::new(),
            hash_cons,
            created: 0,
        }
    }

    pub fn mk(&mut self, node: DagNode) -> NodeId {
        if self.hash_cons {
            if let Some(&id) = self.intern.get(&node) {
                return id;
            }
            let id = NodeId(self.nodes.len());
            self.nodes.push(node.clone());
            self.sizes.push(1);
            self.intern.insert(node, id);
            self.created += 1;
            id
        } else {
            let weight = self.unshared_weight(&node);
            self.created = self.created.saturating_add(weight).min(10_000_000);
            let id = NodeId(self.nodes.len());
            self.nodes.push(node);
            self.sizes.push(weight);
            id
        }
    }

    pub fn node(&self, id: NodeId) -> &DagNode {
        &self.nodes[id.0]
    }

    pub fn mk_ternary(&mut self, c: NodeId, mut t: NodeId, mut e: NodeId) -> NodeId {
        if t == c {
            t = self.mk(DagNode::Bool(true));
        } else if matches!(self.node(t), DagNode::Unary(1, x) if *x == c) {
            t = self.mk(DagNode::Bool(false));
        } else if let DagNode::Ternary(tc, tt, te) = *self.node(t) {
            if tc == c {
                t = tt;
            } else if matches!(self.node(tc), DagNode::Unary(1, x) if *x == c) {
                t = te;
            }
        }
        if e == c {
            e = self.mk(DagNode::Bool(false));
        } else if matches!(self.node(e), DagNode::Unary(1, x) if *x == c) {
            e = self.mk(DagNode::Bool(true));
        } else if let DagNode::Ternary(ec, et, ee) = *self.node(e) {
            if ec == c {
                e = ee;
            } else if matches!(self.node(ec), DagNode::Unary(1, x) if *x == c) {
                e = et;
            }
        }
        if t == e {
            return t;
        }
        match (self.node(c), self.node(t), self.node(e)) {
            (DagNode::Bool(true), _, _) => t,
            (DagNode::Bool(false), _, _) => e,
            (_, DagNode::Bool(true), DagNode::Bool(false)) => c,
            (_, DagNode::Bool(false), DagNode::Bool(true)) => self.mk_not(c),
            _ => self.mk(DagNode::Ternary(c, t, e)),
        }
    }

    pub fn mk_and(&mut self, a: NodeId, b: NodeId) -> NodeId {
        if a == b {
            return a;
        }
        let f = self.mk(DagNode::Bool(false));
        match (self.node(a), self.node(b)) {
            (DagNode::Bool(true), _) => b,
            (_, DagNode::Bool(true)) => a,
            (DagNode::Bool(false), _) | (_, DagNode::Bool(false)) => f,
            (DagNode::Unary(1, x), _) if *x == b => f,
            (_, DagNode::Unary(1, x)) if *x == a => f,
            _ => self.mk_ternary(a, b, f),
        }
    }

    pub fn mk_or(&mut self, a: NodeId, b: NodeId) -> NodeId {
        if a == b {
            return a;
        }
        let t = self.mk(DagNode::Bool(true));
        match (self.node(a), self.node(b)) {
            (DagNode::Bool(true), _) | (_, DagNode::Bool(true)) => t,
            (DagNode::Bool(false), _) => b,
            (_, DagNode::Bool(false)) => a,
            (DagNode::Unary(1, x), _) if *x == b => t,
            (_, DagNode::Unary(1, x)) if *x == a => t,
            _ => self.mk_ternary(a, t, b),
        }
    }

    pub fn mk_not(&mut self, a: NodeId) -> NodeId {
        match *self.node(a) {
            DagNode::Bool(b) => self.mk(DagNode::Bool(!b)),
            DagNode::Unary(1, inner) => inner,
            _ => self.mk(DagNode::Unary(1, a)),
        }
    }

    pub fn merge_writes(
        &mut self,
        cond: NodeId,
        base: &BTreeMap<u32, NodeId>,
        tw: &BTreeMap<u32, NodeId>,
        ew: &BTreeMap<u32, NodeId>,
    ) -> BTreeMap<u32, NodeId> {
        let mut merged = base.clone();
        for &sid in tw.keys().chain(ew.keys()) {
            let tv = tw
                .get(&sid)
                .or_else(|| base.get(&sid))
                .copied()
                .unwrap_or_else(|| self.mk(DagNode::Slot(sid)));
            let ev = ew
                .get(&sid)
                .or_else(|| base.get(&sid))
                .copied()
                .unwrap_or_else(|| self.mk(DagNode::Slot(sid)));
            merged.insert(sid, self.mk_ternary(cond, tv, ev));
        }
        merged
    }

    pub fn merge_writes_mask(
        &mut self,
        cond: NodeId,
        base: &BTreeMap<u32, NodeId>,
        tw: &BTreeMap<u32, NodeId>,
        ew: &BTreeMap<u32, NodeId>,
    ) -> BTreeMap<u32, NodeId> {
        let f = self.mk(DagNode::Bool(false));
        let mut merged = BTreeMap::new();
        let keys: BTreeSet<u32> = base
            .keys()
            .chain(tw.keys())
            .chain(ew.keys())
            .copied()
            .collect();
        for sid in keys {
            let tm = tw
                .get(&sid)
                .or_else(|| base.get(&sid))
                .copied()
                .unwrap_or(f);
            let em = ew
                .get(&sid)
                .or_else(|| base.get(&sid))
                .copied()
                .unwrap_or(f);
            let m = self.mk_ternary(cond, tm, em);
            if m != f {
                merged.insert(sid, m);
            }
        }
        merged
    }

    fn unshared_weight(&self, node: &DagNode) -> usize {
        let s = match node {
            DagNode::Some(a) | DagNode::Unary(_, a) | DagNode::Field(a, _) => {
                1usize.saturating_add(self.sizes[a.0])
            }
            DagNode::Binary(_, a, b) | DagNode::Concat(a, b) => 1usize
                .saturating_add(self.sizes[a.0])
                .saturating_add(self.sizes[b.0]),
            DagNode::Ternary(c, t, e) => 1usize
                .saturating_add(self.sizes[c.0])
                .saturating_add(self.sizes[t.0])
                .saturating_add(self.sizes[e.0]),
            DagNode::StdlibCall(_, xs) | DagNode::List(xs) | DagNode::Record(_, xs) => xs
                .iter()
                .fold(1usize, |a, x| a.saturating_add(self.sizes[x.0])),
            _ => 1,
        };
        s.min(1_000_000)
    }

    pub fn structurally_equal(
        &self,
        a: &BodyObs,
        b: &BodyObs,
        declared: &BTreeSet<u32>,
    ) -> Result<(), String> {
        if !b.write_allowlist_ok {
            return Err("VM body wrote slot outside declared action write allowlist".into());
        }
        if !b.post_store_load_ok {
            return Err("VM body executed LoadSlot after StoreSlot on the same slot".into());
        }
        if !b.single_store_ok {
            return Err(
                "VM body executed more than one StoreSlot on the same slot on one path".into(),
            );
        }
        if a.aborted_cond != b.aborted_cond {
            return Err(format!(
                "abort outcome predicate mismatch: {:?} vs {:?}",
                self.node(a.aborted_cond),
                self.node(b.aborted_cond)
            ));
        }
        if a.return_val != b.return_val {
            return Err(format!(
                "return mismatch: {:?} vs {:?}",
                self.node(a.return_val),
                self.node(b.return_val)
            ));
        }
        if a.writes_mask != b.writes_mask {
            return Err(format!(
                "write presence mask mismatch: {:?} vs {:?}",
                a.writes_mask, b.writes_mask
            ));
        }
        if a.writes != b.writes {
            return Err(format!("write mismatch: {:?} vs {:?}", a.writes, b.writes));
        }
        if let Some(s) = b.writes.keys().find(|s| !declared.contains(s)) {
            return Err(format!("slot {s} missing from declared write table"));
        }
        if a.effects != b.effects {
            return Err(format!(
                "effect mismatch: {:?} vs {:?}",
                a.effects, b.effects
            ));
        }
        Ok(())
    }
}
