//! A shared value contributes its full extent at each occurrence.
use super::{Trap, Value};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::collections::BTreeMap as HashMap;
use exact_plan::bytecode::{MAX_STRING, MAX_VALUE_DEPTH, MAX_VALUE_NODES};
#[derive(Clone, Copy)]
pub struct Size {
    nodes: u64,
    bytes: usize,
    depth: usize,
}
impl Size {
    pub fn container() -> Self {
        Self {
            nodes: 1,
            bytes: 0,
            depth: 0,
        }
    }
    pub fn remaining(&self) -> (u64, usize) {
        (MAX_VALUE_NODES - self.nodes, MAX_STRING - self.bytes)
    }
    pub fn add_value(&mut self, child: &Value, pc: usize) -> Result<(), Trap> {
        self.add(size(child, pc)?, pc)
    }
    pub fn add(&mut self, child: Size, pc: usize) -> Result<(), Trap> {
        self.nodes += child.nodes;
        self.bytes = self.bytes.saturating_add(child.bytes);
        self.depth = self.depth.max(child.depth + 1);
        if self.depth > MAX_VALUE_DEPTH as usize {
            return Err(Trap::ValueTooDeep { pc });
        }
        if self.nodes > MAX_VALUE_NODES || self.bytes > MAX_STRING {
            return Err(Trap::ValueTooLarge { pc });
        }
        Ok(())
    }
}
pub(crate) fn size(value: &Value, pc: usize) -> Result<Size, Trap> {
    fn measure(
        v: &Value,
        level: usize,
        through_option: bool,
        seen: &mut HashMap<usize, Size>,
        pc: usize,
    ) -> Result<Size, Trap> {
        if level > MAX_VALUE_DEPTH as usize {
            return Err(Trap::ValueTooDeep { pc });
        }
        let mut out = Size::container();
        match v {
            Value::Option(Some(inner)) => {
                out.nodes = 0;
                out.add(measure(inner, level + 1, true, seen, pc)?, pc)?;
            }
            Value::List(xs) | Value::Record(xs) => {
                if let Some(size) = seen.get(&xs.addr()) {
                    return Ok(*size);
                }
                for item in xs.iter() {
                    out.add(measure(item, level + 1, false, seen, pc)?, pc)?
                }
                // A repeated parent reuses its own size. An option can share
                // its contents without increasing the child's reference count.
                if level != 0
                    && out.nodes >= 64
                    && (through_option || exact_plan::Items::strong_count(xs) > 1)
                {
                    seen.insert(xs.addr(), out);
                }
            }
            v => out.bytes = v.text_len(),
        }
        Ok(out)
    }
    measure(value, 0, false, &mut HashMap::new(), pc)
}
pub(crate) fn check(value: &Value, pc: usize) -> Result<(), Trap> {
    size(value, pc).map(|_| ())
}
