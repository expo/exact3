use crate::{Refusal, Work, MAX_MEMORY_BYTES, MAX_TABLE_ELEMENTS, MAX_VALUE_BYTES};
use exact_plan::Value;
use wasmi::{Engine, Linker, Memory, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};
use wasmparser::{Parser, Payload};

const FUEL: u64 = 10_000_000;

pub struct Module {
    engine: Engine,
    wasm: wasmi::Module,
}

fn invalid(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "web.rust-bake-wasm",
        format!("Invalid bake WebAssembly: {error}"),
    )
}

fn admit(bytes: &[u8]) -> Result<(), Refusal> {
    if bytes.len() > MAX_VALUE_BYTES {
        return Err(invalid("artifact exceeds 16 MiB"));
    }
    let mut memories = 0;
    let mut table_elements = 0u64;
    for payload in Parser::new(0).parse_all(bytes) {
        match payload.map_err(invalid)? {
            Payload::ImportSection(rows) => {
                let names = rows
                    .into_iter()
                    .map(|row| {
                        let row = row.map_err(invalid)?;
                        Ok(format!("{}.{}", row.module, row.name))
                    })
                    .collect::<Result<Vec<_>, Refusal>>()?;
                if !names.is_empty() {
                    return Err(Refusal::new(
                        "web.rust-bake-imports",
                        format!("Imports {}", names.join(", ")),
                    ));
                }
            }
            Payload::StartSection { .. } => {
                return Err(Refusal::new(
                    "web.rust-bake-start",
                    "An explicit start function is present",
                ));
            }
            Payload::MemorySection(rows) => {
                memories += rows.count();
                for memory in rows {
                    let memory = memory.map_err(invalid)?;
                    if memory.shared
                        || memory.memory64
                        || memory.page_size_log2.is_some()
                        || !memory
                            .maximum
                            .is_some_and(|max| memory.initial <= max && max <= 1024)
                    {
                        return Err(memory_refusal());
                    }
                }
            }
            Payload::TableSection(rows) => {
                for table in rows {
                    let table = table.map_err(invalid)?.ty;
                    table_elements =
                        table_elements.saturating_add(table.maximum.unwrap_or(u64::MAX));
                    if table.shared || table.table64 || table_elements > MAX_TABLE_ELEMENTS {
                        return Err(Refusal::new(
                            "web.rust-bake-table",
                            "Tables need a declared maximum each, totalling at most 1,048,576 elements",
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    if memories != 1 {
        return Err(memory_refusal());
    }
    Ok(())
}

fn memory_refusal() -> Refusal {
    Refusal::new(
        "web.rust-bake-memory",
        "Expected one private 32-bit memory with a declared maximum of at most 64 MiB",
    )
}

impl Module {
    pub fn compile(bytes: &[u8], _work: &Work) -> Result<Self, Refusal> {
        admit(bytes)?;
        let mut config = wasmi::Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let wasm = wasmi::Module::new(&engine, bytes).map_err(invalid)?;
        #[cfg(debug_assertions)]
        _work.count(1);
        Ok(Self { engine, wasm })
    }

    pub fn batch<'a>(&'a self, _work: &'a Work) -> Batch<'a> {
        Batch {
            module: self,
            last: None,
            first: None,
            #[cfg(debug_assertions)]
            work: _work,
        }
    }
}

struct Instance {
    store: Store<StoreLimits>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    free: TypedFunc<(u32, u32), ()>,
    answer: TypedFunc<(u32, u32, u32), u64>,
    data: u32,
}

fn execution(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "web.rust-bake-execution",
        format!("Bounded evaluation failed: {error}"),
    )
}

fn reply(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "web.rust-bake-reply",
        format!("Expected exactly one plan value: {error}"),
    )
}

impl Instance {
    fn open(module: &Module) -> Result<Self, Refusal> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MAX_MEMORY_BYTES)
            .table_elements(MAX_TABLE_ELEMENTS as usize)
            .memories(1)
            .instances(1)
            .build();
        let mut store = Store::new(&module.engine, limits);
        store.limiter(|limits| limits);
        store.set_fuel(FUEL).map_err(execution)?;
        let instance = Linker::new(&module.engine)
            .instantiate_and_start(&mut store, &module.wasm)
            .map_err(execution)?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| execution("missing memory export"))?;
        let alloc = instance
            .get_typed_func(&store, "alloc")
            .map_err(execution)?;
        let free = instance.get_typed_func(&store, "free").map_err(execution)?;
        let answer = instance
            .get_typed_func(&store, "answer")
            .map_err(execution)?;
        let open = instance
            .get_typed_func::<(), u32>(&store, "open")
            .map_err(execution)?;
        let data = open.call(&mut store, ()).map_err(execution)?;
        Ok(Self {
            store,
            memory,
            alloc,
            free,
            answer,
            data,
        })
    }

    fn evaluate(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        let len = input.len() as u32;
        let offset = self.alloc.call(&mut self.store, len).map_err(execution)?;
        self.memory
            .write(&mut self.store, offset as usize, input)
            .map_err(execution)?;
        let span = self
            .answer
            .call(&mut self.store, (self.data, offset, len))
            .map_err(execution)?;
        let start = span as u32 as usize;
        let size = (span >> 32) as usize;
        let end = start
            .checked_add(size)
            .filter(|_| size <= MAX_VALUE_BYTES)
            .ok_or_else(|| reply("reply span exceeds the value budget"))?;
        let bytes = self
            .memory
            .data(&self.store)
            .get(start..end)
            .ok_or_else(|| reply("reply span is outside linear memory"))?;
        Value::from_bytes(bytes).map_err(|err| reply(format!("{err:?}")))?;
        let bytes = bytes.to_vec();
        self.free
            .call(&mut self.store, (offset, len))
            .map_err(execution)?;
        self.free
            .call(&mut self.store, (start as u32, size as u32))
            .map_err(execution)?;
        Ok(bytes)
    }

    fn replay(&mut self, request: &[u8], fresh: &[u8], source: &str) -> Result<(), Refusal> {
        self.store.set_fuel(FUEL).map_err(execution)?;
        let answer = self.evaluate(request).map_err(|err| err.at(source))?;
        if answer != fresh {
            return Err(Refusal::new(
                "web.rust-bake-history",
                "Fresh and retained instance replies differ",
            )
            .at(source));
        }
        Ok(())
    }
}

struct First {
    source: String,
    input: Vec<u8>,
    answer: Vec<u8>,
}

pub struct Batch<'a> {
    module: &'a Module,
    last: Option<Instance>,
    first: Option<First>,
    #[cfg(debug_assertions)]
    work: &'a Work,
}

impl Batch<'_> {
    pub fn evaluate(&mut self, input: &[u8]) -> Result<Vec<u8>, Refusal> {
        if input.len() > MAX_VALUE_BYTES {
            return Err(reply("input exceeds the value budget"));
        }
        let request = Value::from_bytes(input).map_err(|err| reply(format!("{err:?}")))?;
        let Value::Record(record) = request else {
            return Err(reply("request must be a record"));
        };
        let [name, Value::List(_)] = &*record else {
            return Err(reply("request must carry a name and argument list"));
        };
        let source = name
            .as_str()
            .ok_or_else(|| reply("expected a source name"))?;
        let mut fresh = self.open().map_err(|err| err.at(source))?;
        let answer = fresh.evaluate(input).map_err(|err| err.at(source))?;
        if let Some(mut previous) = self.last.take() {
            previous.replay(input, &answer, source)?;
            if let Some(first) = self.first.take() {
                previous.replay(&first.input, &first.answer, &first.source)?;
            }
        } else {
            self.first = Some(First {
                source: source.into(),
                input: input.into(),
                answer: answer.clone(),
            });
        }
        self.last = Some(fresh);
        Ok(answer)
    }

    fn open(&mut self) -> Result<Instance, Refusal> {
        #[cfg(debug_assertions)]
        {
            self.work.count(2);
        }
        Instance::open(self.module)
    }

    pub fn finish(mut self) -> Result<(), Refusal> {
        if let Some(first) = self.first.take() {
            self.last
                .take()
                .expect("first reply has its instance")
                .replay(&first.input, &first.answer, &first.source)?;
        }
        Ok(())
    }
}
