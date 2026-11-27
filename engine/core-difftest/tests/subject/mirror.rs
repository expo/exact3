//! An independent reader of the published scene. It applies each revision's
//! encoded delta to its own copy, and reads text and order only from that copy.
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Mirror {
    nodes: BTreeMap<u32, (u32, String)>,
    root: Vec<u32>,
    children: BTreeMap<u32, Vec<u32>>,
}

struct Bytes<'a>(&'a [u8]);
impl Bytes<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        if self.0.len() < n {
            return Err(format!("delta ends {} bytes early", n - self.0.len()));
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn index(&mut self) -> Result<usize, String> {
        Ok(self.u32()? as usize)
    }
}

enum Kind {
    Created,
    Updated,
    Removed,
}

impl Mirror {
    /// Apply one encoded delta. A record that does not apply to this copy is a
    /// publication fault, reported with the record.
    pub fn apply(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut r = Bytes(bytes);
        while !r.0.is_empty() {
            let tag = r.take(1)?[0];
            if tag == 9 {
                let parent = r.u32()?;
                let _generation = r.u32()?;
                let (index, remove, count) = (r.index()?, r.index()?, r.index()?);
                let mut inserted = Vec::new();
                for _ in 0..count {
                    inserted.push(r.u32()?);
                    r.u32()?;
                }
                let list = self.children.entry(parent).or_default();
                if index + remove > list.len() {
                    return Err(format!("child splice past the end of {parent}"));
                }
                list.splice(index..index + remove, inserted);
                continue;
            }
            // Tag 10 carries layout exactly when its node has one, which the
            // record does not say; no reading of it is unambiguous.
            let (kind, layout, splice) = match tag {
                1 => (Kind::Created, false, true),
                4 => (Kind::Created, true, true),
                6 => (Kind::Created, false, false),
                7 => (Kind::Created, true, false),
                2 => (Kind::Updated, false, false),
                5 => (Kind::Updated, true, false),
                3 => (Kind::Removed, false, true),
                8 => (Kind::Removed, false, false),
                _ => return Err(format!("record tag {tag} has no unambiguous reading")),
            };
            let (slot, generation) = (r.u32()?, r.u32()?);
            let text = match kind {
                Kind::Removed => None,
                _ => {
                    let len = r.index()?;
                    let text = String::from_utf8(r.take(len)?.to_vec())
                        .map_err(|_| format!("node {slot} text is not UTF-8"))?;
                    if layout {
                        r.take(38)?;
                    }
                    Some(text)
                }
            };
            let index = if splice { Some(r.index()?) } else { None };
            match (kind, text) {
                (Kind::Created, Some(text)) => {
                    if self.nodes.insert(slot, (generation, text)).is_some() {
                        return Err(format!("node {slot} created twice"));
                    }
                    if let Some(index) = index {
                        if index > self.root.len() {
                            return Err(format!("node {slot} inserted past the root's end"));
                        }
                        self.root.insert(index, slot);
                    }
                }
                (Kind::Updated, Some(text)) => match self.nodes.get_mut(&slot) {
                    Some(node) if node.0 == generation => node.1 = text,
                    _ => return Err(format!("update of absent node {slot}")),
                },
                _ => {
                    if self.nodes.remove(&slot).map(|n| n.0) != Some(generation) {
                        return Err(format!("removal of absent node {slot}"));
                    }
                    if let Some(index) = index {
                        if self.root.get(index) != Some(&slot) {
                            return Err(format!("node {slot} is not at root index {index}"));
                        }
                        self.root.remove(index);
                    }
                }
            }
        }
        Ok(())
    }

    /// Every node in preorder with its identity and text.
    pub fn preorder(&self) -> Result<Vec<(exact_core::SlotId, &str)>, String> {
        let mut out = Vec::new();
        let mut stack: Vec<u32> = self.root.iter().rev().copied().collect();
        while let Some(slot) = stack.pop() {
            let (generation, text) = self
                .nodes
                .get(&slot)
                .ok_or_else(|| format!("ordered node {slot} was never created"))?;
            out.push((
                exact_core::SlotId {
                    slot,
                    generation: *generation,
                },
                text.as_str(),
            ));
            if out.len() > self.nodes.len() {
                return Err("the published order repeats a node".into());
            }
            stack.extend(self.children.get(&slot).into_iter().flatten().rev());
        }
        if out.len() != self.nodes.len() {
            return Err("a published node has no position".into());
        }
        Ok(out)
    }
}
