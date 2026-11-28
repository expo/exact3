use crate::heap::Slots;
use crate::{Cell, Heap, Instr, Op, Program, Property, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dispatch {
    Match,
    Threaded,
    Super,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FuelMode {
    Instruction,
    Block,
    Edge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeneratorLayout {
    MoveOnSuspend,
    HeapFromStart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub memory_budget: u32,
    pub collection_interval: u32,
    pub dispatch: Dispatch,
    pub fuel: FuelMode,
    pub cache_width: u8,
    pub generator_layout: GeneratorLayout,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            memory_budget: 64 * 1024 * 1024,
            collection_interval: 4096,
            dispatch: Dispatch::Super,
            fuel: FuelMode::Edge,
            cache_width: 4,
            generator_layout: GeneratorLayout::MoveOnSuspend,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    Fuel,
    Memory,
    Type(&'static str),
    Bounds,
    Hole,
    Verify(&'static str),
    Image(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RunState {
    Complete(Value),
    Stopped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub instructions: u64,
    pub allocations: u64,
    pub collections: u64,
    pub cache_hits: u64,
    pub slow_properties: u64,
    pub host_fuel: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Frame {
    pub return_pc: u32,
    pub caller_base: u32,
    pub base: u32,
    pub destination: u8,
    pub construct: Option<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CacheEntry {
    shape: u32,
    slot: u16,
    depth: u8,
    getter: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct Cache {
    entries: Vec<CacheEntry>,
}

enum Step {
    Continue,
    Complete(Value),
}

enum Lookup {
    Value(Value),
    Getter(Value),
}

/// A session-owned register machine. Inline caches are deliberately outside
/// the image and may be empty without changing an answer or fuel count.
#[derive(Clone, Debug, PartialEq)]
pub struct Vm {
    pub(crate) program: Program,
    pub(crate) heap: Heap,
    pub(crate) registers: Vec<Value>,
    pub(crate) frames: Vec<Frame>,
    pub(crate) pc: u32,
    pub(crate) base: u32,
    pub(crate) fuel_spent: u64,
    pub(crate) edge_started: bool,
    pub(crate) allocations: u64,
    pub(crate) config: Config,
    caches: Vec<Cache>,
    block_cost: Vec<u32>,
    remaining: u64,
    pub(crate) stats: Stats,
}

impl Vm {
    pub fn new(program: Program, config: Config) -> Result<Self, RunError> {
        program.verify().map_err(RunError::Verify)?;
        let block_cost = block_costs(&program);
        let mut registers = Vec::with_capacity(256);
        registers.resize(usize::from(program.registers), Value::UNDEFINED);
        Ok(Self {
            registers,
            caches: vec![Cache::default(); usize::from(program.cache_sites)],
            pc: program.entry,
            program,
            heap: Heap::default(),
            frames: Vec::with_capacity(64),
            base: 0,
            fuel_spent: 0,
            edge_started: false,
            allocations: 0,
            config,
            block_cost,
            remaining: 0,
            stats: Stats::default(),
        })
    }

    pub fn run(&mut self, fuel: u64) -> Result<RunState, RunError> {
        self.remaining = fuel;
        loop {
            let pc = self.pc as usize;
            let ins = *self.program.code.get(pc).ok_or(RunError::Bounds)?;
            if !self.admit_fuel(pc, &ins)? {
                return Ok(RunState::Stopped);
            }
            self.pc += 1;
            self.stats.instructions += 1;
            let step = match match self.config.dispatch {
                Dispatch::Match | Dispatch::Super => self.execute(ins),
                Dispatch::Threaded => HANDLERS[ins.op as usize](self, ins),
            } {
                Ok(step) => step,
                Err(RunError::Fuel) => {
                    self.pc = pc as u32;
                    return Ok(RunState::Stopped);
                }
                Err(error) => {
                    self.pc = pc as u32;
                    return Err(error);
                }
            };
            if let Step::Complete(value) = step {
                return Ok(RunState::Complete(value));
            }
            if self.config.dispatch == Dispatch::Super {
                if let Some(value) = self.try_super()? {
                    return Ok(RunState::Complete(value));
                }
            }
        }
    }

    pub fn heap(&self) -> &Heap {
        &self.heap
    }

    pub fn fuel_spent(&self) -> u64 {
        self.fuel_spent
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    pub fn clear_caches(&mut self) {
        self.caches
            .iter_mut()
            .for_each(|cache| cache.entries.clear());
    }

    pub fn image(&self) -> Vec<u8> {
        crate::image::encode(self)
    }

    pub fn restore(program: Program, bytes: &[u8]) -> Result<Self, RunError> {
        crate::image::decode(program, bytes)
    }

    fn reg(&self, index: u8) -> Result<Value, RunError> {
        let index = self.base as usize + usize::from(index);
        // The bytecode verifier and image decoder establish this bound.
        Ok(unsafe { *self.registers.get_unchecked(index) })
    }

    fn set_reg(&mut self, index: u8, value: Value) -> Result<(), RunError> {
        let index = self.base as usize + usize::from(index);
        // The bytecode verifier and image decoder establish this bound.
        unsafe { *self.registers.get_unchecked_mut(index) = value };
        Ok(())
    }

    fn admit_fuel(&mut self, pc: usize, ins: &Instr) -> Result<bool, RunError> {
        let charge = match self.config.fuel {
            FuelMode::Instruction => 1,
            FuelMode::Block => self.block_cost[pc] as u64,
            FuelMode::Edge => {
                let op = Op::decode(ins.op).ok_or(RunError::Verify("opcode"))?;
                let backwards = matches!(op, Op::Jump | Op::JumpFalse | Op::Loop) && ins.imm < 0;
                let boundary = matches!(op, Op::Call | Op::New | Op::Next) || backwards;
                if !self.edge_started || boundary { 1 } else { 0 }
            }
        };
        if charge > self.remaining {
            return Ok(false);
        }
        self.remaining -= charge;
        self.fuel_spent += charge;
        if self.config.fuel == FuelMode::Edge {
            self.edge_started = true;
        }
        Ok(true)
    }

    fn try_super(&mut self) -> Result<Option<Value>, RunError> {
        let Some(ins) = self.program.code.get(self.pc as usize).copied() else {
            return Ok(None);
        };
        let op = Op::decode(ins.op).ok_or(RunError::Verify("opcode"))?;
        if !matches!(op, Op::Jump | Op::JumpFalse | Op::Loop) || ins.imm >= 0 {
            return Ok(None);
        }
        let pc = self.pc as usize;
        if !self.admit_fuel(pc, &ins)? {
            return Ok(None);
        }
        self.pc += 1;
        self.stats.instructions += 1;
        Ok(match self.execute(ins)? {
            Step::Continue => None,
            Step::Complete(value) => Some(value),
        })
    }

    fn execute(&mut self, ins: Instr) -> Result<Step, RunError> {
        let op = Op::decode(ins.op).ok_or(RunError::Verify("opcode"))?;
        match op {
            Op::Halt => return Ok(Step::Complete(self.reg(ins.a)?)),
            Op::Const => self.set_reg(ins.a, self.program.constants[ins.imm as usize])?,
            Op::Move => self.set_reg(ins.a, self.reg(ins.b)?)?,
            Op::Add | Op::Sub => {
                let left = self
                    .reg(ins.b)?
                    .as_number()
                    .ok_or(RunError::Type("number"))?;
                let right = self
                    .reg(ins.c)?
                    .as_number()
                    .ok_or(RunError::Type("number"))?;
                let answer = if op == Op::Add {
                    left + right
                } else {
                    left - right
                };
                self.set_reg(ins.a, Value::number(answer))?;
            }
            Op::Less => {
                let left = self
                    .reg(ins.b)?
                    .as_number()
                    .ok_or(RunError::Type("number"))?;
                let right = self
                    .reg(ins.c)?
                    .as_number()
                    .ok_or(RunError::Type("number"))?;
                self.set_reg(ins.a, Value::boolean(left < right))?;
            }
            Op::Jump => self.pc = (self.pc as i64 - 1 + i64::from(ins.imm)) as u32,
            Op::JumpFalse => {
                if !self.reg(ins.a)?.is_truthy() {
                    self.pc = (self.pc as i64 - 1 + i64::from(ins.imm)) as u32;
                }
            }
            Op::NewObject => {
                let mut slots = [Value::UNDEFINED; 4];
                for offset in 0..ins.c {
                    slots[usize::from(offset)] = self.reg(ins.b + offset)?;
                }
                let value = self.allocate(Cell::Object {
                    shape: ins.imm as u32,
                    slots: Slots::new(&slots[..usize::from(ins.c)])
                        .map_err(|_| RunError::Bounds)?,
                    prototype: None,
                })?;
                self.set_reg(ins.a, value)?;
            }
            Op::NewArray => {
                let mut values = [Value::UNDEFINED; 4];
                for offset in 0..ins.c {
                    values[usize::from(offset)] = self.reg(ins.b + offset)?;
                }
                let value = self.allocate(Cell::Array(
                    Slots::new(&values[..usize::from(ins.c)]).map_err(|_| RunError::Bounds)?,
                ))?;
                self.set_reg(ins.a, value)?;
            }
            Op::GetProp => {
                let object = self.reg(ins.b)?;
                match self.get_property(object, ins.c.into(), ins.imm as usize)? {
                    Lookup::Value(value) => self.set_reg(ins.a, value)?,
                    Lookup::Getter(callee) => self.begin_call(ins.a, callee, &[], None)?,
                }
            }
            Op::SetProp => {
                let object = self.reg(ins.a)?;
                let value = self.reg(ins.b)?;
                self.set_property(object, ins.c.into(), value, ins.imm as usize)?;
            }
            Op::GetElem => {
                let array = self.reg(ins.b)?.as_ref().ok_or(RunError::Type("array"))?;
                let index = self.reg(ins.c)?.as_i32().ok_or(RunError::Type("index"))?;
                let Cell::Array(values) = self.heap.cell(array).ok_or(RunError::Bounds)? else {
                    return Err(RunError::Type("array"));
                };
                let value = *values.get(index as usize).ok_or(RunError::Bounds)?;
                if value == Value::HOLE {
                    return Err(RunError::Hole);
                }
                self.set_reg(ins.a, value)?;
            }
            Op::SetElem => {
                let array = self.reg(ins.a)?.as_ref().ok_or(RunError::Type("array"))?;
                let index = self.reg(ins.b)?.as_i32().ok_or(RunError::Type("index"))?;
                let value = self.reg(ins.c)?;
                let Cell::Array(values) = self.heap.cell_mut(array).ok_or(RunError::Bounds)? else {
                    return Err(RunError::Type("array"));
                };
                *values.get_mut(index as usize).ok_or(RunError::Bounds)? = value;
            }
            Op::Closure => {
                let mut captures = [Value::UNDEFINED; 4];
                for offset in 0..ins.c {
                    captures[usize::from(offset)] = self.reg(ins.b + offset)?;
                }
                let value = self.allocate(Cell::Closure {
                    function: ins.imm as u32,
                    captures: Slots::new(&captures[..usize::from(ins.c)])
                        .map_err(|_| RunError::Bounds)?,
                })?;
                self.set_reg(ins.a, value)?;
            }
            Op::Call => {
                let callee = self.reg(ins.b)?;
                let mut args = [Value::UNDEFINED; 8];
                for offset in 0..ins.c {
                    args[usize::from(offset)] = self.reg(ins.b + 1 + offset)?;
                }
                self.begin_call(ins.a, callee, &args[..usize::from(ins.c)], None)?;
            }
            Op::Return => {
                let value = self.reg(ins.a)?;
                if let Some(frame) = self.frames.pop() {
                    self.registers.truncate(frame.base as usize);
                    self.base = frame.caller_base;
                    self.pc = frame.return_pc;
                    self.set_reg(frame.destination, frame.construct.unwrap_or(value))?;
                } else {
                    return Ok(Step::Complete(value));
                }
            }
            Op::New => {
                let callee = self.reg(ins.b)?;
                let mut args = [Value::UNDEFINED; 8];
                for offset in 0..ins.c {
                    args[usize::from(offset)] = self.reg(ins.b + 1 + offset)?;
                }
                let receiver = self.allocate(Cell::Object {
                    shape: ins.imm as u32,
                    slots: Slots::new(&[]).unwrap(),
                    prototype: None,
                })?;
                self.begin_call(ins.a, callee, &args[..usize::from(ins.c)], Some(receiver))?;
            }
            Op::Generator => {
                let function = &self.program.functions[ins.imm as usize];
                if !function.generator {
                    return Err(RunError::Type("generator function"));
                }
                let mut registers = vec![Value::UNDEFINED; usize::from(function.registers)];
                for offset in 0..ins.c {
                    registers[usize::from(offset)] = self.reg(ins.b + offset)?;
                }
                let value = self.allocate(Cell::Generator {
                    function: ins.imm as u32,
                    pc: function.entry,
                    registers,
                    done: false,
                })?;
                self.set_reg(ins.a, value)?;
            }
            Op::Next => {
                let generator = self.reg(ins.b)?;
                let (value, done) = self.resume_generator(generator)?;
                let result = self.allocate(Cell::Object {
                    shape: ins.imm as u32,
                    slots: Slots::new(&[value, Value::boolean(done)]).unwrap(),
                    prototype: None,
                })?;
                self.set_reg(ins.a, result)?;
            }
            Op::Yield => return Err(RunError::Type("yield outside generator")),
            Op::IterResult => {
                let value = self.reg(ins.b)?;
                let done = self.reg(ins.c)?;
                let result = self.allocate(Cell::Object {
                    shape: ins.imm as u32,
                    slots: Slots::new(&[value, done]).unwrap(),
                    prototype: None,
                })?;
                self.set_reg(ins.a, result)?;
            }
            Op::SetPrototype => {
                let object = self.reg(ins.a)?.as_ref().ok_or(RunError::Type("object"))?;
                let prototype = self
                    .reg(ins.b)?
                    .as_ref()
                    .ok_or(RunError::Type("prototype"))?;
                let Cell::Object {
                    prototype: slot, ..
                } = self.heap.cell_mut(object).ok_or(RunError::Bounds)?
                else {
                    return Err(RunError::Type("object"));
                };
                *slot = Some(prototype);
            }
            Op::Native => {
                let value = self.allocate(Cell::Native(ins.imm as u8))?;
                self.set_reg(ins.a, value)?;
            }
            Op::Loop => {
                let index = self
                    .reg(ins.a)?
                    .as_i32()
                    .ok_or(RunError::Type("loop index"))?
                    + 1;
                let limit = self
                    .reg(ins.b)?
                    .as_i32()
                    .ok_or(RunError::Type("loop limit"))?;
                self.set_reg(ins.a, Value::int(index))?;
                if index < limit {
                    self.pc = (self.pc as i64 - 1 + i64::from(ins.imm)) as u32;
                }
            }
        }
        Ok(Step::Continue)
    }

    fn begin_call(
        &mut self,
        destination: u8,
        callee: Value,
        args: &[Value],
        construct: Option<Value>,
    ) -> Result<(), RunError> {
        let index = callee.as_ref().ok_or(RunError::Type("callable"))?;
        let cell = self.heap.cell(index).cloned().ok_or(RunError::Bounds)?;
        match cell {
            Cell::Native(id) => {
                self.stats.host_fuel = self.fuel_spent;
                let answer = match id {
                    0 => Value::number(
                        args.first()
                            .and_then(|value| value.as_number())
                            .ok_or(RunError::Type("number"))?
                            .abs(),
                    ),
                    _ => return Err(RunError::Type("native")),
                };
                self.set_reg(destination, construct.unwrap_or(answer))
            }
            Cell::Closure { function, captures } => {
                let function = self.program.functions[function as usize].clone();
                if function.generator {
                    return Err(RunError::Type("generator call"));
                }
                let caller_base = self.base;
                let base = self.registers.len() as u32;
                self.registers.resize(
                    self.registers.len() + usize::from(function.registers),
                    Value::UNDEFINED,
                );
                for (slot, value) in args
                    .iter()
                    .take(usize::from(function.parameters))
                    .enumerate()
                {
                    self.registers[base as usize + slot] = *value;
                }
                let capture_start = usize::from(function.parameters);
                for (slot, value) in captures.iter().enumerate() {
                    self.registers[base as usize + capture_start + slot] = *value;
                }
                self.frames.push(Frame {
                    return_pc: self.pc,
                    caller_base,
                    base,
                    destination,
                    construct,
                });
                self.base = base;
                self.pc = function.entry;
                Ok(())
            }
            _ => Err(RunError::Type("callable")),
        }
    }

    fn get_property(&mut self, object: Value, key: u16, site: usize) -> Result<Lookup, RunError> {
        let root = object.as_ref().ok_or(RunError::Type("object"))?;
        let Cell::Object { shape, .. } = self.heap.cell(root).ok_or(RunError::Bounds)? else {
            return Err(RunError::Type("object"));
        };
        let shape = *shape;
        if let Some(entry) = self
            .caches
            .get(site)
            .and_then(|cache| cache.entries.iter().find(|entry| entry.shape == shape))
            .copied()
        {
            let mut owner = root;
            for _ in 0..entry.depth {
                let Cell::Object { prototype, .. } =
                    self.heap.cell(owner).ok_or(RunError::Bounds)?
                else {
                    return Err(RunError::Type("object"));
                };
                owner = prototype.ok_or(RunError::Type("prototype"))?;
            }
            let Cell::Object { slots, .. } = self.heap.cell(owner).ok_or(RunError::Bounds)? else {
                return Err(RunError::Type("object"));
            };
            let value = *slots.get(usize::from(entry.slot)).ok_or(RunError::Bounds)?;
            self.stats.cache_hits += 1;
            return Ok(if entry.getter {
                Lookup::Getter(value)
            } else {
                Lookup::Value(value)
            });
        }
        self.stats.slow_properties += 1;
        let mut owner = root;
        let mut depth = 0;
        loop {
            let Cell::Object {
                shape,
                slots,
                prototype,
            } = self.heap.cell(owner).ok_or(RunError::Bounds)?
            else {
                return Err(RunError::Type("object"));
            };
            let descriptor = &self.program.shapes[*shape as usize];
            if let Some(slot) = descriptor
                .keys
                .iter()
                .position(|candidate| *candidate == key)
            {
                let getter = descriptor.kinds[slot] == Property::Getter;
                let value = *slots.get(slot).ok_or(RunError::Bounds)?;
                let root_shape = self.object_shape(root)?;
                if let Some(cache) = self.caches.get_mut(site) {
                    if cache.entries.len() < usize::from(self.config.cache_width) {
                        cache.entries.push(CacheEntry {
                            shape: root_shape,
                            slot: slot as u16,
                            depth,
                            getter,
                        });
                    }
                }
                return Ok(if getter {
                    Lookup::Getter(value)
                } else {
                    Lookup::Value(value)
                });
            }
            owner = prototype.ok_or(RunError::Type("missing property"))?;
            depth += 1;
        }
    }

    fn set_property(
        &mut self,
        object: Value,
        key: u16,
        value: Value,
        site: usize,
    ) -> Result<(), RunError> {
        let root = object.as_ref().ok_or(RunError::Type("object"))?;
        let shape = self.object_shape(root)?;
        if let Some(entry) = self
            .caches
            .get(site)
            .and_then(|cache| {
                cache
                    .entries
                    .iter()
                    .find(|entry| entry.shape == shape && entry.depth == 0)
            })
            .copied()
        {
            let Cell::Object { slots, .. } = self.heap.cell_mut(root).ok_or(RunError::Bounds)?
            else {
                return Err(RunError::Type("object"));
            };
            *slots
                .get_mut(usize::from(entry.slot))
                .ok_or(RunError::Bounds)? = value;
            self.stats.cache_hits += 1;
            return Ok(());
        }
        self.stats.slow_properties += 1;
        let descriptor = &self.program.shapes[shape as usize];
        let Some(slot) = descriptor
            .keys
            .iter()
            .position(|candidate| *candidate == key)
        else {
            return Err(RunError::Type("property add has no declared shape"));
        };
        if descriptor.kinds[slot] != Property::Data {
            return Err(RunError::Type("setter"));
        }
        let Cell::Object { slots, .. } = self.heap.cell_mut(root).ok_or(RunError::Bounds)? else {
            return Err(RunError::Type("object"));
        };
        *slots.get_mut(slot).ok_or(RunError::Bounds)? = value;
        if let Some(cache) = self.caches.get_mut(site) {
            if cache.entries.len() < usize::from(self.config.cache_width) {
                cache.entries.push(CacheEntry {
                    shape,
                    slot: slot as u16,
                    depth: 0,
                    getter: false,
                });
            }
        }
        Ok(())
    }

    fn object_shape(&self, index: u32) -> Result<u32, RunError> {
        let Cell::Object { shape, .. } = self.heap.cell(index).ok_or(RunError::Bounds)? else {
            return Err(RunError::Type("object"));
        };
        Ok(*shape)
    }

    fn resume_generator(&mut self, value: Value) -> Result<(Value, bool), RunError> {
        let index = value.as_ref().ok_or(RunError::Type("generator"))?;
        let cell = {
            let slot = self.heap.cell_mut(index).ok_or(RunError::Bounds)?;
            std::mem::replace(slot, Cell::Native(u8::MAX))
        };
        let (function, mut pc, mut registers, mut done) = match cell {
            Cell::Generator {
                function,
                pc,
                registers,
                done,
            } => (function, pc, registers, done),
            other => {
                *self.heap.cell_mut(index).ok_or(RunError::Bounds)? = other;
                return Err(RunError::Type("generator"));
            }
        };
        if done {
            *self.heap.cell_mut(index).ok_or(RunError::Bounds)? = Cell::Generator {
                function,
                pc,
                registers,
                done,
            };
            return Ok((Value::UNDEFINED, true));
        }
        let answer = (|| {
            loop {
                let ins = self.program.code[pc as usize];
                if !self.admit_fuel(pc as usize, &ins)? {
                    return Err(RunError::Fuel);
                }
                pc += 1;
                self.stats.instructions += 1;
                let read = |registers: &[Value], index: u8| {
                    registers
                        .get(usize::from(index))
                        .copied()
                        .ok_or(RunError::Bounds)
                };
                match Op::decode(ins.op).ok_or(RunError::Verify("opcode"))? {
                    Op::Const => {
                        registers[usize::from(ins.a)] = self.program.constants[ins.imm as usize]
                    }
                    Op::Move => registers[usize::from(ins.a)] = read(&registers, ins.b)?,
                    Op::Add => {
                        let left = read(&registers, ins.b)?
                            .as_number()
                            .ok_or(RunError::Type("number"))?;
                        let right = read(&registers, ins.c)?
                            .as_number()
                            .ok_or(RunError::Type("number"))?;
                        registers[usize::from(ins.a)] = Value::number(left + right);
                    }
                    Op::Jump => pc = (pc as i64 - 1 + i64::from(ins.imm)) as u32,
                    Op::JumpFalse => {
                        if !read(&registers, ins.a)?.is_truthy() {
                            pc = (pc as i64 - 1 + i64::from(ins.imm)) as u32;
                        }
                    }
                    Op::Yield => return read(&registers, ins.a),
                    Op::Return => {
                        done = true;
                        return read(&registers, ins.a);
                    }
                    _ => return Err(RunError::Type("generator opcode")),
                }
            }
        })();
        *self.heap.cell_mut(index).ok_or(RunError::Bounds)? = Cell::Generator {
            function,
            pc,
            registers,
            done,
        };
        Ok((answer?, done))
    }

    fn allocate(&mut self, cell: Cell) -> Result<Value, RunError> {
        let mut cell = cell;
        let bytes = cell.bytes();
        let allocation = self.allocations + 1;
        let periodic = self.config.collection_interval != 0
            && allocation % u64::from(self.config.collection_interval) == 0;
        if periodic || self.heap.charged.saturating_add(bytes) > self.config.memory_budget {
            let (map, live_bytes) = self.live_map();
            if live_bytes.saturating_add(bytes) > self.config.memory_budget {
                return Err(RunError::Memory);
            }
            self.compact(&map, live_bytes);
            cell.rewrite_values(&map);
        }
        if self.heap.charged.saturating_add(bytes) > self.config.memory_budget {
            return Err(RunError::Memory);
        }
        let index = u32::try_from(self.heap.cells.len()).map_err(|_| RunError::Memory)?;
        self.heap.charged += bytes;
        self.heap.cells.push(cell);
        self.allocations = allocation;
        self.stats.allocations += 1;
        Ok(Value::reference(index))
    }

    fn live_map(&self) -> (Vec<u32>, u32) {
        let mut marked = vec![false; self.heap.cells.len()];
        let mut stack = Vec::new();
        self.registers
            .iter()
            .chain(
                self.frames
                    .iter()
                    .filter_map(|frame| frame.construct.as_ref()),
            )
            .filter_map(|value| value.as_ref())
            .for_each(|index| stack.push(index));
        while let Some(index) = stack.pop() {
            let slot = index as usize;
            if slot >= marked.len() || marked[slot] {
                continue;
            }
            marked[slot] = true;
            self.heap.cells[slot].visit_values(|value| {
                if let Some(child) = value.as_ref() {
                    stack.push(child);
                }
            });
        }
        let mut next = 0;
        let mut bytes = 0;
        let map = marked
            .iter()
            .enumerate()
            .map(|(index, live)| {
                if *live {
                    bytes += self.heap.cells[index].bytes();
                    let value = next;
                    next += 1;
                    value
                } else {
                    u32::MAX
                }
            })
            .collect();
        (map, bytes)
    }

    fn compact(&mut self, map: &[u32], live_bytes: u32) {
        let mut cells = Vec::with_capacity(map.iter().filter(|index| **index != u32::MAX).count());
        for (old, next) in map.iter().copied().enumerate() {
            if next != u32::MAX {
                let mut cell = self.heap.cells[old].clone();
                cell.rewrite_values(map);
                cells.push(cell);
            }
        }
        let rewrite = |value: &mut Value| {
            if let Some(old) = value.as_ref() {
                *value = Value::reference(map[old as usize]);
            }
        };
        self.registers.iter_mut().for_each(rewrite);
        self.frames
            .iter_mut()
            .filter_map(|frame| frame.construct.as_mut())
            .for_each(rewrite);
        self.heap.cells = cells;
        self.heap.charged = live_bytes;
        self.clear_caches();
        self.stats.collections += 1;
    }
}

fn block_costs(program: &Program) -> Vec<u32> {
    let mut starts = vec![false; program.code.len()];
    starts[program.entry as usize] = true;
    for function in &program.functions {
        starts[function.entry as usize] = true;
    }
    for (pc, ins) in program.code.iter().enumerate() {
        if let Some(op) = Op::decode(ins.op) {
            if matches!(op, Op::Jump | Op::JumpFalse | Op::Loop) {
                starts[(pc as isize + ins.imm as isize) as usize] = true;
                if pc + 1 < starts.len() {
                    starts[pc + 1] = true;
                }
            } else if matches!(op, Op::Call | Op::New | Op::Next | Op::Return | Op::Halt)
                && pc + 1 < starts.len()
            {
                starts[pc + 1] = true;
            }
        }
    }
    let mut costs = vec![0; program.code.len()];
    for start in 0..starts.len() {
        if starts[start] {
            let end = (start + 1..starts.len())
                .find(|index| starts[*index])
                .unwrap_or(starts.len());
            costs[start] = (end - start) as u32;
        }
    }
    costs
}

type Handler = fn(&mut Vm, Instr) -> Result<Step, RunError>;

fn threaded<const OP: u8>(vm: &mut Vm, mut ins: Instr) -> Result<Step, RunError> {
    ins.op = OP;
    vm.execute(ins)
}

const HANDLERS: [Handler; 25] = [
    threaded::<0>,
    threaded::<1>,
    threaded::<2>,
    threaded::<3>,
    threaded::<4>,
    threaded::<5>,
    threaded::<6>,
    threaded::<7>,
    threaded::<8>,
    threaded::<9>,
    threaded::<10>,
    threaded::<11>,
    threaded::<12>,
    threaded::<13>,
    threaded::<14>,
    threaded::<15>,
    threaded::<16>,
    threaded::<17>,
    threaded::<18>,
    threaded::<19>,
    threaded::<20>,
    threaded::<21>,
    threaded::<22>,
    threaded::<23>,
    threaded::<24>,
];
