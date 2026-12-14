//! An independent reader of the published scene. It applies each revision's
//! encoded delta to its own copy, and reads text and order only from that copy.
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Mirror {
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
    /// Apply one encoded delta. A record that does not apply to this copy is a
    /// publication fault, reported with the record.
    pub fn apply(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut r = Bytes(bytes);
        while !r.0.is_empty() {
            let raw = r.take(1)?[0];
            let tag = raw & 0x0f;
            let precision = raw & 0x20 != 0;
            let presentation = raw & 0x40 != 0;
            let extended = raw & 0x10 != 0;
            if (precision || presentation || extended) && !matches!(tag, 4 | 5 | 7) {
                return Err(format!("presentation on non-layout tag {tag}"));
            }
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
                        let point_size =
                            f32::from_le_bytes(r.take(38)?[28..32].try_into().unwrap());
                        if presentation {
                            let [flags, alignment, appearance, low, high] = *r.take(5)? else {
                                unreachable!()
                            };
                            if flags & 16 != 0 {
                                let [said, lo, hi, a, b, c, d] = *r.take(7)? else {
                                    unreachable!()
                                };
                                let leading = f32::from_le_bytes([a, b, c, d]);
                                let kind = said & !1;
                                if !matches!(kind, 0 | 2 | 6 | 10 | 18)
                                    || kind == 18 && leading != 0.
                                    || u16::from_le_bytes([lo, hi]) > 1000
                                    || !leading.is_finite()
                                    || leading < 0.
                                {
                                    return Err("malformed named font".into());
                                }
                            }
                            if flags & 32 != 0 {
                                if flags & 1 == 0 || !point_size.is_finite() || point_size <= 0. {
                                    return Err("invalid point font size".into());
                                }
                            }
                            if flags & 128 != 0 {
                                let fields = r.take(1)?[0];
                                if fields == 0 || fields & !31 != 0 || fields & 24 == 24 {
                                    return Err("unknown extended text fields".into());
                                }
                                if fields & 1 != 0 && r.take(2)? == [0, 0] {
                                    return Err("absent encoded family".into());
                                }
                                for bit in [2, 4] {
                                    if fields & bit != 0 && r.take(1)? != [1] {
                                        return Err("invalid encoded face".into());
                                    }
                                }
                                if fields & 16 != 0 {
                                    r.u32()?;
                                }
                            }
                            if alignment > 6
                                || appearance & !15 != 0
                                || appearance & 3 == 3
                                || u16::from_le_bytes([low, high]) > 1000
                            {
                                return Err("malformed layout presentation".into());
                            }
                        }
                        if precision {
                            for i in 0..5 {
                                let n = f32::from_bits(r.u32()?);
                                if !n.is_finite() || i >= 2 && n < 0. {
                                    return Err("invalid host geometry".into());
                                }
                            }
                        }
                        // Under typography the first line's baseline follows the frame.
                        #[cfg(exact_typography)]
                        r.take(4)?;
                        // Border, scroll bounds, typography and pointer events, in wire order.
                        if extended {
                            let which = r.take(1)?[0];
                            // The upper nibble holds the indicator width without a payload.
                            if which == 0 || which >> 4 > 2 {
                                return Err("malformed layout extension".into());
                            }
                            // Four bounds and three overflow measurements, each 32 bits.
                            for (bit, size) in [49, 7 * 4, 11, 1].into_iter().enumerate() {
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
                // Bit 15: a byte saying what follows the strings, the style choices (1),
                // a count and each field and choice in field order, then the carried
                // columns (2), a count and each column's ordinal, kind and value, in
                // ordinal order.
                if mask & 0x8000 != 0 {
                    let which = r.take(1)?[0];
                    if which == 0 || which & !3 != 0 {
                        return Err(format!("malformed property extension on {slot}"));
                    }
                    if which & 1 != 0 {
                        let n = r.index()?;
                        if n == 0 {
                            return Err("empty style choices".into());
                        }
                        let mut previous = None;
                        for _ in 0..n {
                            let field = u16::from_le_bytes(r.take(2)?.try_into().unwrap());
                            if previous.is_some_and(|p| p >= field) {
                                return Err("unordered style choices".into());
                            }
                            previous = Some(field);
                            r.u32()?;
                        }
                    }
                    if which & 2 != 0 {
                        let count = u16::from_le_bytes(r.take(2)?.try_into().unwrap());
                        let mut last = None;
                        for _ in 0..count {
                            let column = u16::from_le_bytes(r.take(2)?.try_into().unwrap());
                            if last.is_some_and(|l| l >= column) {
                                return Err(format!("columns out of order on {slot}"));
                            }
                            last = Some(column);
                            let kind = r.take(1)?[0];
                            match kind {
                                0 => {
                                    let length = r.index()?;
                                    std::str::from_utf8(r.take(length)?)
                                        .map_err(|_| format!("invalid column on {slot}"))?;
                                }
                                1 => {
                                    if r.take(1)?[0] > 1 {
                                        return Err(format!("invalid boolean column on {slot}"));
                                    }
                                }
                                2 | 3 => drop(r.take(8)?),
                                kind => return Err(format!("unknown column kind {kind}")),
                            }
                        }
                        if count == 0 {
                            return Err(format!("an empty column set on {slot}"));
                        }
                    }
                }
            }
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

    pub fn test_id(&self, id: exact_core::SlotId) -> Option<&str> {
        self.ids.get(&id.slot).map(String::as_str)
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
