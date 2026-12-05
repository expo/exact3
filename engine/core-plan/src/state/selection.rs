use exact_plan::{Opcode, Plan};

pub fn direct(body: &[u8], load: Opcode) -> Option<u32> {
    let [op, a, b, c, d, ret] = *body else {
        return None;
    };
    (op == load as u8 && ret == Opcode::Return as u8).then(|| u32::from_le_bytes([a, b, c, d]))
}

/// Whether a plan needs a session; `opcodes` is the links' admitted opcode names.
pub fn needs_session(p: &Plan, usage: &crate::Counts, opcodes: fn(&str) -> bool) -> bool {
    !p.regions.is_empty()
        || !p.component_defs.is_empty()
        || !p.slots.is_empty()
        || !p.resources.is_empty()
        || !p.actions.is_empty()
        || !p.derives.is_empty()
        || !p.timers.is_empty()
        || usage.keys().any(|key| match key.split_once('.') {
            Some(("prop", name)) => name != "text",
            Some(("opcode", name)) => !matches!(name, "Str" | "Number" | "Return") && opcodes(name),
            _ => false,
        })
}
