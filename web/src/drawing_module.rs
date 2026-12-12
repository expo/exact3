//! Verify a drawer's build-only signature and the worker's Wasm ABI.
use crate::drawing_layout::{Layout, SECTION};
use std::collections::BTreeMap;
use wasmparser::{
    DataKind, DataSectionReader, Export, ExternalKind, FuncType, FuncValidatorAllocations, Global,
    Operator, OperatorsReader, Parser, Payload, TypeRef, ValType, ValidPayload, Validator,
};

const PAGE_BYTES: u64 = 65536;
pub(super) struct Module {
    pub bytes: Vec<u8>,
    pub pixels: bool,
}

fn parse_error(error: wasmparser::BinaryReaderError) -> String {
    format!("cannot read drawer module: {error}")
}

pub(super) fn check(bytes: &[u8], pages: u64, layout: &Layout) -> Result<Module, String> {
    if !bytes.starts_with(b"\0asm\x01\0\0\0") {
        return Err("needs a WebAssembly module".into());
    }
    let fixed = || format!("use one fixed memory of {pages} pages as declared in memory_pages");
    let constant = "export draw_layout as a constant function () -> i32";
    let mut memory_found = false;
    let mut types = Vec::new();
    let mut functions = Vec::new();
    let mut globals = Vec::new();
    let mut data_end = 0;
    let mut exports = BTreeMap::<&str, Export<'_>>::new();
    let mut function = 0;
    let mut id = None;
    let mut signature = None;
    let mut validator = Validator::new();
    let mut allocations = FuncValidatorAllocations::default();
    let mut custom_sections = Vec::new();
    let mut end = 8;
    for section in Parser::new(0).parse_all(bytes) {
        let section = section.map_err(parse_error)?;
        let start = end;
        if let Some((_, range)) = section.as_section() {
            end = range.end;
        }
        if let ValidPayload::Func(check, body) = validator.payload(&section).map_err(parse_error)? {
            let mut check = check.into_validator(allocations);
            check.validate(&body).map_err(parse_error)?;
            allocations = check.into_allocations();
        }
        match section {
            Payload::TypeSection(reader) => {
                types = reader
                    .into_iter_err_on_gc_types()
                    .collect::<wasmparser::Result<_>>()
                    .map_err(parse_error)?;
            }
            Payload::ImportSection(imports) => {
                if let Some(import) = imports.into_iter().next() {
                    let import = import.map_err(parse_error)?;
                    if matches!(import.ty, TypeRef::Memory(_)) {
                        return Err(fixed());
                    }
                    return Err(format!(
                        "remove import `{}::{}`; the drawer uses no imports",
                        import.module, import.name
                    ));
                }
            }
            Payload::FunctionSection(reader) => {
                functions = reader
                    .into_iter()
                    .collect::<wasmparser::Result<_>>()
                    .map_err(parse_error)?;
            }
            Payload::MemorySection(memories) if !memory_found && memories.count() == 1 => {
                let memory = memories.into_iter().next().unwrap().map_err(parse_error)?;
                if memory.memory64
                    || memory.shared
                    || memory.page_size_log2.is_some()
                    || memory.initial != pages
                    || memory.maximum != Some(pages)
                {
                    return Err(fixed());
                }
                memory_found = true;
            }
            Payload::MemorySection(_) => return Err(fixed()),
            Payload::GlobalSection(reader) => {
                globals = reader
                    .into_iter()
                    .collect::<wasmparser::Result<_>>()
                    .map_err(parse_error)?;
            }
            Payload::ExportSection(reader) => {
                for item in reader {
                    let item = item.map_err(parse_error)?;
                    exports.insert(item.name, item);
                }
            }
            Payload::StartSection { .. } => {
                return Err(
                    "remove the Wasm start section; initialize the drawer in its drawing function"
                        .into(),
                );
            }
            Payload::CodeSectionEntry(body) => {
                if exports
                    .get("draw_layout")
                    .is_some_and(|item| item.kind == ExternalKind::Func && item.index == function)
                {
                    id = constant_i32(body.get_operators_reader().map_err(parse_error)?)
                        .map_err(parse_error)?;
                }
                function += 1;
            }
            Payload::DataSection(reader) => data_end = active_data_end(reader, &globals)?,
            Payload::CustomSection(section) => {
                custom_sections.push(start..end);
                if section.name() == SECTION && signature.replace(section.data()).is_some() {
                    return Err("module has more than one layout signature".into());
                }
            }
            _ => {}
        }
    }
    if !memory_found {
        return Err(fixed());
    }
    let signature = signature.ok_or(
        "layout signature: call has a checked signature, module has none; rebuild the drawer",
    )?;
    let function_type = |name, params: &[ValType]| {
        let ty: Option<&FuncType> = exports
            .get(name)
            .filter(|item| item.kind == ExternalKind::Func)
            .and_then(|item| functions.get(item.index as usize))
            .and_then(|index| types.get(*index as usize));
        ty.is_some_and(|ty| ty.params() == params && ty.results() == [ValType::I32])
    };
    if !function_type("draw_layout", &[]) {
        return Err(constant.into());
    }
    let pixels = exports.contains_key("draw_rgba");
    if pixels {
        if exports.contains_key("draw_run") {
            return Err("choose one output export, draw_run or draw_rgba".into());
        }
        if !function_type("draw_rgba", &[ValType::I32; 4]) {
            return Err("export draw_rgba as (i32, i32, i32, i32) -> i32".into());
        }
    } else if !function_type("draw_run", &[ValType::I32; 3]) {
        return Err("export draw_run as (i32, i32, i32) -> i32".into());
    }
    if !exports
        .get("memory")
        .is_some_and(|item| item.kind == ExternalKind::Memory && item.index == 0)
    {
        return Err("export the fixed memory as memory".into());
    }
    let heap =
        "export __heap_base as an immutable i32 global at a positive address aligned to 8 bytes";
    let base = exports
        .get("__heap_base")
        .filter(|item| item.kind == ExternalKind::Global)
        .and_then(|item| globals.get(item.index as usize))
        .filter(|global| {
            global.ty.content_type == ValType::I32 && !global.ty.mutable && !global.ty.shared
        })
        .ok_or(heap)?;
    let base = constant_i32(base.init_expr.get_operators_reader())
        .map_err(parse_error)?
        .filter(|base| *base >= 8 && base % 8 == 0)
        .ok_or(heap)? as u64;
    if base < data_end {
        return Err(format!(
            "__heap_base at byte {base} is below the active data end at byte {data_end}; move the heap base to or beyond the end of initialized data"
        ));
    }
    let available = (pages * PAGE_BYTES).saturating_sub(base);
    let needed = layout.fixed_input_bytes() as u64 + if pixels { 4 } else { 120 };
    if available < needed {
        return Err(format!(
            "the drawer needs {needed} bytes for one call, {available} available after __heap_base; increase the fixed memory or lower the heap base"
        ));
    }
    layout.verify(signature, id.ok_or(constant)? as u32)?;
    let custom_bytes: usize = custom_sections.iter().map(|section| section.len()).sum();
    let mut served = Vec::with_capacity(bytes.len() - custom_bytes);
    let mut start = 0;
    for section in custom_sections {
        served.extend_from_slice(&bytes[start..section.start]);
        start = section.end;
    }
    served.extend_from_slice(&bytes[start..]);
    Ok(Module {
        bytes: served,
        pixels,
    })
}

fn active_data_end(reader: DataSectionReader<'_>, globals: &[Global<'_>]) -> Result<u64, String> {
    let mut values = Vec::with_capacity(globals.len());
    for global in globals {
        let value = if global.ty.content_type == ValType::I32 && !global.ty.mutable {
            i32_initializer(global.init_expr.get_operators_reader(), &values)
                .map_err(parse_error)?
        } else {
            None
        };
        values.push(value);
    }
    let mut end = 0;
    for segment in reader {
        let segment = segment.map_err(parse_error)?;
        if let DataKind::Active { offset_expr, .. } = segment.kind {
            let offset = i32_initializer(offset_expr.get_operators_reader(), &values)
                .map_err(parse_error)?
                .ok_or("use a statically known i32 offset for each active data segment")?;
            end = end.max(u64::from(offset as u32) + segment.data.len() as u64);
        }
    }
    Ok(end)
}

fn i32_initializer(
    mut ops: OperatorsReader<'_>,
    globals: &[Option<i32>],
) -> wasmparser::Result<Option<i32>> {
    // The Wasm validator has checked operand types, stack depth and the final end.
    let mut stack = Vec::new();
    loop {
        let value = match ops.read()? {
            Operator::I32Const { value } => value,
            Operator::GlobalGet { global_index } => match globals[global_index as usize] {
                Some(value) => value,
                None => return Ok(None),
            },
            op @ (Operator::I32Add | Operator::I32Sub | Operator::I32Mul) => {
                let right: i32 = stack.pop().unwrap();
                let left: i32 = stack.pop().unwrap();
                match op {
                    Operator::I32Add => left.wrapping_add(right),
                    Operator::I32Sub => left.wrapping_sub(right),
                    _ => left.wrapping_mul(right),
                }
            }
            Operator::End => return Ok(stack.pop()),
            _ => return Ok(None),
        };
        stack.push(value);
    }
}

fn constant_i32(mut ops: OperatorsReader<'_>) -> wasmparser::Result<Option<i32>> {
    if let Operator::I32Const { value } = ops.read()? {
        if matches!(ops.read()?, Operator::End) && ops.eof() {
            return Ok(Some(value));
        }
    }
    Ok(None)
}
