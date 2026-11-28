use crate::heap::Slots;
use crate::vm::Frame;
use crate::{
    Cell, Config, Dispatch, FuelMode, GeneratorLayout, Heap, Program, RunError, Value, Vm,
};

const MAGIC: &[u8; 8] = b"X3JSSP01";

pub(crate) fn encode(vm: &Vm) -> Vec<u8> {
    let mut out = Writer(Vec::new());
    out.0.extend_from_slice(MAGIC);
    out.u32(vm.config.memory_budget);
    out.u32(vm.config.collection_interval);
    out.u8(vm.config.dispatch as u8);
    out.u8(vm.config.fuel as u8);
    out.u8(vm.config.cache_width);
    out.u8(vm.config.generator_layout as u8);
    out.u32(vm.pc);
    out.u32(vm.base);
    out.u64(vm.fuel_spent);
    out.u8(u8::from(vm.edge_started));
    out.u64(vm.allocations);
    out.values(&vm.registers);
    out.u32(vm.frames.len() as u32);
    for frame in &vm.frames {
        out.u32(frame.return_pc);
        out.u32(frame.caller_base);
        out.u32(frame.base);
        out.u8(frame.destination);
        out.optional_value(frame.construct);
    }
    out.u32(vm.heap.cells.len() as u32);
    for cell in &vm.heap.cells {
        match cell {
            Cell::Object {
                shape,
                slots,
                prototype,
            } => {
                out.u8(0);
                out.u32(*shape);
                out.values(slots.as_slice());
                out.optional_u32(*prototype);
            }
            Cell::Array(values) => {
                out.u8(1);
                out.values(values.as_slice());
            }
            Cell::Closure { function, captures } => {
                out.u8(2);
                out.u32(*function);
                out.values(captures.as_slice());
            }
            Cell::Native(id) => {
                out.u8(3);
                out.u8(*id);
            }
            Cell::Generator {
                function,
                pc,
                registers,
                done,
            } => {
                out.u8(4);
                out.u32(*function);
                out.u32(*pc);
                out.values(registers);
                out.u8(u8::from(*done));
            }
        }
    }
    out.0
}

pub(crate) fn decode(program: Program, bytes: &[u8]) -> Result<Vm, RunError> {
    let mut input = Reader { bytes, at: 0 };
    if input.take(8)? != MAGIC {
        return Err(RunError::Image("magic"));
    }
    let config = Config {
        memory_budget: input.u32()?,
        collection_interval: input.u32()?,
        dispatch: match input.u8()? {
            0 => Dispatch::Match,
            1 => Dispatch::Threaded,
            2 => Dispatch::Super,
            _ => return Err(RunError::Image("dispatch")),
        },
        fuel: match input.u8()? {
            0 => FuelMode::Instruction,
            1 => FuelMode::Block,
            2 => FuelMode::Edge,
            _ => return Err(RunError::Image("fuel")),
        },
        cache_width: input.u8()?,
        generator_layout: match input.u8()? {
            0 => GeneratorLayout::MoveOnSuspend,
            1 => GeneratorLayout::HeapFromStart,
            _ => return Err(RunError::Image("generator layout")),
        },
    };
    let pc = input.u32()?;
    let base = input.u32()?;
    let fuel_spent = input.u64()?;
    let edge_started = input.boolean()?;
    let allocations = input.u64()?;
    let mut registers = input.values()?;
    registers.reserve(256usize.saturating_sub(registers.len()));
    let frame_count = input.u32()? as usize;
    let mut frames = Vec::with_capacity(frame_count);
    for _ in 0..frame_count {
        frames.push(Frame {
            return_pc: input.u32()?,
            caller_base: input.u32()?,
            base: input.u32()?,
            destination: input.u8()?,
            construct: input.optional_value()?,
        });
    }
    let cell_count = input.u32()? as usize;
    let mut cells = Vec::with_capacity(cell_count);
    for _ in 0..cell_count {
        cells.push(match input.u8()? {
            0 => Cell::Object {
                shape: input.u32()?,
                slots: Slots::new(&input.values()?).map_err(|_| RunError::Image("object slots"))?,
                prototype: input.optional_u32()?,
            },
            1 => Cell::Array(
                Slots::new(&input.values()?).map_err(|_| RunError::Image("array slots"))?,
            ),
            2 => Cell::Closure {
                function: input.u32()?,
                captures: Slots::new(&input.values()?)
                    .map_err(|_| RunError::Image("closure captures"))?,
            },
            3 => Cell::Native(input.u8()?),
            4 => Cell::Generator {
                function: input.u32()?,
                pc: input.u32()?,
                registers: input.values()?,
                done: input.boolean()?,
            },
            _ => return Err(RunError::Image("cell")),
        });
    }
    if input.at != bytes.len() {
        return Err(RunError::Image("trailing bytes"));
    }
    let charged = cells.iter().map(Cell::bytes).sum();
    if charged > config.memory_budget {
        return Err(RunError::Image("memory budget"));
    }
    let in_heap = |value: Value| {
        value
            .as_ref()
            .is_none_or(|index| index < cells.len() as u32)
    };
    if !registers.iter().copied().all(in_heap)
        || !frames
            .iter()
            .filter_map(|frame| frame.construct)
            .all(in_heap)
        || cells.iter().any(|cell| {
            let mut bad = false;
            cell.visit_values(|value| bad |= !in_heap(value));
            bad
        })
    {
        return Err(RunError::Image("heap index"));
    }
    for cell in &cells {
        match cell {
            Cell::Object { shape, .. } if *shape as usize >= program.shapes.len() => {
                return Err(RunError::Image("shape"));
            }
            Cell::Closure { function, .. } | Cell::Generator { function, .. }
                if *function as usize >= program.functions.len() =>
            {
                return Err(RunError::Image("function"));
            }
            _ => {}
        }
    }
    let mut vm = Vm::new(program, config)?;
    if pc as usize >= vm.program.code.len()
        || base as usize >= registers.len()
        || frames
            .iter()
            .any(|frame| frame.base as usize >= registers.len())
    {
        return Err(RunError::Image("machine state"));
    }
    vm.pc = pc;
    vm.base = base;
    vm.fuel_spent = fuel_spent;
    vm.edge_started = edge_started;
    vm.allocations = allocations;
    vm.registers = registers;
    vm.frames = frames;
    vm.heap = Heap { cells, charged };
    Ok(vm)
}

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn values(&mut self, values: &[Value]) {
        self.u32(values.len() as u32);
        values.iter().for_each(|value| self.u64(value.bits()));
    }

    fn optional_u32(&mut self, value: Option<u32>) {
        self.u8(u8::from(value.is_some()));
        if let Some(value) = value {
            self.u32(value);
        }
    }

    fn optional_value(&mut self, value: Option<Value>) {
        self.u8(u8::from(value.is_some()));
        if let Some(value) = value {
            self.u64(value.bits());
        }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8], RunError> {
        let end = self
            .at
            .checked_add(count)
            .ok_or(RunError::Image("length"))?;
        let bytes = self
            .bytes
            .get(self.at..end)
            .ok_or(RunError::Image("truncated"))?;
        self.at = end;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8, RunError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, RunError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u64(&mut self) -> Result<u64, RunError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn boolean(&mut self) -> Result<bool, RunError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(RunError::Image("boolean")),
        }
    }

    fn values(&mut self) -> Result<Vec<Value>, RunError> {
        let count = self.u32()? as usize;
        if count > self.bytes.len().saturating_sub(self.at) / 8 {
            return Err(RunError::Image("values"));
        }
        (0..count)
            .map(|_| self.u64().map(Value::from_bits))
            .collect()
    }

    fn optional_u32(&mut self) -> Result<Option<u32>, RunError> {
        if self.boolean()? {
            Ok(Some(self.u32()?))
        } else {
            Ok(None)
        }
    }

    fn optional_value(&mut self) -> Result<Option<Value>, RunError> {
        if self.boolean()? {
            Ok(Some(Value::from_bits(self.u64()?)))
        } else {
            Ok(None)
        }
    }
}
