use super::*;
use heap::Location;
struct Marker<'a> {
    heap: &'a mut Heap,
    stack: &'a mut Vec<u32>,
    overflow: bool,
    visits: u64,
    remaining: &'a mut u64,
    spent: &'a mut u64,
}
impl Marker<'_> {
    fn visit(&mut self) -> Run<()> {
        if self.visits.is_multiple_of(64) {
            debit(self.remaining, self.spent, 1)?
        }
        self.visits += 1;
        Ok(())
    }
    fn mark(&mut self, v: V) -> bool {
        let Some((_, id)) = v.reference() else {
            return false;
        };
        let entry = self.heap.entries[id as usize].as_mut().unwrap();
        if entry.marked {
            return false;
        }
        entry.marked = true;
        if let Location::Small { page, slot, .. } = entry.loc {
            self.heap.pages[page as usize].as_mut().unwrap().marked[slot as usize / 64] |=
                1 << (slot % 64)
        }
        if self.stack.len() < self.stack.capacity() {
            self.stack.push(id)
        } else {
            self.overflow = true
        }
        true
    }
    fn alive(&self, v: V) -> bool {
        v.reference().is_none_or(|(_, id)| {
            self.heap.entries[id as usize]
                .as_ref()
                .is_some_and(|e| e.marked)
        })
    }
    fn scan(&mut self, id: u32) -> Run<()> {
        let e = self.heap.entries[id as usize].as_mut().unwrap();
        if e.scanned {
            return Ok(());
        }
        e.scanned = true;
        let kind = e.kind;
        self.visit()?;
        if matches!(kind, K::ArrayBuffer | K::String) {
            return Ok(());
        }
        let v = V::handle(kind, id);
        let n = self.heap.bytes(v).unwrap().len();
        for i in (0..n).step_by(8) {
            if i != 0 && i % 32768 == 0 {
                self.visit()?;
            }
            let child = V::word(u64::from_le_bytes(
                self.heap.bytes(v).unwrap()[i..i + 8].try_into().unwrap(),
            ));
            self.mark(child);
        }
        Ok(())
    }
    fn drain(&mut self) -> Run<()> {
        loop {
            while let Some(id) = self.stack.pop() {
                self.scan(id)?
            }
            if !self.overflow {
                break;
            }
            self.overflow = false;
            for id in 0..self.heap.entries.len() {
                self.visit()?;
                if self.heap.entries[id]
                    .as_ref()
                    .is_some_and(|e| e.marked && !e.scanned)
                {
                    self.scan(id as u32)?
                }
            }
        }
        Ok(())
    }
}
impl Realm {
    pub(crate) fn collect(&mut self) -> Run<()> {
        for e in self.state.heap.entries.iter_mut().flatten() {
            e.marked = false;
            e.scanned = false
        }
        for p in self.state.heap.pages.iter_mut().flatten() {
            p.marked.fill(0)
        }
        let mut m = Marker {
            heap: &mut self.state.heap,
            stack: &mut self.mark_stack,
            overflow: false,
            visits: 0,
            remaining: &mut self.remaining,
            spent: &mut self.state.fuel,
        };
        m.mark(self.incoming);
        for &v in self
            .regs
            .iter()
            .chain(&self.roots)
            .chain(&self.kept)
            .chain(&self.state.globals)
            .chain(&self.state.shared)
            .chain(self.state.pending.values())
        {
            m.mark(v);
        }
        for f in &self.frames {
            m.mark(f.closure);
        }
        for (v, _) in self.state.calls.values() {
            m.mark(*v);
        }
        for j in &self.jobs {
            for v in [j.callback, j.arg, j.target] {
                m.mark(v);
            }
        }
        for row in &self.state.weak {
            if row.kind == WeakKind::Cleanup {
                m.mark(row.owner);
                m.mark(row.value);
            }
        }
        loop {
            m.drain()?;
            let mut changed = false;
            for row in &self.state.weak {
                m.visit()?;
                if m.alive(row.owner)
                    && (row.kind == WeakKind::Registration
                        || row.kind == WeakKind::Map && m.alive(row.key))
                {
                    changed |= m.mark(row.value)
                }
            }
            if !changed {
                break;
            }
        }
        let batch = self
            .state
            .weak
            .iter()
            .filter(|r| r.kind == WeakKind::Cleanup)
            .map(|r| r.key.as_number().unwrap() as usize)
            .max()
            .unwrap_or(0)
            + 1;
        self.state.weak.retain_mut(|row| {
            if !m.alive(row.owner) {
                return false;
            }
            if row.kind == WeakKind::Registration && !m.alive(row.key) {
                row.kind = WeakKind::Cleanup;
                row.owner = m.heap.words(row.owner).unwrap().next().unwrap();
                row.key = V::number(batch as f64);
            }
            m.alive(row.key)
        });

        for id in 0..self.state.heap.entries.len() {
            if self.state.heap.entries[id]
                .as_ref()
                .is_some_and(|e| !e.marked)
            {
                if let Some(idx) = self.state.strings.remove(&(id as u32)) {
                    self.state.index_bytes -= 64 + 4 * idx.offsets.len()
                }
                self.state.heap.remove(id as u32)
            }
        }
        let heap = &mut self.state.heap;
        for list in &mut heap.free {
            list.retain(|&(id, _)| heap.pages[id as usize].is_some())
        }
        let t = self.state.threshold;
        self.state.threshold = if (self.charged() as u64) < t / 4 {
            (t / 2).max(256 << 10)
        } else {
            t.saturating_mul(2).min(1 << 63)
        };
        Ok(())
    }
}
