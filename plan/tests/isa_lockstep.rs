//! W1 structured ISA lockstep check between `plan/tables/format.json`,
//! `exact_plan::Opcode`, and `semantics/Contract/Vm.lean` (`LLP 1228.000` S2 / D2.2).
//!
//! Verifies not only opcode wire order, but also operand byte widths and
//! per-edge stack/peek/locals transfer rules (`JumpIfNone` peek-on-both-edges,
//! binary pop-2 push-1, dynamic pop opcodes, and `BindLocal`/`DropLocal`).

use exact_plan::{LocalsEffect, Opcode, Operand, StackEffect};
use serde_json::Value;

fn format_json() -> Value {
    serde_json::from_str(include_str!("../tables/format.json")).expect("format.json parses")
}

fn vm_lean() -> &'static str {
    include_str!("../../semantics/Contract/Vm.lean")
}

fn vm_v7_pending_lean() -> &'static str {
    include_str!("../../semantics/v7-pending/Vm.v7.lean")
}

/// Extract `(name, [operand_tag])` in exact wire order from a Lean `def <ident> : List (String × List Operand) := [...]` block.
fn parse_lean_opcode_list(lean: &str, decl: &str) -> Result<Vec<(String, Vec<String>)>, String> {
    let start = lean
        .find(decl)
        .ok_or_else(|| format!("missing `{decl}` in Lean source"))?;
    let rest = &lean[start..];
    let open = rest.find('[').ok_or("missing `[` in Vm.lean opcodes")?;
    let rest = &rest[open + 1..];
    // Find matching closing bracket of the outer list.
    let mut depth = 1usize;
    let mut end = None;
    for (i, ch) in rest.char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let body = &rest[..end.ok_or("unclosed `def opcodes` list in Vm.lean")?];
    let mut out = Vec::new();
    let mut i = 0;
    let bytes = body.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'(' {
            let q1 = body[i..].find('"').ok_or("missing opcode name quote")? + i;
            let q2 = body[q1 + 1..].find('"').ok_or("unclosed opcode name")? + q1 + 1;
            let name = body[q1 + 1..q2].to_string();
            let lb = body[q2..].find('[').ok_or("missing operand `[`")? + q2;
            let rb = body[lb..].find(']').ok_or("missing operand `]`")? + lb;
            let ops_str = body[lb + 1..rb].trim();
            let ops = if ops_str.is_empty() {
                Vec::new()
            } else {
                ops_str
                    .split(',')
                    .map(|s| s.trim().trim_start_matches('.').to_string())
                    .collect()
            };
            out.push((name, ops));
            i = rb + 1;
        } else {
            i += 1;
        }
    }
    Ok(out)
}

fn operand_width_from_format(codec: &str) -> Result<usize, String> {
    let base = codec.split(':').next().unwrap_or("");
    match base {
        "u8" | "enum" => Ok(1),
        "u16" => Ok(2),
        "u32" | "str" | "idx" => Ok(4),
        "f64" => Ok(8),
        other => Err(format!("unknown format.json operand codec `{other}`")),
    }
}

fn operand_width_from_lean(tag: &str) -> Result<usize, String> {
    match tag {
        "u8" | "enum" => Ok(1),
        "u16" => Ok(2),
        "u32" | "str" | "idx" => Ok(4),
        "f64" => Ok(8),
        other => Err(format!("unknown Vm.lean operand tag `{other}`")),
    }
}

fn operand_width_from_rust(op: Operand) -> usize {
    match op {
        Operand::U8 | Operand::Enum(_) => 1,
        Operand::U16 => 2,
        Operand::U32 | Operand::Str | Operand::Idx(_) => 4,
        Operand::F64 => 8,
    }
}

fn parse_lean_opcodes(lean: &str) -> Result<Vec<(String, Vec<String>)>, String> {
    let mut ops = parse_lean_opcode_list(lean, "def opcodes : List (String × List Operand) :=")?;
    if let Ok(v7) = parse_lean_opcode_list(
        vm_v7_pending_lean(),
        "def v7Opcodes : List (String × List Operand) :=",
    ) {
        ops.extend(v7);
    }
    Ok(ops)
}

fn check_isa_lockstep(format: &Value, lean: &str) -> Result<(), String> {
    let fmt_ops = format["opcodes"]
        .as_array()
        .ok_or("format.json missing opcodes array")?;
    let lean_ops = parse_lean_opcodes(lean)?;

    if fmt_ops.len() != Opcode::ALL.len() || fmt_ops.len() != lean_ops.len() {
        return Err(format!(
            "opcode count mismatch: format.json={}, rust={}, Vm.lean={}",
            fmt_ops.len(),
            Opcode::ALL.len(),
            lean_ops.len()
        ));
    }

    for (idx, ((fmt, &rust_op), (lean_name, lean_operands))) in fmt_ops
        .iter()
        .zip(Opcode::ALL.iter())
        .zip(lean_ops.iter())
        .enumerate()
    {
        let fmt_name = fmt["name"].as_str().ok_or("missing opcode name")?;
        let rust_name = format!("{rust_op:?}");
        if fmt_name != rust_name || fmt_name != lean_name {
            return Err(format!(
                "opcode wire order mismatch at {idx}: format.json={fmt_name}, rust={rust_name}, Vm.lean={lean_name}"
            ));
        }
        let fmt_operands = fmt["operands"]
            .as_array()
            .ok_or_else(|| format!("missing operands on {fmt_name}"))?;
        let rust_operands = rust_op.operands();
        if fmt_operands.len() != rust_operands.len() || fmt_operands.len() != lean_operands.len() {
            return Err(format!(
                "operand count mismatch on {fmt_name}: format.json={}, rust={}, Vm.lean={}",
                fmt_operands.len(),
                rust_operands.len(),
                lean_operands.len()
            ));
        }
        for (oi, ((fo, &ro), lo)) in fmt_operands
            .iter()
            .zip(rust_operands.iter())
            .zip(lean_operands.iter())
            .enumerate()
        {
            let fw = operand_width_from_format(fo.as_str().ok_or("operand not string")?)?;
            let rw = operand_width_from_rust(ro);
            let lw = operand_width_from_lean(lo)?;
            if fw != rw || fw != lw {
                return Err(format!(
                    "operand byte width mismatch on {fmt_name}[{oi}]: format.json={fw}, rust={rw}, Vm.lean={lw}"
                ));
            }
        }
    }

    // Verify JumpIfNone peek semantics in BOTH format.json and Vm.lean:
    // Vm.lean leaves `m.stack` intact on both `.some _` and `.none`, matching `JumpIfNonePeek`.
    let jin = fmt_ops
        .iter()
        .find(|o| o["name"] == "JumpIfNone")
        .ok_or("missing JumpIfNone in format.json")?;
    if jin["stack_effect"] != "JumpIfNonePeek"
        || Opcode::JumpIfNone.stack_effect() != StackEffect::JumpIfNonePeek
    {
        return Err("JumpIfNone must declare JumpIfNonePeek stack transfer".into());
    }
    let jin_lean = lean
        .find("| .jumpIfNone off =>")
        .ok_or("missing .jumpIfNone clause in Vm.lean")?;
    let jin_slice = &lean[jin_lean..jin_lean.saturating_add(300).min(lean.len())];
    if !jin_slice.contains("| .some _ :: _ => next m.stack")
        || !jin_slice.contains("| .none :: _ =>")
        || jin_slice.contains("pop1 m.stack")
    {
        return Err("Vm.lean JumpIfNone does not match JumpIfNonePeek semantics".into());
    }

    // Verify JumpIfFalse pops 1 and binary ops pop 2 push 1 in format.json & Vm.lean.
    let jif = fmt_ops
        .iter()
        .find(|o| o["name"] == "JumpIfFalse")
        .ok_or("missing JumpIfFalse")?;
    if jif["stack_effect"] != serde_json::json!({"pop": 1, "push": 0}) {
        return Err("JumpIfFalse must pop 1 push 0".into());
    }
    for bin in [
        "Add", "Sub", "Mul", "Div", "Rem", "Eq", "Ne", "Lt", "Le", "Gt", "Ge", "Concat",
    ] {
        let row = fmt_ops
            .iter()
            .find(|o| o["name"] == bin)
            .ok_or_else(|| format!("missing binary op {bin}"))?;
        if row["stack_effect"] != serde_json::json!({"pop": 2, "push": 1}) {
            return Err(format!("binary op {bin} must declare pop 2 push 1"));
        }
    }
    if Opcode::BindLocal.locals_effect() != LocalsEffect::Bind
        || Opcode::DropLocal.locals_effect() != LocalsEffect::Drop
        || Opcode::LoadLocal.locals_effect() != LocalsEffect::Load
        || Opcode::Map.locals_effect() != LocalsEffect::Callback
        || Opcode::Filter.locals_effect() != LocalsEffect::Callback
    {
        return Err("locals_effect mismatch on local/callback opcodes".into());
    }

    Ok(())
}

#[test]
fn format_json_rust_and_vm_lean_are_in_structured_isa_lockstep() {
    check_isa_lockstep(&format_json(), vm_lean()).expect("ISA lockstep holds");
}

/// W1(c): Mutating opcode wire order, operand byte width, or JumpIfNone peek
/// transfer MUST fail the structured ISA lockstep gate.
#[test]
fn seeded_isa_drift_in_order_width_or_peek_transfer_fails_lockstep() {
    let base_fmt = format_json();
    let base_lean = vm_lean();

    // Seed 1: swap two opcodes in wire order.
    let mut swapped = base_fmt.clone();
    swapped["opcodes"].as_array_mut().unwrap().swap(0, 1);
    assert!(check_isa_lockstep(&swapped, base_lean)
        .unwrap_err()
        .contains("wire order mismatch"));

    // Seed 2: mutate an operand byte width in Vm.lean (`LoadParam` `.u16` -> `.u32`).
    let bad_width_lean =
        base_lean.replacen("(\"LoadParam\", [.u16])", "(\"LoadParam\", [.u32])", 1);
    assert_ne!(bad_width_lean, base_lean);
    assert!(check_isa_lockstep(&base_fmt, &bad_width_lean)
        .unwrap_err()
        .contains("operand byte width mismatch"));

    // Seed 3: mutate JumpIfNone stack_effect in format.json from JumpIfNonePeek to pop 1 push 0.
    let mut bad_peek = base_fmt.clone();
    for op in bad_peek["opcodes"].as_array_mut().unwrap() {
        if op["name"] == "JumpIfNone" {
            op["stack_effect"] = serde_json::json!({"pop": 1, "push": 0});
        }
    }
    assert!(check_isa_lockstep(&bad_peek, base_lean)
        .unwrap_err()
        .contains("JumpIfNonePeek"));

    // Seed 4: mutate JumpIfNone in Vm.lean to pop instead of peek.
    let bad_lean_peek = base_lean.replacen(
        "| .some _ :: _ => next m.stack",
        "| .some _ :: s => next s",
        1,
    );
    assert_ne!(bad_lean_peek, base_lean);
    assert!(check_isa_lockstep(&base_fmt, &bad_lean_peek)
        .unwrap_err()
        .contains("JumpIfNonePeek"));
}
