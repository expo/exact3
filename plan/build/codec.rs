//! Generates `table_id`, `Plan::populated_tables_mask`, Format-7 `Plan::decode*`
//! (with `EXT_FEATURES` subset negotiation and kernel-digest verification),
//! `Plan::validate*`, `Plan::check_code`, and `ComponentPlanLink` from
//! `tables/format.json` (`LLP 1228.000` D1 / D3.1, `LLP 1229.003` D1 / D2).

use super::{icon_path, parse_codec, pascal, row_width, Codec, Schema, LENT_TABLES};
use std::collections::BTreeSet;
use std::fmt::Write as _;

pub(super) fn write_table_ids(w: &mut String, schema: &Schema, table_digests: &[u64]) {
    assert!(
        schema.tables.len() <= 128,
        "format: at most 128 tables fit in the Format-7 7-bit table_id and u128 admitted mask"
    );
    let mut base_mask: u128 = 0;
    let mut comp_mask: u128 = 0;
    let mut core_mask: u128 = 0;
    let mut opt_mask: u128 = 0;
    let _ = writeln!(
        w,
        "/// Maximum rows a single Format-7 table directory entry can encode (24-bit count, LLP 1228.000 D1)."
    );
    let _ = writeln!(w, "pub const MAX_TABLE_ROWS: u32 = 0x00ff_ffff;");
    let _ = writeln!(
        w,
        "/// Canonical table IDs (`0..table_id::COUNT`, strictly `< 128`), link masks, and per-table ABI digests generated from `format.json` (`P15`, `LLP 1229.003` D1)."
    );
    let _ = writeln!(w, "pub mod table_id {{");
    let _ = writeln!(
        w,
        "    /// Total number of declared plan tables.\n    pub const COUNT: usize = {};",
        schema.tables.len()
    );
    for (i, t) in schema.tables.iter().enumerate() {
        let upper = t.name.to_ascii_uppercase();
        let _ = writeln!(
            w,
            "    /// Table ID for `{}`.\n    pub const {upper}: u8 = {i};",
            t.name
        );
        let bit = 1u128 << i;
        if t.link_group == "component" {
            comp_mask |= bit;
        } else {
            base_mask |= bit;
        }
        if t.abi == "optional" {
            opt_mask |= bit;
        } else {
            core_mask |= bit;
        }
    }
    let all_mask = base_mask | comp_mask;
    let _ = writeln!(
        w,
        "    /// Mask admitting every non-component table (`link_group == \"base\"`).\n    pub const BASE_MASK: u128 = {base_mask:#034x};"
    );
    let _ = writeln!(
        w,
        "    /// Mask admitting every component-linked table (`link_group == \"component\"`).\n    pub const COMPONENT_MASK: u128 = {comp_mask:#034x};"
    );
    let _ = writeln!(
        w,
        "    /// Mask admitting every core-ABI table (`abi == \"core\"`).\n    pub const CORE_MASK: u128 = {core_mask:#034x};"
    );
    let _ = writeln!(
        w,
        "    /// Mask admitting every optional-ABI table (`abi == \"optional\"`).\n    pub const OPTIONAL_MASK: u128 = {opt_mask:#034x};"
    );
    let _ = writeln!(
        w,
        "    /// Mask admitting every declared plan table.\n    pub const ALL_MASK: u128 = {all_mask:#034x};"
    );
    let _ = writeln!(
        w,
        "    /// Static name of a declared table id, or `\"unknown\"`."
    );
    let _ = writeln!(w, "    pub const fn name(id: u8) -> &'static str {{");
    let _ = writeln!(w, "        match id {{");
    for (i, t) in schema.tables.iter().enumerate() {
        let _ = writeln!(w, "            {i} => \"{}\",", t.name);
    }
    let _ = writeln!(w, "            _ => \"unknown\",");
    let _ = writeln!(w, "        }}");
    let _ = writeln!(w, "    }}");
    let _ = writeln!(
        w,
        "    /// Per-table schema digest for optional-table negotiation in `EXT_FEATURES` (`LLP 1229.003` D1.1)."
    );
    let _ = writeln!(w, "    pub const fn table_digest(id: u8) -> u64 {{");
    let _ = writeln!(w, "        match id {{");
    for (i, &dig) in table_digests.iter().enumerate() {
        let _ = writeln!(w, "            {i} => {dig:#018x},");
    }
    let _ = writeln!(w, "            _ => 0,");
    let _ = writeln!(w, "        }}");
    let _ = writeln!(w, "    }}");
    let _ = writeln!(w, "}}");
    let _ = writeln!(w);
}

pub(super) fn write_decode_and_validate(
    w: &mut String,
    schema: &Schema,
    all_enums: &[(String, Vec<String>)],
) {
    let opt_headers = &schema.header[1..];
    // Bits 0..opt_headers.len() are optional headers; bit 6 (0x40) is EXT_FEATURES; bit 7 (0x80) is reserved 0.
    let opt_header_mask: u8 = (1u8 << opt_headers.len()) - 1;
    assert!(
        (opt_header_mask & 0x40) == 0 && (opt_header_mask & 0x80) == 0,
        "format: optional header bits must not overlap HEADER_EXT_FEATURES (bit 6) or reserved bit 7"
    );
    let allowed_header_mask: u8 = opt_header_mask | 0x40u8;
    let def_sliced: BTreeSet<&str> = schema
        .tables
        .iter()
        .filter(|t| t.scope == "def_sliced")
        .map(|t| t.name.as_str())
        .collect();

    // populated_tables_mask
    let _ = writeln!(
        w,
        "    /// Bitmask of tables that carry at least one row in this plan (`1u128 << table_id::*`)."
    );
    let _ = writeln!(w, "    pub fn populated_tables_mask(&self) -> u128 {{");
    let _ = writeln!(w, "        let mut mask = 0u128;");
    for (i, t) in schema.tables.iter().enumerate() {
        let _ = writeln!(
            w,
            "        if !self.{}.is_empty() {{ mask |= 1u128 << {i}; }}",
            t.name
        );
    }
    let _ = writeln!(w, "        mask");
    let _ = writeln!(w, "    }}");

    let _ = writeln!(w, "    /// Decode only the named snapshot entry (LLP 1126 D2); running app plans are refused.");
    let _ = writeln!(w, "    pub fn decode_snapshot(bytes: &[u8], kind: &str) -> Result<Plan, PlanError> {{ if kind.is_empty() {{ return Err(PlanError::WrongEntry); }} Self::decode_from_admitted::<{{ table_id::ALL_MASK }}, true>(bytes, None, Some(kind), false, None) }}");
    let _ = writeln!(w, "    /// Decode a terminal entry's plan (LLP 1101.003 D9): a plan for another surface is refused by name before its tables are read.");
    let _ = writeln!(w, "    pub fn decode_terminal(bytes: &[u8]) -> Result<Plan, PlanError> {{ Self::decode_from_admitted::<{{ table_id::ALL_MASK }}, true>(bytes, None, None, true, None) }}");
    let _ = writeln!(w, "    /// Decode and validate whole. Every index, range, code, and data reference is checked before the plan is returned; a failure names the row.");
    let _ = writeln!(
        w,
        "    pub fn decode(bytes: &[u8]) -> Result<Plan, PlanError> {{ Self::decode_linked(bytes, Some(ComponentPlanLink::LINKED)) }}"
    );
    let _ = writeln!(
        w,
        "    /// Decode and validate whole, refusing a mismatched `kernel_schema_digest` before reading any table (`LLP 1229.003` D1.1)."
    );
    let _ = writeln!(
        w,
        "    pub fn decode_for_kernel(bytes: &[u8], expected_kernel_digest: u64) -> Result<Plan, PlanError> {{ Self::decode_from_admitted::<{{ table_id::ALL_MASK }}, true>(bytes, None, None, false, Some(expected_kernel_digest)) }}"
    );
    let _ = writeln!(w, "    /// [`Plan::decode`] of bytes that live as long as the program (a plan linked into it): the data pool, a baked app's largest part, stays in those bytes instead of a copy.");
    let _ = writeln!(
        w,
        "    pub fn decode_static(bytes: &'static [u8]) -> Result<Plan, PlanError> {{ Self::decode_from_admitted::<{{ table_id::ALL_MASK }}, true>(bytes, Some(bytes), None, false, None) }}"
    );
    let _ = writeln!(
        w,
        "    /// Decode and validate admitting ONLY the tables set in `ADMITTED` (LLP 1228.000 D3.1)."
    );
    let _ = writeln!(
        w,
        "    pub fn decode_admitted<const ADMITTED: u128>(bytes: &[u8]) -> Result<Plan, PlanError> {{ Self::decode_from_admitted::<ADMITTED, false>(bytes, None, None, false, None) }}"
    );
    let _ = writeln!(
        w,
        "    /// Decode and validate admitting ONLY `ADMITTED` and requiring `expected_kernel_digest` (`LLP 1229.003` D1.1)."
    );
    let _ = writeln!(
        w,
        "    pub fn decode_admitted_for_kernel<const ADMITTED: u128>(bytes: &[u8], expected_kernel_digest: u64) -> Result<Plan, PlanError> {{ Self::decode_from_admitted::<ADMITTED, false>(bytes, None, None, false, Some(expected_kernel_digest)) }}"
    );
    let _ = writeln!(
        w,
        "    /// Terminal-surface variant of [`Plan::decode_admitted`] (LLP 1101.003 D9, LLP 1228.000 D3.1)."
    );
    let _ = writeln!(
        w,
        "    pub fn decode_terminal_admitted<const ADMITTED: u128>(bytes: &[u8]) -> Result<Plan, PlanError> {{ Self::decode_from_admitted::<ADMITTED, false>(bytes, None, None, true, None) }}"
    );
    let _ = writeln!(
        w,
        "    /// Open with the product's optional component decoder."
    );
    let _ = writeln!(w, "    pub fn decode_linked(bytes: &[u8], components: Option<ComponentPlanLink>) -> Result<Plan, PlanError> {{ match components {{ Some(link) => (link.0)(bytes), None => Self::decode_from_admitted::<{{ table_id::BASE_MASK }}, true>(bytes, None, None, false, None) }} }}");

    // Format-7 specialized const-generic decoder (LLP 1228.000 D1 / D3.1, LLP 1229.003 D1.1).
    let _ = writeln!(
        w,
        "    fn decode_from_admitted<const ADMITTED: u128, const LEGACY_COMP_ERR: bool>(bytes: &[u8], lent: Option<&'static [u8]>, snapshot: Option<&str>, terminal: bool, expected_kernel_digest: Option<u64>) -> Result<Plan, PlanError> {{"
    );
    let _ = writeln!(w, "        let mut r = Reader::new(bytes);");
    let _ = writeln!(
        w,
        "        if r.bytes(4)? != MAGIC {{ return Err(PlanError::BadMagic); }}"
    );
    let _ = writeln!(w, "        let version = r.u32()?; if version != FORMAT_VERSION {{ return Err(PlanError::UnsupportedVersion(version)); }}");
    let _ = writeln!(w, "        let digest = r.u64()?; if digest != FORMAT_DIGEST {{ return Err(PlanError::FormatDigestMismatch {{ expected: FORMAT_DIGEST, actual: digest }}); }}");
    let _ = writeln!(w, "        let kernel_schema_digest = r.u64()?;");
    let _ = writeln!(w, "        if let Some(expected) = expected_kernel_digest {{ if kernel_schema_digest != expected {{ return Err(PlanError::KernelDigestMismatch {{ expected, actual: kernel_schema_digest }}); }} }}");
    // Unconditional app_id followed by typed header_mask.
    let _ = writeln!(w, "        let app_id = r.string()?;");
    let _ = writeln!(w, "        let header_mask = r.u8()?;");
    let _ = writeln!(
        w,
        "        if (header_mask & !{allowed_header_mask:#04x}u8) != 0 {{ return Err(PlanError::BadReference {{ table: \"header\", row: 0, field: \"header_mask\" }}); }}"
    );
    for (bit, f) in opt_headers.iter().enumerate() {
        let mask = 1u8 << bit;
        if f.codec == "string" {
            let _ = writeln!(
                w,
                "        let {} = if (header_mask & {mask:#04x}u8) != 0 {{ let s = r.string()?; if s.is_empty() {{ return Err(PlanError::BadReference {{ table: \"header\", row: 0, field: \"{}\" }}); }} s }} else {{ String::new() }};",
                f.name, f.name
            );
        } else {
            let Codec::Opt(t) = parse_codec(&f.codec) else {
                unreachable!()
            };
            let p = pascal(&t);
            let _ = writeln!(
                w,
                "        let {} = if (header_mask & {mask:#04x}u8) != 0 {{ let v = r.u32()?; if v == u32::MAX {{ return Err(PlanError::BadReference {{ table: \"header\", row: 0, field: \"{}\" }}); }} Some({p}Id(v)) }} else {{ None }};",
                f.name, f.name
            );
        }
    }
    // Optional EXT_FEATURES block gated by header_mask bit 6 (0x40, 0 B when unset on core plans).
    w.push_str(
        r#"        let mut ext_opt_tables_declared = 0u128;
        let mut ext_opcodes_declared = [0u64; 4];
        let mut ext_stdlib_declared = [0u64; 4];
        let mut ext_kext_declared = [0u64; 4];
        if (header_mask & HEADER_EXT_FEATURES) != 0 {
            let lo = r.u64()? as u128;
            let hi = r.u64()? as u128;
            let req_tables = lo | (hi << 64);
            let missing_tables = req_tables & !ADMITTED;
            if missing_tables != 0 {
                let id = missing_tables.trailing_zeros() as u8;
                if LEGACY_COMP_ERR && (table_id::COMPONENT_MASK & (1u128 << id)) != 0 {
                    return Err(PlanError::BadReference {
                        table: "component_defs",
                        row: 0,
                        field: "missing components link; rebuild the host for this plan",
                    });
                }
                return Err(PlanError::UnsupportedTable { id, table: table_id::name(id) });
            }
            let read_bitset = |r: &mut Reader, supported: [u64; 4], kind: &'static str| -> Result<([u64; 4], bool), PlanError> {
                let words = r.u8()? as usize;
                if words > 4 {
                    return Err(PlanError::BadReference { table: "header", row: 0, field: "ext_features" });
                }
                let mut out = [0u64; 4];
                let mut any = false;
                let mut last = 0u64;
                for w_idx in 0..words {
                    let word = r.u64()?;
                    let bad = word & !supported[w_idx];
                    if bad != 0 {
                        let bit = (w_idx * 64) as u16 + bad.trailing_zeros() as u16;
                        return Err(PlanError::UnsupportedFeature { kind, id: bit });
                    }
                    out[w_idx] = word;
                    last = word;
                    if word != 0 { any = true; }
                }
                if words > 0 && last == 0 {
                    return Err(PlanError::BadReference { table: "header", row: 0, field: "ext_features" });
                }
                Ok((out, any))
            };
            let (op_bits, any_op) = read_bitset(&mut r, SUPPORTED_OPCODES_MASK, "opcode")?;
            let (std_bits, any_std) = read_bitset(&mut r, SUPPORTED_STDLIB_MASK, "stdlib")?;
            let (kext_bits, any_kext) = read_bitset(&mut r, SUPPORTED_KERNEL_EXT_MASK, "kernel_ext")?;
            ext_opcodes_declared = op_bits;
            ext_stdlib_declared = std_bits;
            ext_kext_declared = kext_bits;
            let opt_count = r.u8()? as usize;
            if opt_count > 128 {
                return Err(PlanError::BadCount(opt_count as u32));
            }
            let mut prev_opt: Option<u8> = None;
            for _ in 0..opt_count {
                let tid = r.u8()?;
                let dig = r.u64()?;
                if prev_opt.is_some_and(|p| tid <= p) || tid >= 128 {
                    return Err(PlanError::BadReference { table: "header", row: tid as u32, field: "ext_features" });
                }
                prev_opt = Some(tid);
                if (tid as usize) >= table_id::COUNT {
                    return Err(PlanError::UnsupportedTable { id: tid, table: "unknown" });
                }
                let bit = 1u128 << tid;
                if (table_id::OPTIONAL_MASK & bit) == 0 || (req_tables & bit) == 0 {
                    return Err(PlanError::BadReference { table: "header", row: tid as u32, field: "ext_features" });
                }
                let expected = table_id::table_digest(tid);
                if dig != expected {
                    return Err(PlanError::FormatDigestMismatch { expected, actual: dig });
                }
                ext_opt_tables_declared |= bit;
            }
            if (req_tables & table_id::OPTIONAL_MASK) != ext_opt_tables_declared {
                return Err(PlanError::BadReference { table: "header", row: 0, field: "ext_features" });
            }
            if !any_op && !any_std && !any_kext && ext_opt_tables_declared == 0 {
                return Err(PlanError::BadReference { table: "header", row: 0, field: "ext_features" });
            }
        }
"#,
    );

    let _ = writeln!(w, "        if snapshot_entry != snapshot.unwrap_or(\"\") {{ return Err(PlanError::WrongEntry); }}");
    let _ = writeln!(w, "        if (surface == \"terminal\") != terminal {{ return Err(PlanError::WrongSurface {{ plan: if surface.is_empty() {{ \"gui\".into() }} else {{ surface }}, host: if terminal {{ \"terminal\" }} else {{ \"gui\" }} }}); }}");

    // Typed pool_mask (bit 0 = strings, bit 1 = code, bit 2 = data; bits 3..=7 reserved 0).
    let _ = writeln!(w, "        let pool_mask = r.u8()?;");
    let _ = writeln!(
        w,
        "        if (pool_mask & !0x07u8) != 0 {{ return Err(PlanError::BadReference {{ table: \"header\", row: 0, field: \"pool_mask\" }}); }}"
    );
    let _ = writeln!(
        w,
        "        let strings = if (pool_mask & 1) != 0 {{ crate::pool::Strings::decode_nonempty(&mut r, bytes, lent)? }} else {{ crate::pool::Strings::default() }};"
    );
    let _ = writeln!(
        w,
        "        let lend = |r: &mut Reader| -> Result<alloc::borrow::Cow<'static, [u8]>, PlanError> {{ let n = r.count()?; if n == 0 {{ return Err(PlanError::BadCount(0)); }} let at = bytes.len() - r.remaining(); let pool = r.bytes(n)?; Ok(match lent {{ Some(lent) => alloc::borrow::Cow::Borrowed(&lent[at..at + n]), None => alloc::borrow::Cow::Owned(pool.to_vec()) }}) }};"
    );
    let _ = writeln!(w, "        let code = if (pool_mask & 2) != 0 {{ lend(&mut r)? }} else {{ alloc::borrow::Cow::Borrowed(&[][..]) }};");
    let _ = writeln!(w, "        let data = if (pool_mask & 4) != 0 {{ lend(&mut r)? }} else {{ alloc::borrow::Cow::Borrowed(&[][..]) }};");

    // Pass 1: packed (table_id:8, row_count:24) directory header.
    let _ = writeln!(w, "        let table_count = r.u8()? as usize;");
    let _ = writeln!(
        w,
        "        if table_count > 128 {{ return Err(PlanError::BadCount(table_count as u32)); }}"
    );
    let _ = writeln!(w, "        let mut dir = [(0u8, 0u32); 128];");
    let _ = writeln!(w, "        let mut prev_id: Option<u8> = None;");
    let _ = writeln!(w, "        let mut dir_opt_tables = 0u128;");
    let _ = writeln!(w, "        for slot in &mut dir[..table_count] {{");
    let _ = writeln!(w, "            let entry = r.u32()?;");
    let _ = writeln!(w, "            let id = (entry >> 24) as u8;");
    let _ = writeln!(w, "            let count = entry & MAX_TABLE_ROWS;");
    let _ = writeln!(w, "            if id >= 128 || (id as usize) >= table_id::COUNT {{ return Err(PlanError::UnsupportedTable {{ id, table: \"unknown\" }}); }}");
    let _ = writeln!(
        w,
        "            if count == 0 {{ return Err(PlanError::BadCount(0)); }}"
    );
    let _ = writeln!(w, "            if let Some(prev) = prev_id {{ if id <= prev {{ return Err(PlanError::BadReference {{ table: \"directory\", row: id as u32, field: \"table_id\" }}); }} }}");
    let _ = writeln!(w, "            prev_id = Some(id);");
    let _ = writeln!(w, "            let bit = 1u128 << id;");
    let _ = writeln!(
        w,
        "            if (table_id::OPTIONAL_MASK & bit) != 0 {{ dir_opt_tables |= bit; }}"
    );
    let _ = writeln!(w, "            if (ADMITTED & bit) == 0 {{");
    let _ = writeln!(w, "                if LEGACY_COMP_ERR && (table_id::COMPONENT_MASK & bit) != 0 {{ return Err(PlanError::BadReference {{ table: \"component_defs\", row: 0, field: \"missing components link; rebuild the host for this plan\" }}); }}");
    let _ = writeln!(w, "                return Err(PlanError::UnsupportedTable {{ id, table: table_id::name(id) }});");
    let _ = writeln!(w, "            }}");
    let _ = writeln!(w, "            *slot = (id, count);");
    let _ = writeln!(w, "        }}");
    let _ = writeln!(w, "        if dir_opt_tables != ext_opt_tables_declared {{ return Err(PlanError::BadReference {{ table: \"header\", row: 0, field: \"ext_features\" }}); }}");

    // Initialize every table container (empty lent tables stay lent on static decode).
    for t in &schema.tables {
        let init = if LENT_TABLES.contains(&t.name.as_str()) {
            "if lent.is_some() { Rows::lent(&[]) } else { Rows::default() }"
        } else {
            "Vec::new()"
        };
        let _ = writeln!(w, "        let mut {} = {init};", t.name);
    }

    // Pass 2: fixed-width row payloads in exact directory order.
    let _ = writeln!(w, "        let mut s = crate::bytes::Sticky::new(r);");
    let _ = writeln!(w, "        for &(id, count) in &dir[..table_count] {{");
    let _ = writeln!(w, "            if s.failed() {{ break; }}");
    let _ = writeln!(w, "            let n = count as usize;");
    let _ = writeln!(w, "            match id {{");
    for (i, t) in schema.tables.iter().enumerate() {
        let p = pascal(&t.name);
        let row = row_width(t);
        let lent = LENT_TABLES.contains(&t.name.as_str());
        let _ = writeln!(
            w,
            "                {i} if (ADMITTED & (1u128 << {i})) != 0 => {{"
        );
        let _ = writeln!(
            w,
            "                    if n.checked_mul({row}).is_none() {{ s.fail(PlanError::BadCount(count), ()); continue; }}"
        );
        if lent {
            let _ = writeln!(w, "                    let at = s.position();");
            let _ = writeln!(
                w,
                "                    if lent.is_none() {{ {}.to_mut().reserve(s.reserve(n, {row})); }}",
                t.name
            );
        } else {
            let _ = writeln!(
                w,
                "                    {}.reserve(s.reserve(n, {row}));",
                t.name
            );
        }
        let _ = writeln!(
            w,
            "                    for _ in 0..n {{ if s.failed() {{ break; }}"
        );
        let _ = writeln!(w, "                        let row = {p}Row {{");
        for f in &t.fields {
            let expr = match parse_codec(&f.codec) {
                Codec::U8 => "s.u8()".to_string(),
                Codec::U16 => "s.u16()".to_string(),
                Codec::U32 => "s.u32()".to_string(),
                Codec::I32 => "s.i32()".to_string(),
                Codec::U64 => "s.u64()".to_string(),
                Codec::F64 => "s.f64()".to_string(),
                Codec::Bool => format!("{{ let v = s.u8(); match v {{ 0 => false, 1 => true, _ => s.fail(PlanError::UnknownEnum {{ table: \"{}\", field: \"{}\", value: v }}, false) }} }}", t.name, f.name),
                Codec::Str if icon_path(&t.name, &f.name) => "IconPathId(s.u32())".to_string(),
                Codec::Str => "StrId(s.u32())".to_string(),
                Codec::OptStr => "{ let v = s.u32(); if v == u32::MAX { None } else { Some(StrId(v)) } }".to_string(),
                Codec::Enum(e) => format!("{{ let v = s.u8(); match {e}::from_wire(v) {{ Some(e) => e, None => s.fail(PlanError::UnknownEnum {{ table: \"{}\", field: \"{}\", value: v }}, {e}::ALL[0]) }} }}", t.name, f.name),
                Codec::Idx(tt) => format!("{}Id(s.u32())", pascal(&tt)),
                Codec::Opt(tt) => format!("{{ let v = s.u32(); if v == u32::MAX {{ None }} else {{ Some({}Id(v)) }} }}", pascal(&tt)),
                Codec::Range(tt) => format!("{}Range {{ start: s.u32(), len: s.u32() }}", pascal(&tt)),
                Codec::Code => "Code { offset: s.u32(), len: s.u32() }".to_string(),
                Codec::Bytes => "Bytes { offset: s.u32(), len: s.u32() }".to_string(),
            };
            let _ = writeln!(w, "                            {}: {expr},", f.name);
        }
        let _ = writeln!(w, "                        }};");
        if lent {
            let _ = writeln!(
                w,
                "                        if lent.is_none() {{ {}.to_mut().push(row); }}",
                t.name
            );
        } else {
            let _ = writeln!(w, "                        {}.push(row);", t.name);
        }
        let _ = writeln!(w, "                    }}");
        if lent {
            let _ = writeln!(w, "                    if let Some(bytes) = lent {{ if !s.failed() {{ {} = Rows::lent(&bytes[at..s.position()]); }} }}", t.name);
        }
        let _ = writeln!(w, "                }}");
    }
    let _ = writeln!(w, "                _ => unreachable!(),");
    let _ = writeln!(w, "            }}");
    let _ = writeln!(w, "        }}");

    let _ = writeln!(w, "        let r = s.finish()?; if !r.is_empty() {{ return Err(PlanError::TrailingBytes(r.remaining())); }}");
    let _ = write!(
        w,
        "        let plan = Plan {{ kernel_schema_digest, strings, code, data"
    );
    for f in &schema.header {
        let _ = write!(w, ", {}", f.name);
    }
    for t in &schema.tables {
        let _ = write!(w, ", {}", t.name);
    }
    let _ = writeln!(w, " }};");
    w.push_str(
        r#"        plan.validate_admitted::<ADMITTED>()?;
        let (_, actual_op, actual_std, actual_kext, _) = plan.compute_ext_features_admitted::<ADMITTED>();
        for wi in 0..4 {
            let undeclared_op = actual_op[wi] & !ext_opcodes_declared[wi];
            if undeclared_op != 0 {
                return Err(PlanError::UnsupportedFeature { kind: "opcode", id: (wi * 64) as u16 + undeclared_op.trailing_zeros() as u16 });
            }
            let undeclared_std = actual_std[wi] & !ext_stdlib_declared[wi];
            if undeclared_std != 0 {
                return Err(PlanError::UnsupportedFeature { kind: "stdlib", id: (wi * 64) as u16 + undeclared_std.trailing_zeros() as u16 });
            }
            let undeclared_kext = actual_kext[wi] & !ext_kext_declared[wi];
            if undeclared_kext != 0 {
                return Err(PlanError::UnsupportedFeature { kind: "kernel_ext", id: (wi * 64) as u16 + undeclared_kext.trailing_zeros() as u16 });
            }
        }
        Ok(plan) }
"#,
    );

    // validate & validate_admitted
    let _ = writeln!(w, "    /// Check every cross-reference. A compiler-built plan must pass this before it is encoded; a decoded plan has passed it.");
    let _ = writeln!(w, "    pub fn validate(&self) -> Result<(), PlanError> {{ self.validate_admitted_mode::<{{ table_id::ALL_MASK }}, true>() }}");
    let _ = writeln!(w, "    /// Validate admitting ONLY the tables set in `ADMITTED` (LLP 1228.000 D3.1): any non-empty unadmitted table fails with [`PlanError::UnsupportedTable`].");
    let _ = writeln!(w, "    pub fn validate_admitted<const ADMITTED: u128>(&self) -> Result<(), PlanError> {{ self.validate_admitted_mode::<ADMITTED, true>() }}");
    let _ = writeln!(w, "    /// Validate every admitted table on an already-decoded plan without pre-empting capability admission diagnostics on unadmitted tables.");
    let _ = writeln!(w, "    pub fn validate_admitted_tables<const ADMITTED: u128>(&self) -> Result<(), PlanError> {{ self.validate_admitted_mode::<ADMITTED, false>() }}");
    let _ = writeln!(w, "    fn validate_admitted_mode<const ADMITTED: u128, const STRICT: bool>(&self) -> Result<(), PlanError> {{");
    let _ = writeln!(w, "        if (ADMITTED & (1u128 << table_id::PIC_DEFS)) != 0 && !self.pic_defs.is_empty() {{");
    let _ = writeln!(
        w,
        "            return crate::pic::validate_pic_admitted::<ADMITTED, STRICT>(self);"
    );
    let _ = writeln!(w, "        }}");
    let _ = writeln!(w, "        let strings = self.strings.len() as u64; let code_len = self.code.len() as u64; let data_len = self.data.len() as u64;");
    let _ = writeln!(w, "        let _ = (strings, code_len, data_len);");
    for f in &schema.header {
        if f.codec != "string" {
            let Codec::Opt(t) = parse_codec(&f.codec) else {
                unreachable!()
            };
            let _ = writeln!(w, "        if let Some(v) = self.{f} {{ if v.0 as usize >= self.{t}.len() {{ return Err(PlanError::BadReference {{ table: \"header\", row: 0, field: \"{f}\" }}); }} }}", f = f.name);
        }
    }
    for (i, t) in schema.tables.iter().enumerate() {
        let _ = writeln!(w, "        if (ADMITTED & (1u128 << {i})) != 0 {{");
        let _ = writeln!(
            w,
            "            for (i, r) in self.{}.iter().enumerate() {{",
            t.name
        );
        let _ = writeln!(w, "                let at = |field: &'static str| PlanError::BadReference {{ table: \"{}\", row: i as u32, field }};", t.name);
        for f in &t.fields {
            let check = match parse_codec(&f.codec) {
                Codec::Str => format!("if r.{f}.0 as u64 >= strings {{ return Err(at(\"{f}\")); }}", f = f.name),
                Codec::OptStr => format!("if let Some(v) = r.{f} {{ if v.0 as u64 >= strings {{ return Err(at(\"{f}\")); }} }}", f = f.name),
                Codec::Idx(tt) => format!("if r.{f}.0 as usize >= self.{tt}.len() {{ return Err(at(\"{f}\")); }}", f = f.name),
                Codec::Opt(tt) => format!("if let Some(v) = r.{f} {{ if v.0 as usize >= self.{tt}.len() {{ return Err(at(\"{f}\")); }} }}", f = f.name),
                Codec::Range(tt) => format!("if r.{f}.start as u64 + r.{f}.len as u64 > self.{tt}.len() as u64 {{ return Err(at(\"{f}\")); }}", f = f.name),
                Codec::Code if t.name == "component_event_bindings" && f.name == "guard_expr" => {
                    "if r.has_guard { if r.guard_expr.offset as u64 + r.guard_expr.len as u64 > code_len { return Err(at(\"guard_expr\")); } self.check_code(r.guard_expr).map_err(|e| e.at(\"component_event_bindings\", i as u32, \"guard_expr\"))?; } else if r.guard_expr.offset != 0 || r.guard_expr.len != 0 { return Err(at(\"guard_expr\")); }".to_string()
                }
                Codec::Code if t.name == "mutation_policies" && f.name == "key" => {
                    "if r.key.len > 0 { if r.key.offset as u64 + r.key.len as u64 > code_len { return Err(at(\"key\")); } self.check_code(r.key).map_err(|e| e.at(\"mutation_policies\", i as u32, \"key\"))?; } else if r.key.offset != 0 { return Err(at(\"key\")); }".to_string()
                }
                Codec::Code => format!("if r.{f}.offset as u64 + r.{f}.len as u64 > code_len {{ return Err(at(\"{f}\")); }} self.check_code(r.{f}).map_err(|e| e.at(\"{}\", i as u32, \"{f}\"))?;", t.name, f = f.name),
                Codec::Bytes => format!("if r.{f}.offset as u64 + r.{f}.len as u64 > data_len {{ return Err(at(\"{f}\")); }}", f = f.name),
                Codec::F64 => format!("if !r.{f}.is_finite() {{ return Err(at(\"{f}\")); }}", f = f.name),
                _ => String::new(),
            };
            if !check.is_empty() {
                let _ = writeln!(w, "                {check}");
            }
        }
        let _ = writeln!(w, "                let _ = (&at, r);");
        let _ = writeln!(w, "            }}");
        let _ = writeln!(
            w,
            "        }} else if STRICT && !self.{}.is_empty() {{ return Err(PlanError::UnsupportedTable {{ id: {i}, table: \"{}\" }}); }}",
            t.name, t.name
        );
    }
    let _ = writeln!(
        w,
        "        self.validate_base_semantics_admitted::<ADMITTED>()?;"
    );
    let _ = writeln!(
        w,
        "        if (ADMITTED & table_id::COMPONENT_MASK) != 0 {{ self.validate_components()?; }}"
    );
    let _ = writeln!(w, "        Ok(()) }}");
    // Root-global validator for PIC plans: bounds root_global -> def_sliced refs by pic_defs[0].*_end (LLP 1229.003 D2.3).
    let _ = writeln!(w, "    pub(crate) fn validate_root_global_admitted<const ADMITTED: u128, const STRICT: bool>(&self) -> Result<(), PlanError> {{");
    let _ = writeln!(w, "        let strings = self.strings.len() as u64; let root_code_len = self.pic_defs.first().map_or(self.code.len(), |d| d.code_end as usize) as u64; let data_len = self.data.len() as u64;");
    let _ = writeln!(w, "        let _ = (strings, root_code_len, data_len);");
    for f in &schema.header {
        if f.codec != "string" {
            let Codec::Opt(t) = parse_codec(&f.codec) else {
                unreachable!()
            };
            let cap = if def_sliced.contains(t.as_str()) {
                format!("self.pic_defs.first().map_or(self.{t}.len(), |d| d.{t}_end as usize)")
            } else {
                format!("self.{t}.len()")
            };
            let _ = writeln!(w, "        if let Some(v) = self.{f} {{ if v.0 as usize >= {cap} {{ return Err(PlanError::BadReference {{ table: \"header\", row: 0, field: \"{f}\" }}); }} }}", f = f.name);
        }
    }
    for (i, t) in schema.tables.iter().enumerate() {
        if t.scope != "root_global"
            || matches!(
                t.name.as_str(),
                "mutation_policies" | "load_settlements" | "persist_keys" | "mount_hooks"
            )
        {
            let _ = writeln!(
                w,
                "        if (ADMITTED & (1u128 << {i})) == 0 && STRICT && !self.{}.is_empty() {{ return Err(PlanError::UnsupportedTable {{ id: {i}, table: \"{}\" }}); }}",
                t.name, t.name
            );
            continue;
        }
        let _ = writeln!(w, "        if (ADMITTED & (1u128 << {i})) != 0 {{");
        let _ = writeln!(
            w,
            "            for (i, r) in self.{}.iter().enumerate() {{",
            t.name
        );
        let _ = writeln!(w, "                let at = |field: &'static str| PlanError::BadReference {{ table: \"{}\", row: i as u32, field }};", t.name);
        for f in &t.fields {
            if t.name == "pic_defs" && f.name == "a11y_text_derive" {
                continue;
            }
            let cap_of = |tt: &str| {
                if def_sliced.contains(tt) {
                    format!(
                        "self.pic_defs.first().map_or(self.{tt}.len(), |d| d.{tt}_end as usize)"
                    )
                } else {
                    format!("self.{tt}.len()")
                }
            };
            let check = match parse_codec(&f.codec) {
                Codec::Str => format!("if r.{f}.0 as u64 >= strings {{ return Err(at(\"{f}\")); }}", f = f.name),
                Codec::OptStr => format!("if let Some(v) = r.{f} {{ if v.0 as u64 >= strings {{ return Err(at(\"{f}\")); }} }}", f = f.name),
                Codec::Idx(tt) => format!("if r.{f}.0 as usize >= {} {{ return Err(at(\"{f}\")); }}", cap_of(&tt), f = f.name),
                Codec::Opt(tt) => format!("if let Some(v) = r.{f} {{ if v.0 as usize >= {} {{ return Err(at(\"{f}\")); }} }}", cap_of(&tt), f = f.name),
                Codec::Range(tt) => format!("if r.{f}.start as u64 + r.{f}.len as u64 > ({}) as u64 {{ return Err(at(\"{f}\")); }}", cap_of(&tt), f = f.name),
                Codec::Code => format!("if r.{f}.offset as u64 + r.{f}.len as u64 > root_code_len {{ return Err(at(\"{f}\")); }} {{ let root_s = DefSlices::of(self, 0).expect(\"root slice\"); let empty_imp = crate::pic::DefImportsTable::default(); crate::pic::check_code_in_def(self, 0, &root_s, &empty_imp, r.{f}).map_err(|e| e.at(\"{}\", i as u32, \"{f}\"))?; }}", t.name, f = f.name),
                Codec::Bytes => format!("if r.{f}.offset as u64 + r.{f}.len as u64 > data_len {{ return Err(at(\"{f}\")); }}", f = f.name),
                Codec::F64 => format!("if !r.{f}.is_finite() {{ return Err(at(\"{f}\")); }}", f = f.name),
                _ => String::new(),
            };
            if !check.is_empty() {
                let _ = writeln!(w, "                {check}");
            }
        }
        let _ = writeln!(w, "                let _ = (&at, r);");
        let _ = writeln!(w, "            }}");
        let _ = writeln!(
            w,
            "        }} else if STRICT && !self.{}.is_empty() {{ return Err(PlanError::UnsupportedTable {{ id: {i}, table: \"{}\" }}); }}",
            t.name, t.name
        );
    }
    let _ = writeln!(w, "        Ok(()) }}");

    // check_code: framing + index operands + O(N) jump-vs-callback pass (LLP 1229.003 D2.2).
    let _ = writeln!(w, "    /// Walk one code range: every byte is an opcode with well-framed operands, every index operand resolves, and the range ends with `Return`.");
    let _ = writeln!(
        w,
        "    pub fn check_code(&self, c: Code) -> Result<(), CodeError> {{"
    );
    let _ = writeln!(
        w,
        "        let bytes = &self.code[c.offset as usize..(c.offset + c.len) as usize];"
    );
    let _ = writeln!(
        w,
        "        if bytes.is_empty() {{ return Err(CodeError::Empty); }}"
    );
    let _ = writeln!(
        w,
        "        let mut r = Reader::new(bytes); let mut last = None;"
    );
    let _ = writeln!(w, "        let mut boundaries: Vec<usize> = Vec::new(); let mut jumps: Vec<(usize, usize, u32)> = Vec::new(); let mut bodies: Vec<(usize, usize, u32)> = Vec::new();");
    let _ = writeln!(w, "        while !r.is_empty() {{");
    let _ = writeln!(w, "            let inst_idx = boundaries.len(); let pc = r.position(); boundaries.push(pc); let b = r.u8().map_err(|_| CodeError::Truncated {{ pc }})?;");
    let _ = writeln!(w, "            let op = Opcode::from_wire(b).ok_or(CodeError::UnknownOpcode {{ pc, byte: b }})?;");
    let _ = writeln!(
        w,
        "            for operand in op.operands() {{ match operand {{"
    );
    let _ = writeln!(
        w,
        "                Operand::U8 => {{ let v = r.u8().map_err(|_| CodeError::Truncated {{ pc }})?; if let Some((name, max)) = match op {{ Opcode::FloatToInt => Some((\"FloatToIntMode\", 2)), Opcode::ResourcePhase => Some((\"ResourcePhase\", 7)), Opcode::MutationPhase => Some((\"MutationPhase\", 5)), Opcode::MutationPhaseKeyed => Some((\"MutationPhaseKeyed\", 2)), Opcode::StringScalarCompare => Some((\"StringScalarCompare\", 3)), _ => None }} {{ if v > max {{ return Err(CodeError::BadEnum {{ pc, name, value: v }}); }} }} }}"
    );
    let _ = writeln!(w, "                Operand::U16 => {{ let v = r.u16().map_err(|_| CodeError::Truncated {{ pc }})?; if op == Opcode::CollectionWrite && (v as usize) >= self.collection_writes.len() {{ return Err(CodeError::BadIndex {{ pc, table: \"collection_writes\", index: u32::from(v) }}); }} if op == Opcode::Emit && (v as usize) >= self.actions.len() {{ return Err(CodeError::BadIndex {{ pc, table: \"actions\", index: u32::from(v) }}); }} }}");
    let _ = writeln!(w, "                Operand::U32 => {{ let v = r.u32().map_err(|_| CodeError::Truncated {{ pc }})?; if matches!(op, Opcode::Jump | Opcode::JumpIfFalse | Opcode::JumpIfNone) {{ jumps.push((inst_idx, pc, v)); }} if matches!(op, Opcode::Map | Opcode::Filter) {{ bodies.push((inst_idx, pc, v)); }} if matches!(op, Opcode::LoadSessionSlot | Opcode::StoreSessionSlot) && (v as usize) >= self.slots.len() {{ return Err(CodeError::BadIndex {{ pc, table: \"slots\", index: v }}); }} }}");
    let _ = writeln!(w, "                Operand::F64 => {{ let v = r.f64().map_err(|_| CodeError::Truncated {{ pc }})?; if !v.is_finite() {{ return Err(CodeError::NonFinite {{ pc }}); }} if op == Opcode::Int && (crate::numeric::trunc_f64(v) != v || v < crate::numeric::I53_MIN as f64 || v > crate::numeric::I53_MAX as f64) {{ return Err(CodeError::NonFinite {{ pc }}); }} }}");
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
    for t in &schema.tables {
        let _ = writeln!(
            w,
            "                    \"{}\" => self.{}.len(),",
            t.name, t.name
        );
    }
    let _ = writeln!(w, "                    _ => 0 }}; if v as usize >= len {{ return Err(CodeError::BadIndex {{ pc, table, index: v }}); }} }}");
    let _ = writeln!(w, "            }} }}");
    let _ = writeln!(w, "            last = Some(op);");
    let _ = writeln!(w, "        }}");
    let _ = writeln!(
        w,
        "        if last != Some(Opcode::Return) {{ return Err(CodeError::NoReturn); }}"
    );
    let _ = writeln!(
        w,
        "        crate::check_jumps_and_callbacks(&boundaries, &jumps, &bodies)?;"
    );
    let _ = writeln!(w, "        Ok(())");
    let _ = writeln!(w, "    }}");
    let _ = writeln!(w, "}}");
    w.push_str("/// The compiled-component codec selected by a product.\n#[derive(Clone, Copy, Debug)] pub struct ComponentPlanLink(fn(&[u8]) -> Result<Plan, PlanError>);\n");
    w.push_str(
        "impl ComponentPlanLink { pub const LINKED: Self = Self(|bytes| Plan::decode_from_admitted::<{ table_id::ALL_MASK }, true>(bytes, None, None, false, None)); }\n",
    );
}
