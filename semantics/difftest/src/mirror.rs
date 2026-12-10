//! Independent scene mirror reading encoded Core delta bytes in preorder
//! (matches `engine/core-difftest/tests/subject/mirror.rs`).
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Mirror {
    nodes: BTreeMap<u32, (u32, String)>,
    ids: BTreeMap<u32, String>,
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
    pub(crate) fn apply(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut r = Bytes(bytes);
        while !r.0.is_empty() {
            let raw = r.take(1)?[0];
            let tag = raw & 0x0f;
            let precision = raw & 0x20 != 0;
            let presentation = raw & 0x40 != 0;
            let extended = raw & 0x10 != 0;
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
                        let _frame = r.take(38)?;
                        if presentation {
                            let [flags, _, _, _, _] = *r.take(5)? else {
                                unreachable!()
                            };
                            if flags & 16 != 0 {
                                r.take(7)?;
                            }
                            if flags & 128 != 0 {
                                let fields = r.take(1)?[0];
                                if fields & 1 != 0 {
                                    r.take(2)?;
                                }
                                if fields & 2 != 0 {
                                    r.take(1)?;
                                }
                                if fields & 4 != 0 {
                                    r.take(1)?;
                                }
                                if fields & 16 != 0 {
                                    r.u32()?;
                                }
                            }
                        }
                        if precision {
                            for _ in 0..5 {
                                r.u32()?;
                            }
                        }
                        if extended {
                            let which = r.take(1)?[0];
                            for (bit, size) in [49, 20, 11, 1].into_iter().enumerate() {
                                if which & (1 << bit) != 0 {
                                    r.take(size)?;
                                }
                            }
                        }
                    }
                    Some(text)
                }
            };
            self.ids.remove(&slot);
            if raw & 0x80 != 0 {
                let mask = u16::from_le_bytes(r.take(2)?.try_into().unwrap());
                for bit in 0..15 {
                    if mask & (1 << bit) == 0 {
                        continue;
                    }
                    if bit < 2 {
                        r.u32()?;
                    } else {
                        let length = r.index()?;
                        let value = std::str::from_utf8(r.take(length)?)
                            .map_err(|_| format!("invalid property on {slot}"))?;
                        if bit == 2 {
                            self.ids.insert(slot, value.to_owned());
                        }
                    }
                }
                if mask & 0x8000 != 0 {
                    let which = r.take(1)?[0];
                    if which & 1 != 0 {
                        let n = r.index()?;
                        for _ in 0..n {
                            r.take(2)?;
                            r.u32()?;
                        }
                    }
                    if which & 2 != 0 {
                        let count = u16::from_le_bytes(r.take(2)?.try_into().unwrap());
                        for _ in 0..count {
                            r.take(2)?;
                            let kind = r.take(1)?[0];
                            match kind {
                                0 => {
                                    let length = r.index()?;
                                    r.take(length)?;
                                }
                                1 => {
                                    r.take(1)?;
                                }
                                2 | 3 => {
                                    r.take(8)?;
                                }
                                kind => return Err(format!("unknown column kind {kind}")),
                            }
                        }
                    }
                }
            }
            let index = if splice { Some(r.index()?) } else { None };
            match (kind, text) {
                (Kind::Created, Some(text)) => {
                    self.nodes.insert(slot, (generation, text));
                    if let Some(index) = index {
                        self.root.insert(index, slot);
                    }
                }
                (Kind::Updated, Some(text)) => {
                    if let Some(node) = self.nodes.get_mut(&slot) {
                        node.1 = text;
                    }
                }
                _ => {
                    self.nodes.remove(&slot);
                    if let Some(index) = index {
                        if index < self.root.len() && self.root[index] == slot {
                            self.root.remove(index);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn test_id(&self, id: exact_core::SlotId) -> Option<&str> {
        self.ids.get(&id.slot).map(String::as_str)
    }

    pub(crate) fn preorder(&self) -> Vec<(exact_core::SlotId, &str)> {
        let mut out = Vec::new();
        let mut stack: Vec<u32> = self.root.iter().rev().copied().collect();
        while let Some(slot) = stack.pop() {
            let Some((generation, text)) = self.nodes.get(&slot) else {
                continue;
            };
            out.push((
                exact_core::SlotId {
                    slot,
                    generation: *generation,
                },
                text.as_str(),
            ));
            if let Some(children) = self.children.get(&slot) {
                stack.extend(children.iter().rev().copied());
            }
        }
        out
    }
}
