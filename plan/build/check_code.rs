//! Generates `Plan::check_code` for bytecode framing and index-operand validation.

use std::fmt::Write as _;

pub(super) fn write_check_code(
    w: &mut String,
    all_enums: &[(String, Vec<String>)],
    table_names: &[&str],
) {
    let _ = writeln!(w, "    /// Walk one code range: every byte is an opcode with well-framed operands, every index operand resolves, and the range ends with `Return`.");
    let _ = writeln!(
        w,
        "    pub fn check_code(&self, c: Code) -> Result<(), CodeError> {{ self.check_code_admitted::<{{ table_id::ALL_MASK }}>(c) }}"
    );
    let _ = writeln!(
        w,
        "    fn check_code_admitted<const ADMITTED: u128>(&self, c: Code) -> Result<(), CodeError> {{"
    );
    let _ = writeln!(
        w,
        "        let end = c.offset.checked_add(c.len).ok_or(CodeError::Truncated {{ pc: 0 }})?;"
    );
    let _ = writeln!(
        w,
        "        let bytes = self.code.get(c.offset as usize..end as usize).ok_or(CodeError::Truncated {{ pc: 0 }})?;"
    );
    let _ = writeln!(
        w,
        "        if bytes.is_empty() {{ return Err(CodeError::Empty); }}"
    );
    let _ = writeln!(
        w,
        "        let mut r = Reader::new(bytes); let mut last = None;"
    );
    let _ = writeln!(w, "        let mut boundaries: Vec<usize> = Vec::new(); let mut jumps: Vec<(usize, u32)> = Vec::new(); let mut bodies: Vec<(usize, usize)> = Vec::new();");
    let _ = writeln!(w, "        while !r.is_empty() {{");
    let _ = writeln!(w, "            let pc = r.position(); boundaries.push(pc); let b = r.u8().map_err(|_| CodeError::Truncated {{ pc }})?;");
    let _ = writeln!(w, "            let op = Opcode::from_wire(b).ok_or(CodeError::UnknownOpcode {{ pc, byte: b }})?;");
    let _ = writeln!(
        w,
        "            for operand in op.operands() {{ match operand {{"
    );
    let _ = writeln!(
        w,
        "                Operand::U8 => {{ r.u8().map_err(|_| CodeError::Truncated {{ pc }})?; }}"
    );
    let _ = writeln!(w, "                Operand::U16 => {{ r.u16().map_err(|_| CodeError::Truncated {{ pc }})?; }}");
    let _ = writeln!(w, "                Operand::U32 => {{ let v = r.u32().map_err(|_| CodeError::Truncated {{ pc }})?; if matches!(op, Opcode::Jump | Opcode::JumpIfFalse | Opcode::JumpIfNone | Opcode::Map | Opcode::Filter) {{ jumps.push((pc, v)); }} if matches!(op, Opcode::Map | Opcode::Filter) {{ bodies.push((pc, v as usize)); }} }}");
    let _ = writeln!(w, "                Operand::F64 => {{ let v = r.f64().map_err(|_| CodeError::Truncated {{ pc }})?; if !v.is_finite() {{ return Err(CodeError::NonFinite {{ pc }}); }} }}");
    let _ = writeln!(w, "                Operand::Str => {{ let v = r.u32().map_err(|_| CodeError::Truncated {{ pc }})?; if v as usize >= self.strings.len() {{ return Err(CodeError::BadIndex {{ pc, table: \"strings\", index: v }}); }} }}");
    let _ = writeln!(w, "                Operand::Enum(name) => {{ let v = r.u8().map_err(|_| CodeError::Truncated {{ pc }})?; let ok = match *name {{");
    for (name, _) in all_enums {
        let _ = writeln!(
            w,
            "                    \"{name}\" => {name}::from_wire(v).is_some(),"
        );
    }
    let _ = writeln!(w, "                    _ => false }}; if !ok {{ return Err(CodeError::BadEnum {{ pc, name, value: v }}); }} }}");
    let _ = writeln!(w, "                Operand::Idx(table) => {{ let v = r.u32().map_err(|_| CodeError::Truncated {{ pc }})?; let len = match *table {{");
    for name in table_names {
        let _ = writeln!(w, "                    \"{name}\" => self.{name}.len(),");
    }
    let _ = writeln!(w, "                    _ => 0 }}; if v as usize >= len {{ return Err(CodeError::BadIndex {{ pc, table, index: v }}); }}");
    let _ = writeln!(w, "                    if op.requires_pages() && ((ADMITTED & table_id::PAGINATED_MASK) == 0 || self.pagination(ResourcesId(v)).is_none()) {{ return Err(CodeError::BadIndex {{ pc, table: \"resource_pages\", index: v }}); }} }}");
    let _ = writeln!(w, "            }} }}");
    let _ = writeln!(w, "            last = Some(op);");
    let _ = writeln!(w, "        }}");
    let _ = writeln!(
        w,
        "        if last != Some(Opcode::Return) {{ return Err(CodeError::NoReturn); }}"
    );
    let _ = writeln!(w, "        // Control flow is forward-only and instruction-aligned, so a body always terminates; a callback body repeats once per item of a list (LLP 1017.003 D5).");
    let _ = writeln!(w, "        boundaries.push(bytes.len());");
    let _ = writeln!(w, "        for &(pc, target) in &jumps {{ let t = target as usize; if t <= pc || boundaries.binary_search(&t).is_err() {{ return Err(CodeError::BadJump {{ pc, target }}); }} }}");
    // @ref LLP 1017.003 D5: a `Map`/`Filter` callback body runs from its
    // opcode to its end once per item. No jump leaves a body, none lands
    // inside one from outside (its end is fine: a branch around it), and
    // bodies nest, so each run ends at its end.
    let _ = writeln!(w, "        for &(b, end) in &bodies {{ for &(pc, target) in &jumps {{ let t = target as usize; let inside = b < pc && pc < end; if (inside && t > end) || (!inside && b < t && t < end) {{ return Err(CodeError::BadJump {{ pc, target }}); }} }} }}");
    let _ = writeln!(w, "        Ok(())");
    let _ = writeln!(w, "    }}");
}
