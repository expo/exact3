//! Generates `Plan::structure()` (theme-value-erased canonical bytes for both
//! root-only and PIC plans, `LLP 1121` stage 4 / `LLP 1229.003` D1.3).

use super::{parse_codec, Codec, Schema};
use std::fmt::Write as _;

pub(super) fn write_structure(w: &mut String, schema: &Schema) {
    let opt_headers = &schema.header[1..];
    let _ = writeln!(
        w,
        "    /// The plan's structure (LLP 1121 stage 4): its canonical bytes without"
    );
    let _ = writeln!(
        w,
        "    /// token and role-override values; profile colours stay because hosts"
    );
    let _ = writeln!(
        w,
        "    /// take them at boot. Strings are sorted and references remapped, so"
    );
    let _ = writeln!(
        w,
        "    /// values cannot reorder strings the app pass interns after them."
    );
    let _ = writeln!(
        w,
        "    /// A dev loop compares structures to send value-only edits as batches."
    );
    let _ = writeln!(w, "    pub fn structure(&self) -> Vec<u8> {{");
    let _ = writeln!(w, "        let is_pic = !self.pic_defs.is_empty();");
    let _ = writeln!(
        w,
        "        let design = |r: &ThemeRow| !self.str(r.value).contains(\"(--\");"
    );
    let _ = writeln!(
        w,
        "        let mut values = vec![false; self.strings.len()];"
    );
    let _ = writeln!(
        w,
        "        for r in &self.theme {{ if design(r) {{ values[r.value.0 as usize] = true; }} }}"
    );
    let _ = writeln!(w, "        for r in &self.theme_slices {{ if !self.str(r.value).contains(\"(--\") {{ values[r.value.0 as usize] = true; }} }}");
    let _ = writeln!(
        w,
        "        for r in &self.def_imports {{ if r.kind == ImportKind::Str {{ if let Some(slot) = values.get_mut(r.target as usize) {{ *slot = false; }} }} }}"
    );
    for t in &schema.tables {
        for f in &t.fields {
            let limit = if t.scope == "def_sliced" {
                format!("let _lim = if is_pic {{ self.pic_defs[0].{}_end as usize }} else {{ self.{}.len() }};", t.name, t.name)
            } else {
                format!("let _lim = self.{}.len();", t.name)
            };
            match parse_codec(&f.codec) {
                Codec::Str
                    if !(f.name == "value" && (t.name == "theme" || t.name == "theme_slices")) =>
                {
                    let _ = writeln!(
                        w,
                        "        {{ {limit} for r in self.{}.iter().take(_lim) {{ if let Some(slot) = values.get_mut(r.{}.0 as usize) {{ *slot = false; }} }} }}",
                        t.name, f.name
                    );
                }
                Codec::OptStr => {
                    let _ = writeln!(
                        w,
                        "        {{ {limit} for r in self.{}.iter().take(_lim) {{ if let Some(s) = r.{} {{ if let Some(slot) = values.get_mut(s.0 as usize) {{ *slot = false; }} }} }} }}",
                        t.name, f.name
                    );
                }
                _ => {}
            }
        }
    }
    let _ = writeln!(w, "        for r in &self.theme {{ if !design(r) {{ values[r.value.0 as usize] = false; }} }}");
    // And every string the root bytecode names (def_id == 0 only; def_id >= 1 uses def_imports(Str)).
    w.push_str(
        r#"        let root_code_end = if is_pic {
            (self.pic_defs[0].code_end as usize).min(self.code.len())
        } else {
            self.code.len()
        };
        let mut r = Reader::new(&self.code[..root_code_end]);
        let mut whole = true;
        let mut code_strings = Vec::new();
        'code: while !r.is_empty() {
            let Some(op) = r.u8().ok().and_then(Opcode::from_wire) else {
                whole = false;
                break;
            };
            for operand in op.operands() {
                let at = r.position();
                let ok = match operand {
                    Operand::U8 | Operand::Enum(_) => r.u8().is_ok(),
                    Operand::U16 => r.u16().is_ok(),
                    Operand::U32 | Operand::Idx(_) => r.u32().is_ok(),
                    Operand::F64 => r.f64().is_ok(),
                    Operand::Str => match r.u32() {
                        Ok(v) => match values.get_mut(v as usize) {
                            Some(value) => {
                                *value = false;
                                code_strings.push((at, v as usize));
                                true
                            }
                            None => false,
                        },
                        Err(_) => false,
                    },
                };
                if !ok {
                    whole = false;
                    break 'code;
                }
            }
        }
"#,
    );
    let _ = writeln!(
        w,
        "        if !whole {{ values.iter_mut().for_each(|v| *v = false); }}"
    );
    let _ = writeln!(w, "        let mut w = Writer::default();");
    let _ = writeln!(w, "        w.bytes(MAGIC); w.u32(FORMAT_VERSION); w.u64(FORMAT_DIGEST); w.u64(self.kernel_schema_digest);");
    let _ = writeln!(w, "        w.string(&self.app_id);");
    let _ = writeln!(w, "        let (req_tables, req_opcodes, req_stdlib, req_kernel_ext, has_ext) = self.compute_ext_features();");
    let _ = writeln!(
        w,
        "        let mut header_mask = if has_ext {{ HEADER_EXT_FEATURES }} else {{ 0u8 }};"
    );
    for (bit, f) in opt_headers.iter().enumerate() {
        let mask = 1u8 << bit;
        if f.codec == "string" {
            let _ = writeln!(
                w,
                "        if !self.{}.is_empty() {{ header_mask |= {mask:#04x}u8; }}",
                f.name
            );
        } else {
            let _ = writeln!(
                w,
                "        if self.{}.is_some() {{ header_mask |= {mask:#04x}u8; }}",
                f.name
            );
        }
    }
    let _ = writeln!(w, "        w.u8(header_mask);");
    for f in opt_headers {
        if f.codec == "string" {
            let _ = writeln!(
                w,
                "        if !self.{}.is_empty() {{ w.string(&self.{}); }}",
                f.name, f.name
            );
        } else {
            let _ = writeln!(
                w,
                "        if let Some(v) = self.{} {{ w.u32(v.0); }}",
                f.name
            );
        }
    }
    let _ = writeln!(w, "        if has_ext {{ Self::write_ext_features(&mut w, req_tables, req_opcodes, req_stdlib, req_kernel_ext); }}");
    let _ = writeln!(w, "        let mut ids = vec![0u32; self.strings.len()];");
    w.push_str(
        r#"        let mut strings: Vec<_> = self.strings.iter().enumerate()
            .filter(|(i, _)| !values[*i]).collect();
        if whole {
            strings.sort_unstable_by(|(_, a), (_, b)| a.cmp(b));
        }
        for (rank, (id, _)) in strings.iter().enumerate() {
            ids[*id] = rank as u32;
        }
        let mut code = self.code.to_vec();
        if whole {
            for (at, id) in code_strings {
                code[at..at + 4].copy_from_slice(&ids[id].to_le_bytes());
            }
        }
        let pool_mask = (!strings.is_empty() as u8)
            | ((!code.is_empty() as u8) << 1)
            | ((!self.data.is_empty() as u8) << 2);
        w.u8(pool_mask);
        if !strings.is_empty() {
            w.u32(strings.len() as u32);
            for (_, text) in &strings {
                w.string(text);
            }
        }
        if !code.is_empty() {
            w.u32(code.len() as u32);
            w.bytes(&code);
        }
        if !self.data.is_empty() {
            w.u32(self.data.len() as u32);
            w.bytes(&self.data);
        }
"#,
    );
    let _ = writeln!(w, "        let mut table_count = 0u8;");
    for t in &schema.tables {
        let _ = writeln!(
            w,
            "        if !self.{}.is_empty() {{ table_count += 1; }}",
            t.name
        );
    }
    let _ = writeln!(w, "        w.u8(table_count);");
    for (i, t) in schema.tables.iter().enumerate() {
        let _ = writeln!(
            w,
            "        if !self.{}.is_empty() {{ w.u32((({i}u32) << 24) | (self.{}.len() as u32)); }}",
            t.name, t.name
        );
    }
    for t in &schema.tables {
        let _ = writeln!(w, "        if !self.{}.is_empty() {{", t.name);
        let root_lim = if t.scope == "def_sliced" {
            format!("let _root_lim = if is_pic {{ self.pic_defs[0].{}_end as usize }} else {{ self.{}.len() }};", t.name, t.name)
        } else {
            format!("let _root_lim = self.{}.len();", t.name)
        };
        let _ = writeln!(w, "        {root_lim}");
        let _ = writeln!(
            w,
            "        for (_row_i, r) in self.{}.iter().enumerate() {{",
            t.name
        );
        for f in &t.fields {
            if f.name == "value" && t.name == "theme" {
                let _ = writeln!(w, "            if self.str(r.value).contains(\"(--\") {{ w.string(self.str(r.value)); }}");
                continue;
            }
            if f.name == "value" && t.name == "theme_slices" {
                let _ = writeln!(
                    w,
                    "            if self.str(r.value).contains(\"(--\") {{ w.string(self.str(r.value)); }}"
                );
                continue;
            }
            if t.name == "def_imports" && f.name == "target" {
                let _ = writeln!(
                    w,
                    "            w.u32(if r.kind == ImportKind::Str {{ ids[r.target as usize] }} else {{ r.target }});"
                );
                continue;
            }
            let stmt = match parse_codec(&f.codec) {
                Codec::U8 => format!("w.u8(r.{});", f.name),
                Codec::U16 => format!("w.u16(r.{});", f.name),
                Codec::U32 => format!("w.u32(r.{});", f.name),
                Codec::I32 => format!("w.i32(r.{});", f.name),
                Codec::U64 => format!("w.u64(r.{});", f.name),
                Codec::F64 => format!("w.f64(r.{});", f.name),
                Codec::Bool => format!("w.u8(r.{} as u8);", f.name),
                Codec::Str if t.scope == "def_sliced" => format!(
                    "w.u32(if _row_i < _root_lim {{ ids[r.{}.0 as usize] }} else {{ r.{}.0 }});",
                    f.name, f.name
                ),
                Codec::Str => format!("w.u32(ids[r.{}.0 as usize]);", f.name),
                Codec::OptStr if t.scope == "def_sliced" => format!(
                    "w.u32(r.{}.map_or(u32::MAX, |v| if _row_i < _root_lim {{ ids[v.0 as usize] }} else {{ v.0 }}));",
                    f.name
                ),
                Codec::OptStr => format!(
                    "w.u32(r.{}.map_or(u32::MAX, |v| ids[v.0 as usize]));",
                    f.name
                ),
                Codec::Enum(_) => format!("w.u8(r.{} as u8);", f.name),
                Codec::Idx(_) => format!("w.u32(r.{}.0);", f.name),
                Codec::Opt(_) => format!("w.u32(r.{}.map_or(u32::MAX, |v| v.0));", f.name),
                Codec::Range(_) => format!("w.u32(r.{f}.start); w.u32(r.{f}.len);", f = f.name),
                Codec::Code | Codec::Bytes => {
                    format!("w.u32(r.{f}.offset); w.u32(r.{f}.len);", f = f.name)
                }
            };
            let _ = writeln!(w, "            {stmt}");
        }
        let _ = writeln!(w, "        }}");
        let _ = writeln!(w, "        }}");
    }
    let _ = writeln!(w, "        w.into_vec()");
    let _ = writeln!(w, "    }}");
}
